//! Render keys of the gs command line on the CMYK raster devices: K1–K3 against gs and
//! the rows of K8 for the keys of items 2–4.
//!
//! "= gs": the probe pixel of every slot, every plate, is within ±1 of gs run here with
//! the same keys. Both programs name the profiles of the repository; gs takes the font
//! map of the engine (`gsref::fonts`). A slot whose value without the keys already
//! differs from gs by more than 1 is dropped; the number of slots kept is asserted.
//!
//!
//!

mod common;

use common::slots::{
    Case, KINDS, METHOD, Request, case_pdf, closed_absent, equals_gs, equals_gs_on, files, near,
    ok, probes, repo, run,
};
use common::{dir, raw, stream_bytes, without_gs};
use std::collections::BTreeMap;
use std::path::Path;

/// Case `order2` of `p3_kinds2`.
const ORDER2: Case = Case {
    name: "order2",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [124 0 144 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.9 0.2] /C1 [0.1 0.9 0.2] /N 1 >> /Extend [true true] >> >>",
    content: "0.1 0.9 0.2 rg\n0.1 0.9 0.2 RG\nBT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET\n34 15 m 54 15 l 54 85 l 39 85 l h f\n2 w 66 17 16 66 re B\nq 20 0 0 70 94 15 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q\nq 124 15 20 70 re W n /Sh0 sh Q\n154 15 20 70 re f\nBT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET\n214 15 20 70 re f",
    extra: &["<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream"],
};

/// Case `clipv` of `p3_kinds2`.
const CLIPV: Case = Case {
    name: "clipv",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> /F4 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /Pattern << /P0 7 0 R /P1 8 0 R >> /ExtGState << /GS3 << /SMask << /Type /Mask /S /Luminosity /G 9 0 R >> >> >>",
    content: "q 4 15 20 70 re W n q 240 0 0 100 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q Q\nq BT /F1 100 Tf 7 Tr 1 0 0 1 60 15 Tm (I) Tj ET q 240 0 0 100 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q Q\n0.1 0.9 0.2 RG 12 w BT /F1 100 Tf 1 Tr 1 0 0 1 90 15 Tm (I) Tj 0 Tr ET\n0.1 0.9 0.2 rg BT /F4 20 Tf 1 0 0 3.5 124 15 Tm (a) Tj ET\n/Pattern cs /P0 scn 154 15 20 70 re f\n/Pattern cs /P1 scn 184 15 20 70 re f\nq /GS3 gs q 20 0 0 70 214 15 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q Q",
    extra: &[
        "<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream",
        "<< /Length 83 >>\nstream\n1000 0 d0 q 1000 0 0 1000 0 0 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q\nendstream",
        "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length 29 >>\nstream\n0.1 0.9 0.2 rg 0 0 10 10 re f\nendstream",
        "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length 71 >>\nstream\nq 10 0 0 10 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q\nendstream",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 240 100] /Group << /S /Transparency /CS /DeviceGray >> /Length 22 >>\nstream\n0.5 g 0 0 240 100 re f\nendstream",
    ],
};

/// Case `edge` of `p3_edge`.
const EDGE: Case = Case {
    name: "edge",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >> /Pattern << /P2 6 0 R /P0 7 0 R >>",
    content: "0.1 0.9 0.2 rg 0 0 1 RG 12 w BT /F1 100 Tf 2 Tr 1 0 0 1 0 15 Tm (I) Tj 0 Tr ET\n/Pattern cs /P2 scn q 20 0 0 70 34 15 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q\n/Pattern cs /P0 scn q 20 0 0 70 64 15 cm BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI Q\n/CS0 cs 1 scn 94 15 20 70 re f",
    extra: &[
        "<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream",
        "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Length 57 >>\nstream\n0.1 0.9 0.2 rg BT /F1 100 Tf 1 0 0 1 -12 -20 Tm (I) Tj ET\nendstream",
        "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length 29 >>\nstream\n0.1 0.9 0.2 rg 0 0 10 10 re f\nendstream",
    ],
};

/// Case `over` of `p3_over_transp`.
const OVER: Case = Case {
    name: "over",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >> /ExtGState << /GS0 << /OP true /op true /OPM 1 >> /GS1 << /OP true /op true /OPM 0 >> >>",
    content: "/CS0 cs 1 scn 184 15 20 70 re f\n0 0 1 0 k 0 15 30 70 re f\n0 0.6 0 0 k 30 15 150 70 re f\n/GS0 gs\n0 0 0 1 k BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET\n0.5 0 0 0 k 34 15 20 70 re f\n/CS0 cs 1 scn 64 15 20 70 re f\n0.5 g 124 15 20 70 re f\n0.5 0 0 0 K 20 w 164 15 m 164 85 l S\n/GS1 gs 0.5 0 0 0 k 94 15 20 70 re f",
    extra: &["<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream"],
};

/// Case `transp` of `p3_over_transp`.
const TRANSP: Case = Case {
    name: "transp",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /ExtGState << /GS1 << /ca 0.5 >> /GS2 << /BM /Multiply >> /GS3 << /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> /GS4 << /CA 0.5 >> >> /XObject << /Im0 7 0 R >>",
    content: "1 0 0 0 k 0 15 120 70 re f\nq /GS1 gs 0 1 0 0 k 4 15 20 70 re f Q\nq /GS2 gs 0 0 1 0 k 34 15 20 70 re f Q\nq /GS4 gs 0 1 0 0 K 20 w 74 15 m 74 85 l S Q\nq /GS3 gs 0 0 0 1 k 124 15 20 70 re f Q\nq 20 0 0 70 154 15 cm /Im0 Do Q\nq /GS1 gs 0 0 0 1 k BT /F1 100 Tf 1 0 0 1 180 15 Tm (I) Tj ET Q",
    extra: &[
        "<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 240 100] /Group << /S /Transparency /CS /DeviceGray >> /Length 22 >>\nstream\n0.5 g 0 0 240 100 re f\nendstream",
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8 /Filter /ASCIIHexDecode /SMask 8 0 R /Length 9 >>\nstream\n000000FF>\nendstream",
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 3 >>\nstream\n80>\nendstream",
    ],
};

/// Case `group` of `p3_more`.
const GROUP: Case = Case {
    name: "group",
    resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> /ExtGState << /GS1 << /ca 0.5 /CA 0.5 >> >> /XObject << /Fm0 6 0 R /Fm1 7 0 R >>",
    content: "1 0 0 0 k 0 15 30 70 re f\nq /GS1 gs /Fm0 Do Q\n0.1 0.9 0.2 rg\n0.1 0.9 0.2 RG\n20 w 74 15 m 74 85 l S\nq 20 0 0 70 94 15 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q\nBT /F1 100 Tf 1 0 0 1 120 15 Tm (I) Tj ET\n/Fm1 Do\nq /GS1 gs 20 w 194 15 m 194 85 l S Q",
    extra: &[
        "<< /Length 28 >>\nstream\n1000 0 d0 0 0 1000 1000 re f\nendstream",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 240 100] /Group << /S /Transparency /I true >> /Length 25 >>\nstream\n0 1 0 0 k 4 15 20 70 re f\nendstream",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 240 100] /Group << /S /Transparency >> /Length 39 >>\nstream\n0.1 0.9 0.2 RG 20 w 164 15 m 164 85 l S\nendstream",
    ],
};

const FI: &[&str] = &["-dFILTERIMAGE"];
const FT: &[&str] = &["-dFILTERTEXT"];
const FV: &[&str] = &["-dFILTERVECTOR"];
const FALL: &[&str] = &["-dFILTERIMAGE", "-dFILTERTEXT", "-dFILTERVECTOR"];

/// K1 = gs, `tiff32nc`: the slots of `p3_filter`, `p3_kinds2`, `p3_edge`.
#[test]
fn k1_filters_equal_gs() {
    equals_gs("k1", &KINDS, "tiff32nc", &[FI, FT, FV, FALL], 8, &[]);
    equals_gs("k1", &ORDER2, "tiff32nc", &[FI, FT, FV], 8, &[]);
    equals_gs("k1", &CLIPV, "tiff32nc", &[FI, FT, FV], 8, &[]);
    equals_gs("k1", &EDGE, "tiff32nc", &[FI, FT, FV], 8, &[]);
}

/// K1, `tiffsep`: as gs but slot 0 of `kinds` under `-dFILTERIMAGE` — gs drops the Type 1
/// text there too, the engine keeps it (deliberate: the text keeps its base value).
#[test]
fn k1_filters_on_tiffsep() {
    equals_gs("k1s", &KINDS, "tiffsep", &[FI, FT, FV], 8, &[(0, 0)]);
    let d = dir("k1s_text_kept");
    std::fs::write(d.join("in.pdf"), case_pdf(&KINDS)).unwrap();
    ok(&d, false, "tiffsep", &[], "b");
    ok(&d, false, "tiffsep", FI, "f");
    let (base, keyed) = (probes(&d, "tiffsep", "b"), probes(&d, "tiffsep", "f"));
    assert_eq!(base.len(), keyed.len());
    for (plate, values) in &base {
        assert_eq!(
            values[0], keyed[plate][0],
            "{plate}: slot 0 keeps its base value"
        );
    }
    assert!(base.values().any(|values| values[0] != 0), "slot 0 has ink");
    // The difference is there: gs leaves no ink of the text on any plate.
    if !without_gs("k1_filters_on_tiffsep") {
        ok(&d, true, "tiffsep", FI, "g");
        let gs = probes(&d, "tiffsep", "g");
        assert!(gs.values().all(|values| values[0] == 0), "{gs:?}");
    }
}

/// K1: the Spot plate file of `edge` is written with `-dFILTERVECTOR`, as gs writes it.
#[test]
fn k1_spot_plate_file_stays() {
    let d = dir("k1_spot_file");
    std::fs::write(d.join("in.pdf"), case_pdf(&EDGE)).unwrap();
    ok(&d, false, "tiffsep", &[], "b");
    ok(&d, false, "tiffsep", FV, "f");
    let names = |stem: &str| files(&d, stem).into_keys().collect::<Vec<_>>();
    assert_eq!(names("b"), names("f"));
    assert!(
        names("f").iter().any(|name| name.contains("Spot")),
        "{:?}",
        names("f")
    );
    if !without_gs("k1_spot_plate_file_stays") {
        ok(&d, true, "tiffsep", FV, "g");
        assert_eq!(names("g"), names("f"));
    }
}

/// K2 = gs: `over` on `tiffsep` (every plate) and on `tiff32nc`.
#[test]
fn k2_overprint_disable_equals_gs() {
    let sets: &[&[&str]] = &[&["-dOverprint=/disable"]];
    equals_gs("k2", &OVER, "tiffsep", sets, 8, &[]);
    equals_gs("k2", &OVER, "tiff32nc", sets, 8, &[]);
}

/// K3 = gs: the slots of `transp` and `group`.
#[test]
fn k3_no_transparency_equals_gs() {
    let sets: &[&[&str]] = &[&["-dNOTRANSPARENCY"]];
    equals_gs("k3", &TRANSP, "tiff32nc", sets, 8, &[]);
    equals_gs("k3", &GROUP, "tiff32nc", sets, 8, &[]);
}

/// K2, K8: `/enable`, `/simulate` and the `=false` keys — the bytes of a run without
/// them; a later `=false` takes the key back, a later `true` puts it on.
#[test]
fn k8_no_action_values_change_nothing() {
    for (case, device) in [
        (&OVER, "tiffsep"),
        (&TRANSP, "tiff32nc"),
        (&KINDS, "tiff32nc"),
    ] {
        let d = dir(&format!("k8_same_{}", case.name));
        std::fs::write(d.join("in.pdf"), case_pdf(case)).unwrap();
        ok(&d, false, device, &[], "b");
        let base = files(&d, "b");
        let sets: [&[&str]; 9] = [
            &["-dOverprint=/enable"],
            &["-dOverprint=/simulate"],
            &["-dFILTERIMAGE=false"],
            &["-dFILTERTEXT=false"],
            &["-dFILTERVECTOR=false"],
            &["-dNOTRANSPARENCY=false"],
            &["-dFILTERVECTOR", "-dFILTERVECTOR=false"],
            &["-dNOTRANSPARENCY", "-dNOTRANSPARENCY=false"],
            &["-dOverprint=/disable", "-dOverprint=/enable"],
        ];
        for (n, keys) in sets.iter().enumerate() {
            ok(&d, false, device, keys, &format!("s{n}"));
            assert!(
                files(&d, &format!("s{n}")) == base,
                "{} {keys:?}",
                case.name
            );
        }
    }
    // The last value wins the other way too.
    let d = dir("k8_last_wins");
    std::fs::write(d.join("in.pdf"), case_pdf(&KINDS)).unwrap();
    ok(&d, false, "tiff32nc", FV, "a");
    ok(
        &d,
        false,
        "tiff32nc",
        &["-dFILTERVECTOR=false", "-dFILTERVECTOR"],
        "b",
    );
    ok(&d, false, "tiff32nc", &[], "c");
    assert!(files(&d, "a") == files(&d, "b"));
    assert!(files(&d, "a") != files(&d, "c"));
}

/// K8: the other families keep their classes — RGB and gray refuse the keys and write no
/// file; `nullpage` takes them with code 0.
#[test]
fn k8_other_families_as_before() {
    let d = dir("k8_families");
    std::fs::write(d.join("in.pdf"), case_pdf(&KINDS)).unwrap();
    let keys = [
        "-dFILTERIMAGE",
        "-dFILTERTEXT",
        "-dFILTERVECTOR",
        "-dNOTRANSPARENCY",
        "-dOverprint=/disable",
    ];
    for device in ["png16m", "pnggray"] {
        for key in keys {
            let done = run(&d, false, device, &["-difPDFProof", key], "r.png");
            let text = String::from_utf8_lossy(&done.stderr).into_owned();
            assert_eq!(done.status.code(), Some(1), "{device} {key}: {text}");
            assert!(
                text.contains("switch.unsupported"),
                "{device} {key}: {text}"
            );
            assert!(
                !d.join("r.png").exists(),
                "{device} {key}: a file is written"
            );
        }
    }
    for key in keys {
        let done = run(&d, false, "nullpage", &[key], "n.out");
        assert_eq!(done.status.code(), Some(0), "nullpage {key}");
    }
}

/// K8, colour keys (item 10): a value outside the list is `switch.value`; a profile file
/// that is missing is `profile.read`, truncated or not ICC — `profile.not_icc`, of a wrong
/// colour space — `profile.space`, of a wrong class (the device link as a kind profile and
/// as the proof) — `profile.class`. Code 1 and no file in every case.
#[test]
fn k8_colour_key_values_and_files_are_refused() {
    if closed_absent("docs/tasks/S1-78-P3/method/link_swap.icc") {
        return;
    }
    let d = dir("k8_colour_refused");
    std::fs::write(d.join("in.pdf"), case_pdf(&KINDS)).unwrap();
    let iso = std::fs::read(repo("crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC")).unwrap();
    let mut lab = std::fs::read(repo("crates/ifpdf-color/profiles/sRGB.icc")).unwrap();
    lab[16..20].copy_from_slice(b"Lab ");
    std::fs::write(d.join("short.icc"), &iso[..100]).unwrap();
    std::fs::write(d.join("text.icc"), vec![b'a'; 4096]).unwrap();
    std::fs::write(d.join("lab.icc"), &lab).unwrap();
    let srgb = repo("crates/ifpdf-color/profiles/sRGB.icc");
    let link = repo("docs/tasks/S1-78-P3/method/link_swap.icc");
    let mut rows: Vec<(String, &str)> = [
        "-dRenderIntent=4",
        "-dRenderIntent=-1",
        "-dRenderIntent=1.0",
        "-dVectorIntent=4",
        "-dTextIntent=/Perceptual",
        "-dImageIntent=true",
        "-dVectorBlackPt=2",
        "-dTextBlackPt=true",
        "-dImageKPreserve=3",
        "-dVectorKPreserve=-1",
    ]
    .iter()
    .map(|key| (key.to_string(), "switch.value"))
    .collect();
    for key in ["Vector", "Text", "Image"] {
        let key = format!("-s{key}ICCProfile");
        rows.push((format!("{key}=none.icc"), "profile.read"));
        rows.push((format!("{key}=short.icc"), "profile.not_icc"));
        rows.push((format!("{key}=text.icc"), "profile.not_icc"));
        rows.push((format!("{key}={srgb}"), "profile.space"));
        rows.push((format!("{key}={link}"), "profile.class"));
    }
    rows.push(("-sProofProfile=none.icc".into(), "profile.read"));
    rows.push(("-sProofProfile=short.icc".into(), "profile.not_icc"));
    rows.push(("-sProofProfile=text.icc".into(), "profile.not_icc"));
    rows.push(("-sProofProfile=lab.icc".into(), "profile.space"));
    rows.push((format!("-sProofProfile={link}"), "profile.class"));
    // The device link (item 7): class `link`, CMYK on both sides (bytes 16–19 and 20–23 of
    // the header); a file with the header of a link and nothing the library reads after
    // it is no profile.
    let swap = std::fs::read(&link).unwrap();
    let mut from_rgb = swap.clone();
    from_rgb[16..20].copy_from_slice(b"RGB ");
    let mut to_lab = swap.clone();
    to_lab[20..24].copy_from_slice(b"Lab ");
    std::fs::write(d.join("from_rgb.icc"), &from_rgb).unwrap();
    std::fs::write(d.join("to_lab.icc"), &to_lab).unwrap();
    std::fs::write(d.join("cut.icc"), &swap[..200]).unwrap();
    let iso_path = repo("crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
    rows.push(("-sDeviceLinkProfile=none.icc".into(), "profile.read"));
    rows.push(("-sDeviceLinkProfile=short.icc".into(), "profile.not_icc"));
    rows.push(("-sDeviceLinkProfile=text.icc".into(), "profile.not_icc"));
    rows.push(("-sDeviceLinkProfile=cut.icc".into(), "profile.not_icc"));
    rows.push(("-sDeviceLinkProfile=from_rgb.icc".into(), "profile.space"));
    rows.push(("-sDeviceLinkProfile=to_lab.icc".into(), "profile.space"));
    rows.push((format!("-sDeviceLinkProfile={iso_path}"), "profile.class"));
    rows.push((format!("-sDeviceLinkProfile={srgb}"), "profile.class"));
    for (key, code) in &rows {
        let done = run(&d, false, "tiff32nc", &[key], "r.tif");
        let text = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(done.status.code(), Some(1), "{key}: {text}");
        assert!(text.contains(code), "{key}: {code} is not in {text}");
        assert!(!d.join("r.tif").exists(), "{key}: a file is written");
    }
    // The other families as before: refused on RGB and gray, code 0 on `nullpage`.
    for device in ["png16m", "pnggray"] {
        for key in [
            "-dRenderIntent=0",
            "-dVectorBlackPt=0",
            "-sProofProfile=none.icc",
            "-sDeviceLinkProfile=none.icc",
        ] {
            let done = run(&d, false, device, &["-difPDFProof", key], "r.png");
            let text = String::from_utf8_lossy(&done.stderr).into_owned();
            assert_eq!(done.status.code(), Some(1), "{device} {key}: {text}");
            assert!(
                text.contains("switch.unsupported"),
                "{device} {key}: {text}"
            );
            assert!(
                !d.join("r.png").exists(),
                "{device} {key}: a file is written"
            );
        }
    }
    for key in [
        "-dRenderIntent=4",
        "-sProofProfile=none.icc",
        "-sDeviceLinkProfile=none.icc",
    ] {
        let done = run(&d, false, "nullpage", &[key], "n.out");
        assert_eq!(done.status.code(), Some(0), "nullpage {key}");
    }
}

/// K8, colour keys that name the value the run already has give the bytes of a run without
/// them, and the others change the file: the intent of the page is RelativeColorimetric
/// and `bpc` is on; a kind is stronger than the page-wide key; the last value wins; a kind
/// profile equal to the output profile is the output profile; a proof equal to the source
/// (sRGB on a DeviceRGB page) is skipped.
#[test]
fn k8_colour_keys_of_the_default_values_change_nothing() {
    let d = dir("k8_colour_same");
    std::fs::write(d.join("in.pdf"), case_pdf(&KINDS)).unwrap();
    let iso = repo("crates/ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
    let srgb = repo("crates/ifpdf-color/profiles/sRGB.icc");
    let (vector_iso, proof_srgb, proof_iso) = (
        format!("-sVectorICCProfile={iso}"),
        format!("-sProofProfile={srgb}"),
        format!("-sProofProfile={iso}"),
    );
    ok(&d, false, "tiff32nc", &[], "b");
    let base = files(&d, "b");
    let same: [&[&str]; 9] = [
        &["-dRenderIntent=1"],
        &["-dVectorIntent=1", "-dTextIntent=1", "-dImageIntent=1"],
        &[
            "-dRenderIntent=0",
            "-dVectorIntent=1",
            "-dTextIntent=1",
            "-dImageIntent=1",
        ],
        &["-dVectorIntent=0", "-dVectorIntent=1"],
        &["-dVectorBlackPt=1", "-dTextBlackPt=1", "-dImageBlackPt=1"],
        &[
            "-dBlackPtComp=0",
            "-dVectorBlackPt=1",
            "-dTextBlackPt=1",
            "-dImageBlackPt=1",
        ],
        &[
            "-dVectorKPreserve=0",
            "-dTextKPreserve=0",
            "-dImageKPreserve=0",
        ],
        &[&vector_iso],
        &[&proof_srgb],
    ];
    for (n, keys) in same.iter().enumerate() {
        ok(&d, false, "tiff32nc", keys, &format!("s{n}"));
        assert!(
            files(&d, &format!("s{n}")) == base,
            "{keys:?} changes the file"
        );
    }
    let other: [&[&str]; 6] = [
        &["-dRenderIntent=0"],
        &["-dVectorIntent=3"],
        &["-dRenderIntent=1", "-dTextIntent=0"],
        &["-dImageBlackPt=0"],
        &["-dVectorIntent=1", "-dVectorIntent=0"],
        &[&proof_iso],
    ];
    for (n, keys) in other.iter().enumerate() {
        ok(&d, false, "tiff32nc", keys, &format!("d{n}"));
        assert!(
            files(&d, &format!("d{n}")) != base,
            "{keys:?} changes nothing"
        );
    }
}

/// Slots of the `kinds*` pages that follow a text object, a fill and a stencil mask: gs
/// gives them the text kind, the engine the vector and the image kind (deliberate).
const AFTER_TEXT: [usize; 2] = [1, 4];

/// `(set, slot)` pairs of `equals_gs`: the slots left out for every set of `sets`.
fn skips(sets: std::ops::Range<usize>, slots: &[usize]) -> Vec<(usize, usize)> {
    sets.flat_map(|set| slots.iter().map(move |&slot| (set, slot)))
        .collect()
}

/// K4 = gs: `ri` with `-dRenderIntent=N`, slots 0–6 (slot 7 is the white fill).
///
#[test]
fn k4_intent_key_equals_gs() {
    if closed_absent(METHOD) {
        return;
    }
    let case = Request::load("p3_proof2").case("ri");
    let sets: Vec<Vec<String>> = (0..4)
        .map(|n| vec![format!("-dRenderIntent={n}")])
        .collect();
    equals_gs_on("k4", &case, "tiff32nc", &sets, 8, &skips(0..4, &[7]));
}

/// K5 = gs: the keys by kind of `p3_color` on `kinds` and `kindsk`, of `p3_color2` on
/// `kindsg` and `rik`, of `p3_link2` on `kinds3`. The variants of the requests are taken
/// less their base; the profiles are those of the repository in both programs.
#[test]
fn k5_kind_keys_equal_gs() {
    if closed_absent(METHOD) {
        return;
    }
    let color = Request::load("p3_color");
    let by_kind = color.sets(
        &[
            "c_vprof", "c_iprof", "c_tprof", "c_vint0", "c_vint3", "c_iint0", "c_iint3", "c_tint0",
            "c_tint3", "c_vbp0", "c_vbp1", "c_ibp0", "c_ibp1", "c_tbp0", "c_tbp1",
        ],
        "c_base",
    );
    let skip = skips(0..by_kind.len(), &AFTER_TEXT);
    for name in ["kinds", "kindsk"] {
        equals_gs_on("k5", &color.case(name), "tiff32nc", &by_kind, 8, &skip);
    }
    let color2 = Request::load("p3_color2");
    // The first two sets are page-wide (the PSO output, `-dKPreserve=1`): every slot.
    let black = color2.sets(
        &[
            "c_pso",
            "c_pso_kp1",
            "c_pso_vkp1",
            "c_pso_ikp1",
            "c_pso_tkp1",
            "c_pso_kp1_vkp0",
        ],
        "c_base",
    );
    let mut sets = black.clone();
    sets.extend(by_kind.iter().take(3).cloned());
    equals_gs_on(
        "k5",
        &color2.case("kindsg"),
        "tiff32nc",
        &sets,
        8,
        &skips(2..sets.len(), &AFTER_TEXT),
    );
    let intents = color2.sets(
        &[
            "c_iso_vint0",
            "c_iso_vint3",
            "c_iso_tint3",
            "c_iso_iint3",
            "c_iso_ri0_vint3",
            "c_iso_ri3_vint0",
        ],
        "c_iso",
    );
    // Slot 6, text under `/Perceptual ri`, is dropped by its base value: gs paints it with
    // the default intent (`measure p3_color2`), the engine with the one `ri` names.
    equals_gs_on(
        "k5",
        &color2.case("rik"),
        "tiff32nc",
        &intents,
        7,
        &skips(0..intents.len(), &[7]),
    );
    let link2 = Request::load("p3_link2");
    let profiles = link2.sets(&["e_vprof", "e_iprof", "e_tprof"], "e_base");
    equals_gs_on("k5", &link2.case("kinds3"), "tiff32nc", &profiles, 8, &[]);
}

/// The variants of K6: those of `p3_proof2`, then RelativeColorimetric named, of `p3_proof`.
const PROOF_SETS: [&str; 15] = [
    "e_proof",
    "e_proof_ri0",
    "e_proof_ri2",
    "e_proof_ri3",
    "e_proof_bp0",
    "e_proof_ri0_bp0",
    "e_proof_ri3_bp0",
    "e_proof_ri0_k1",
    "e_proof_k1",
    "e_proof_gray",
    "e_proof_vprof",
    "e_proof_vri0",
    "e_proof_iso",
    "e_proof_dpso",
    "e_proof_ri1",
];

/// C12 rows of K6: `(case, variant, slot)` where the CLI differs from gs under a proof
/// at Perceptual or Saturation. The CLI compensates the black point there by ISO 18619,
/// gs by the lcms flag; the CLI has no key for the colour set, so these rows stay a
/// difference from gs.
const C12_PROOF: &[(&str, &str, usize)] = &[
    ("grid", "e_proof_ri0", 6),
    ("grid", "e_proof_ri0", 7),
    ("grid", "e_proof_ri2", 6),
    ("grid", "e_proof_ri2", 7),
    ("grid", "e_proof_vri0", 6),
    ("grid", "e_proof_vri0", 7),
];

/// The kept slots of `case` (by the base run) that differ from gs by more than 1 under each
/// key set, less `skip`: `(set, slot)`.
fn differs_from_gs(
    test: &str,
    case: &Case,
    sets: &[Vec<String>],
    kept: usize,
    skip: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let d = dir(&format!("{test}_{}_tiff32nc", case.name));
    std::fs::write(d.join("in.pdf"), case_pdf(case)).unwrap();
    ok(&d, false, "tiff32nc", &[], "ob");
    ok(&d, true, "tiff32nc", &[], "gb");
    let (ours, gs) = (probes(&d, "tiff32nc", "ob"), probes(&d, "tiff32nc", "gb"));
    let slots: Vec<usize> = (0..8).filter(|&slot| near(&ours, &gs, slot)).collect();
    assert_eq!(slots.len(), kept, "{}: slots kept {slots:?}", case.name);
    let mut out = Vec::new();
    for (n, keys) in sets.iter().enumerate() {
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        ok(&d, false, "tiff32nc", &keys, &format!("o{n}"));
        ok(&d, true, "tiff32nc", &keys, &format!("g{n}"));
        let ours = probes(&d, "tiff32nc", &format!("o{n}"));
        let gs = probes(&d, "tiff32nc", &format!("g{n}"));
        for &slot in &slots {
            if !skip.contains(&(n, slot)) && !near(&ours, &gs, slot) {
                eprintln!(
                    "{test} {} {keys:?}, slot {slot}: ours {ours:?}, gs {gs:?}",
                    case.name
                );
                out.push((n, slot));
            }
        }
    }
    out
}

/// K6 = gs, `tiff32nc`: the variants of `PROOF_SETS` on `kinds`, `kindsk`, `grid`, `ri`,
/// except the C12 rows of `C12_PROOF`, which must differ from gs. Left out: the slots after
/// text under a key by kind, and under a proof equal to the profile of DeviceCMYK the slots
/// gs still chains (what the first fill colour of the run paints: deliberate).
#[test]
fn k6_proof_equals_gs() {
    if closed_absent(METHOD) || without_gs("k6") {
        return;
    }
    let request = Request::load("p3_proof2");
    let mut sets = request.sets(&PROOF_SETS[..14], "e_base");
    sets.push(Request::load("p3_proof").keys(PROOF_SETS[14], "e_base"));
    let after_text = skips(10..12, &AFTER_TEXT);
    let with = |more: &[usize]| [after_text.clone(), skips(12..14, more)].concat();
    let cases = [
        ("kinds", after_text.clone()),
        ("kindsk", with(&[0, 1, 4, 6])),
        ("grid", with(&[5])),
        ("ri", Vec::new()),
    ];
    let mut found = Vec::new();
    for (name, skip) in &cases {
        let case = request.case(name);
        for (n, slot) in differs_from_gs("k6", &case, &sets, 8, skip) {
            found.push((case.name, PROOF_SETS[n], slot));
        }
    }
    assert_eq!(
        found, C12_PROOF,
        "slots that differ from gs (left) against the C12 rows (right): a C12 row equal to gs \
         means the CLI compensates by the lcms flag at Perceptual or Saturation, not by \
         ISO 18619; a row not in C12_PROOF is a new difference"
    );
}

/// K6, overprint: `over` under the proof on `tiffsep` = gs on every plate, and the Spot
/// plate is the file of the run without the key. On `tiff32nc` the slots of OPM 1 (0, 1,
/// 5) are the `tiffsep` values of gs, the engine having one rule for both devices; slots
/// 2, 3, 6 = gs `tiff32nc`. Slot 4 is DeviceGray, which gs alone changes under a proof.
#[test]
fn k6_overprint_under_a_proof_equals_gs_tiffsep() {
    if closed_absent(METHOD) {
        return;
    }
    let request = Request::load("p3_proof2");
    let case = request.case("over");
    let proof = request.keys("e_proof", "e_base");
    let keys: Vec<&str> = proof.iter().map(String::as_str).collect();
    let d = dir("k6_over");
    std::fs::write(d.join("in.pdf"), case_pdf(&case)).unwrap();
    ok(&d, false, "tiffsep", &[], "b");
    ok(&d, false, "tiffsep", &keys, "p");
    let (base, keyed) = (files(&d, "b"), files(&d, "p"));
    let spot = |run: &std::collections::BTreeMap<String, Vec<u8>>| -> Vec<u8> {
        let mut plates = run.iter().filter(|(name, _)| name.contains("Spot"));
        let (_, bytes) = plates.next().expect("a Spot plate");
        bytes.clone()
    };
    assert!(spot(&base) == spot(&keyed), "the Spot plate changes");
    assert!(base != keyed, "the proof changes no process plate");
    equals_gs_on(
        "k6o",
        &case,
        "tiffsep",
        std::slice::from_ref(&proof),
        8,
        &[],
    );
    equals_gs_on(
        "k6o",
        &case,
        "tiff32nc",
        std::slice::from_ref(&proof),
        8,
        &skips(0..1, &[0, 1, 4, 5]),
    );
    if without_gs("k6_overprint_under_a_proof_equals_gs_tiffsep") {
        return;
    }
    ok(&d, false, "tiff32nc", &keys, "c");
    ok(&d, true, "tiffsep", &keys, "g");
    let (ours, gs) = (probes(&d, "tiff32nc", "c"), probes(&d, "tiffsep", "g"));
    let plates: std::collections::BTreeMap<String, [u8; 8]> =
        ["Cyan", "Magenta", "Yellow", "Black"]
            .iter()
            .map(|name| {
                let mut found = gs.iter().filter(|(plate, _)| plate.contains(name));
                let (_, values) = found.next().unwrap_or_else(|| panic!("no plate {name}"));
                (name[..1].replace('B', "K"), *values)
            })
            .collect();
    for slot in [0, 1, 5] {
        assert!(
            near(&ours, &plates, slot),
            "slot {slot}: ours {ours:?}, gs tiffsep {plates:?}"
        );
    }
}

/// K6, refusal: `transp` with a proof is `render.not_ready` and no file; with
/// `-dNOTRANSPARENCY` added the file is that of the twin without the transparency keys
/// (`gs` operators of the content, the ExtGState resources, `/SMask` of the image) under
/// the same proof.
#[test]
fn k6_transparency_with_a_proof_is_refused() {
    if closed_absent(METHOD) {
        return;
    }
    let proof = Request::load("p3_proof2").keys("e_proof", "e_base");
    let mut keys: Vec<&str> = proof.iter().map(String::as_str).collect();
    let d = dir("k6_transp");
    std::fs::write(d.join("in.pdf"), case_pdf(&TRANSP)).unwrap();
    let done = run(&d, false, "tiff32nc", &keys, "r.tif");
    let text = String::from_utf8_lossy(&done.stderr).into_owned();
    assert_eq!(done.status.code(), Some(1), "{text}");
    assert!(text.contains("render.not_ready"), "{text}");
    assert!(
        text.contains("proof profile with transparency"),
        "the item is not named: {text}"
    );
    assert!(!d.join("r.tif").exists(), "a file is written");

    let mut content = TRANSP.content.to_string();
    for state in ["/GS1 gs ", "/GS2 gs ", "/GS3 gs ", "/GS4 gs "] {
        assert!(content.contains(state), "{state}");
        content = content.replace(state, "");
    }
    let image = TRANSP.extra[2].replace("/SMask 8 0 R ", "");
    assert_ne!(image, TRANSP.extra[2]);
    let (fonts, rest) = TRANSP.resources.split_once("/ExtGState").expect("states");
    let (_, images) = rest.split_once("/XObject").expect("images");
    let twin = Case {
        name: "transp_twin",
        resources: Box::leak(format!("{fonts}/XObject{images}").into_boxed_str()),
        content: Box::leak(content.into_boxed_str()),
        extra: Box::leak(Box::new([
            TRANSP.extra[0],
            TRANSP.extra[1],
            Box::leak(image.into_boxed_str()),
            TRANSP.extra[3],
        ])),
    };
    let t = dir("k6_transp_twin");
    std::fs::write(t.join("in.pdf"), case_pdf(&twin)).unwrap();
    ok(&t, false, "tiff32nc", &keys, "t");
    keys.push("-dNOTRANSPARENCY");
    ok(&d, false, "tiff32nc", &keys, "o");
    assert!(files(&d, "o") == files(&t, "t"), "opaque run and its twin");
    ok(&t, false, "tiff32nc", &["-dNOTRANSPARENCY"], "n");
    assert!(
        files(&t, "n") != files(&t, "t"),
        "the proof changes nothing"
    );
}

/// K7 = gs, `tiff32nc`: the swap link (`e_link` of `p3_proof`) on `kinds` and on slots
/// 0–4 of `grid`; the tint link (`e_tint` of `p3_link2`) on `kinds` and on `empty`, where
/// paper without ink takes none though the link maps no ink to Y 51. Slots 5–7 of `grid`
/// are DeviceCMYK, which gs sends through the connection space on the way to the link
/// (deliberate).
#[test]
fn k7_link_equals_gs() {
    if closed_absent(METHOD) {
        return;
    }
    let request = Request::load("p3_proof");
    let swap = vec![request.keys("e_link", "e_base")];
    equals_gs_on("k7", &request.case("kinds"), "tiff32nc", &swap, 8, &[]);
    equals_gs_on(
        "k7",
        &request.case("grid"),
        "tiff32nc",
        &swap,
        8,
        &skips(0..1, &[5, 6, 7]),
    );
    let request = Request::load("p3_link2");
    let tint = vec![request.keys("e_tint", "e_base")];
    equals_gs_on("k7t", &request.case("kinds"), "tiff32nc", &tint, 8, &[]);
    equals_gs_on("k7t", &request.case("empty"), "tiff32nc", &tint, 8, &[]);
}

/// K7, own, through the command line: with the swap link every pixel of the composite is
/// the pixel of the run without the link with C and M exchanged — on `kindsk` (DeviceCMYK
/// equal to the output profile is not converted on the way: 51,179,25,76, the gs base of
/// `measure p3_proof`, becomes 179,51,25,76; gs gives 190, 93, 63, 32: deliberate), and
/// under a proof (the proof acts in the conversions, then the link). On `tiffsep` the
/// Cyan and Magenta plate files change places and the others stay.
#[test]
fn k7_link_exchanges_the_plates_of_the_run() {
    if closed_absent(METHOD) {
        return;
    }
    let request = Request::load("p3_proof");
    let link = request.keys("e_link", "e_base");
    let proof = request.keys("e_proof", "e_base");
    let d = dir("k7_swap");
    std::fs::write(d.join("in.pdf"), case_pdf(&request.case("kindsk"))).unwrap();
    let raster = |stem: &str| -> Vec<u8> {
        let files = files(&d, stem);
        let bytes = files.get(".tif").expect("composite file");
        gsref::read::tiff_composite(bytes, common::slots::MAX)
            .expect("composite")
            .2
    };
    for (n, more) in [Vec::new(), proof].iter().enumerate() {
        let plain: Vec<&str> = more.iter().map(String::as_str).collect();
        let with: Vec<&str> = plain
            .iter()
            .copied()
            .chain(link.iter().map(String::as_str))
            .collect();
        ok(&d, false, "tiff32nc", &plain, &format!("p{n}"));
        ok(&d, false, "tiff32nc", &with, &format!("l{n}"));
        let (plain, linked) = (raster(&format!("p{n}")), raster(&format!("l{n}")));
        assert_eq!(plain.len(), linked.len());
        let pairs = plain
            .as_chunks::<4>()
            .0
            .iter()
            .zip(linked.as_chunks::<4>().0);
        let mut changed = 0;
        for (p, l) in pairs {
            assert_eq!([p[1], p[0], p[2], p[3]], *l, "set {n}");
            changed += usize::from(p != l);
        }
        assert!(changed > 0, "set {n}: the link changes nothing");
        if n == 0 {
            let probes = probes(&d, "tiff32nc", "l0");
            let want: BTreeMap<String, [u8; 8]> = [("C", 179), ("M", 51), ("Y", 25), ("K", 76)]
                .iter()
                .map(|&(plate, value)| (plate.to_string(), [value; 8]))
                .collect();
            for slot in 0..7 {
                assert!(near(&probes, &want, slot), "slot {slot}: {probes:?}");
            }
        }
    }
    let link: Vec<&str> = link.iter().map(String::as_str).collect();
    ok(&d, false, "tiffsep", &[], "sp");
    ok(&d, false, "tiffsep", &link, "sl");
    let (plain, linked) = (probes(&d, "tiffsep", "sp"), probes(&d, "tiffsep", "sl"));
    let name = |ink: &str| -> String {
        plain
            .keys()
            .find(|name| name.contains(ink))
            .unwrap_or_else(|| panic!("no plate {ink}: {:?}", plain.keys()))
            .clone()
    };
    assert_eq!(plain.len(), linked.len());
    assert_ne!(plain[&name("Cyan")], plain[&name("Magenta")]);
    assert_eq!(linked[&name("Cyan")], plain[&name("Magenta")]);
    assert_eq!(linked[&name("Magenta")], plain[&name("Cyan")]);
    assert_eq!(linked[&name("Yellow")], plain[&name("Yellow")]);
    assert_eq!(linked[&name("Black")], plain[&name("Black")]);
}

/// One page of 200 × 200 pt with `content` and `resources`; `more` are the objects from
/// 5 on.
fn page_200(content: &str, resources: &str, more: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
    ];
    objs.extend(more);
    raw(&objs)
}

/// 16 Helvetica glyphs of 20 pt, each by its own `Tj` at a whole point (a whole pixel at
/// `-r72`).
fn grid() -> String {
    let mut out = String::from("BT /H 20 Tf 10 120 Td ");
    for (i, glyph) in "HambugeofnstivBR".chars().enumerate() {
        if i == 8 {
            out += "-154 -50 Td ";
        } else if i > 0 {
            out += "22 0 Td ";
        }
        out += &format!("({glyph}) Tj ");
    }
    out + "ET"
}

/// Our run of `in.pdf` in `d` with `keys`, code 0: the bytes of the output file `out`. A PNG
/// device runs without the profile keys of `run`, which name a CMYK output profile.
fn ours(d: &Path, device: &str, keys: &[&str], out: &str) -> Vec<u8> {
    let done = if device.starts_with("png") {
        let line = format!("-sDEVICE={device}");
        let mut args = vec!["-q", "-dBATCH", "-dNOPAUSE", "-r72", line.as_str()];
        args.extend_from_slice(keys);
        args.extend_from_slice(&["-o", out, "in.pdf"]);
        common::call(&common::bin(), &args, d)
    } else {
        run(d, false, device, keys, out)
    };
    assert!(
        done.status.success(),
        "{device} {keys:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    std::fs::read(d.join(out)).expect("output file")
}

/// With `-dNOCACHE` the GRID is the pixel-centre fill of its glyph outlines. At whole-pixel
/// origins the integer and the exact origin coincide, so the outline fill equals the text
/// clip of the twin (`7 Tr` at `0.2 i`, then K over the page; gs: `twin:nc_cmyk`,
/// `twin:nc_rgb` 0 on `d_g`). `tiff32nc` takes the flag through `ifpdf-separate`, `png16m`
/// through the device path of the preview.
#[test]
fn nocache_fills_glyph_outlines() {
    let font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec();
    let resources = "/Font << /H 5 0 R >>";
    let page = dir("s1123_u1_page");
    let content = format!("0 0 0 1 k {}", grid());
    std::fs::write(
        page.join("in.pdf"),
        page_200(&content, resources, vec![font.clone()]),
    )
    .unwrap();
    let twin = dir("s1123_u1_twin");
    let clip = format!(
        "0.2 i {} 0 0 0 1 k 0 0 200 200 re f",
        grid().replacen("BT ", "BT 7 Tr ", 1)
    );
    std::fs::write(twin.join("in.pdf"), page_200(&clip, resources, vec![font])).unwrap();
    for (device, out) in [("tiff32nc", "r.tif"), ("png16m", "r.png")] {
        let nocache = ours(&page, device, &["-dNOCACHE"], &format!("n{out}"));
        let plain = ours(&page, device, &[], &format!("g{out}"));
        let clipped = ours(&twin, device, &[], &format!("t{out}"));
        assert!(
            nocache == clipped,
            "{device}: -dNOCACHE is not the clip twin"
        );
        assert!(nocache != plain, "{device}: -dNOCACHE changes nothing");
    }
}

/// With text anti-aliasing `-dNOCACHE` changes nothing (gs `aa` 0).
#[test]
fn nocache_no_effect_with_text_antialiasing() {
    let d = dir("s1123_u2");
    let content = format!("0 0 0 1 k {}", grid());
    let font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec();
    std::fs::write(
        d.join("in.pdf"),
        page_200(&content, "/Font << /H 5 0 R >>", vec![font]),
    )
    .unwrap();
    let aa = "-dTextAlphaBits=4";
    let nocache = ours(&d, "png16m", &[aa, "-dNOCACHE"], "n.png");
    let plain = ours(&d, "png16m", &[aa], "g.png");
    assert!(nocache == plain, "-dNOCACHE acts with anti-aliasing");
}

/// A Type 3 `d1` glyph that fills its box and then strokes a square inside it, with
/// `-dNOCACHE`, equals the same glyph by `d0` without it: outside the cache a stroke is
/// painted in the stroke colour over the fill (gs `f_t3stk`, under the compositor `c_stk`
/// `twin:nc` 0), the refused-cache cut does not touch it and both origins round alike at a
/// whole point. Two arms: the opaque page and a page whose resources hold an unused `/BM
/// /Multiply`, which turns the compositor on while the text is painted at Normal, where the
/// paint order shows.
#[test]
fn nocache_type3_strokes_in_stroke_colour() {
    let font = |proc_: &str| {
        vec![
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
              /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /D 6 0 R >> \
              /Encoding << /Type /Encoding /Differences [68 /D] >> /FirstChar 68 \
              /LastChar 68 /Widths [1000] /Resources << >> >>"
                .to_vec(),
            stream_bytes("", proc_.as_bytes()),
            b"<< /Type /ExtGState /BM /Multiply >>".to_vec(),
        ]
    };
    let show = "0 0 0 1 k 1 0 0 0 K BT /T 20 Tf 1 0 0 1 50 50 Tm (D) Tj ET";
    for (arm, resources) in [
        ("opaque", "/Font << /T 5 0 R >>"),
        (
            "compositor",
            "/Font << /T 5 0 R >> /ExtGState << /A 7 0 R >>",
        ),
    ] {
        let d1 = dir(&format!("s1123_u3_{arm}_d1"));
        let proc_ = "1000 0 0 0 600 600 d1 0 0 600 600 re f 50 w 100 100 400 400 re S";
        std::fs::write(d1.join("in.pdf"), page_200(show, resources, font(proc_))).unwrap();
        let d0 = dir(&format!("s1123_u3_{arm}_d0"));
        let proc_ = "1000 0 d0 0 0 600 600 re f 50 w 100 100 400 400 re S";
        std::fs::write(d0.join("in.pdf"), page_200(show, resources, font(proc_))).unwrap();
        let nocache = ours(&d1, "tiff32nc", &["-dNOCACHE"], "n.tif");
        let plain = ours(&d1, "tiff32nc", &[], "g.tif");
        let twin = ours(&d0, "tiff32nc", &[], "t.tif");
        assert!(nocache == twin, "{arm}: -dNOCACHE is not the d0 twin");
        assert!(nocache != plain, "{arm}: -dNOCACHE changes nothing");
    }
}

/// `-dNOCACHE` on a page with a Type 0 font over a CIDFontType0 is refused before any
/// render; over a CIDFontType2 it is not.
#[test]
fn nocache_refuses_cid_type0() {
    let fixture = |name: &str| {
        std::fs::read(repo(&format!("crates/ifpdf-font/tests/fixtures/{name}"))).expect("fixture")
    };
    let type0 = |sub: &str, key: &str, program: Vec<u8>| {
        let map = if sub == "CIDFontType2" {
            " /CIDToGIDMap /Identity"
        } else {
            ""
        };
        vec![
            b"<< /Type /Font /Subtype /Type0 /BaseFont /S1123X /Encoding /Identity-H \
              /DescendantFonts [6 0 R] >>"
                .to_vec(),
            format!(
                "<< /Type /Font /Subtype /{sub} /BaseFont /S1123X /CIDSystemInfo << \
                 /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 600 \
                 /FontDescriptor 7 0 R{map} >>"
            )
            .into_bytes(),
            format!(
                "<< /Type /FontDescriptor /FontName /S1123X /Flags 4 \
                 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                 /CapHeight 700 /StemV 80 /{key} 8 0 R >>"
            )
            .into_bytes(),
            program,
        ]
    };
    let content = "0 0 0 1 k BT /F 20 Tf 20 100 Td <0024002500260027> Tj ET";
    let resources = "/Font << /F 5 0 R >>";
    let c0 = dir("s1123_u4_c0");
    let cff = stream_bytes("/Subtype /CIDFontType0C", &fixture("cid-fdarray.cff"));
    std::fs::write(
        c0.join("in.pdf"),
        page_200(content, resources, type0("CIDFontType0", "FontFile3", cff)),
    )
    .unwrap();
    let done = run(&c0, false, "tiff32nc", &["-dNOCACHE"], "r.tif");
    let text = String::from_utf8_lossy(&done.stderr).into_owned();
    assert_eq!(done.status.code(), Some(1), "{text}");
    assert!(text.contains("switch.unsupported"), "{text}");
    assert!(text.contains("CIDFontType0"), "{text}");
    assert!(!c0.join("r.tif").exists(), "a file is written");
    let c2 = dir("s1123_u4_c2");
    let ttf = stream_bytes("", &fixture("pdfetest-sans.ttf"));
    std::fs::write(
        c2.join("in.pdf"),
        page_200(content, resources, type0("CIDFontType2", "FontFile2", ttf)),
    )
    .unwrap();
    ok(&c2, false, "tiff32nc", &["-dNOCACHE"], "r");
}

/// Under `-dNOINTERPOLATE` an image with `/Interpolate true` is drawn as without the key, and a
/// stencil mask as its samples after gs's 4 × 4 smoothing, also without the key. `tiffsep` takes
/// the filter through `ifpdf-separate`, `png16m` through the device path of the preview;
/// `pngalpha` is k = 4 by default, and gs applies the switch there too (`s240_aa`).
#[test]
fn nointerpolate_draws_smoothed_masks_and_plain_images() {
    //
    const MASK: [u8; 8] = [0x38, 0xa7, 0x9c, 0x63, 0xc6, 0x39, 0xe5, 0x1c];
    /// Its 32 × 32 samples after the smoothing, read from gs output (`SMOOTHED`, same place).
    const SMOOTHED: [u32; 32] = [
        0x00fffe00, 0x00fff800, 0x00ffe000, 0x00ff8000, 0xf0fe01ff, 0xf0f807ff, 0xf0e01fff,
        0xf0c07fff, 0xf003ffe0, 0xe007ff80, 0xe007fe00, 0xc003f800, 0x81c0001f, 0x07e0007f,
        0x0fe000ff, 0x1fc001ff, 0xff8003f8, 0xff0007f0, 0xfe0007e0, 0xf8000381, 0x001fc003,
        0x007fe007, 0x01ffe007, 0x07ffc00f, 0xfffe030f, 0xfff8070f, 0xffe01f0f, 0xff807f0f,
        0x0001ff00, 0x0007ff00, 0x001fff00, 0x007fff00,
    ];
    let page = |name: &str, key: &str, side: u32, mask: &[u8]| {
        let d = dir(name);
        let image = |dict: &str, data: &[u8]| {
            stream_bytes(
                &format!("/Type /XObject /Subtype /Image {dict} {key}"),
                data,
            )
        };
        let objs = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 48 48] /Contents 4 0 R /Resources << \
              /XObject << /Gray 5 0 R /Mask 6 0 R >> >> >>"
                .to_vec(),
            stream_bytes(
                "",
                b"q 40 0 0 40 3.3 3.3 cm /Gray Do Q 0 0 0 1 k q 40 0 0 40 3.3 3.3 cm /Mask Do Q",
            ),
            image(
                "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8",
                &std::array::from_fn::<u8, 64, _>(|i| if i % 3 == 0 { 0xC0 } else { 0x40 }),
            ),
            image(
                &format!("/ImageMask true /Width {side} /Height {side} /BitsPerComponent 1"),
                mask,
            ),
        ];
        std::fs::write(d.join("in.pdf"), raw(&objs)).unwrap();
        d
    };
    let keyed = page("s240_t4_key", "/Interpolate true", 8, &MASK);
    let smoothed: Vec<u8> = SMOOTHED.iter().flat_map(|row| row.to_be_bytes()).collect();
    let twin = page("s240_t4_twin", "", 32, &smoothed);
    for (device, end) in [("tiffsep", "tif"), ("png16m", "png"), ("pngalpha", "png")] {
        let out = format!("{device}.{end}");
        ours(&keyed, device, &["-dNOINTERPOLATE"], &out);
        ours(&twin, device, &[], &out);
        assert!(
            files(&keyed, device) == files(&twin, device),
            "{device}: -dNOINTERPOLATE is not the twin without the key"
        );
    }
}
