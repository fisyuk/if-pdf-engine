//! 'Keep black' by the lcms modes. The expectations — the table
//! `ifpdf-icc/src/tests/kpreserve.tsv`: lcms 2.19.1 Homebrew through ctypes, not `ifpdf-icc`;
//! the group chain — the output of the same script and the gs numbers. 72 ppi; C, M, Y, K — the
//! first four plates; tolerance ±1 (8 bit — `cv >> 8` against the table rounding).
//!
//!
//!
//! Catches: a keep-black link (lcms K only, K plane) whose output ≠ the lcms table, or one that
//! acts where the mode must be `OFF` (identity, non-CMYK sources, groups, soft masks); axes: the
//! source (DeviceCMYK, ICCBased, image, shading, Indexed, spot) — the path that builds the link;
//! `/ri` and BPC — the intent and flag passed to the link; 8 and 16 bits — the output depth.
mod common;

use std::sync::Arc;

use common::{CGATS, GREY, ISOCOATED, PSO, Pdf, SRGB, open, render, stream};
use ifpdf_render::{Bits, KeepBlack, KeepCmyk, Options, Profiles, Samples};

const TABLE: &str = include_str!("../../ifpdf-icc/src/tests/kpreserve.tsv");

/// The table inputs in order.
const INPUTS: [&str; 8] = [
    "0 0 0 1",
    "0 0 0 0.5",
    "0 0 0 0.2",
    "0.2 0.3 0.4 0",
    "0.01 0 0 1",
    "0.5 0.4 0.3 0.6",
    "0.5 0 0 1",
    "0.5 0.3 0.2 0.1",
];

const MODES: [KeepCmyk; 2] = [KeepCmyk::LcmsKOnly, KeepCmyk::LcmsKPlane];

/// The table expectation: the lcms intent `code`, BPC, the input number; 16 and 8 bits.
fn table(code: u32, bpc: bool, n: usize) -> [[u16; 4]; 2] {
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        let v: Vec<u16> = line.split('\t').map(|x| x.parse().unwrap()).collect();
        if u32::from(v[0]) == code && (v[1] == 1) == bpc && usize::from(v[2]) == n {
            return [[v[7], v[8], v[9], v[10]], [v[11], v[12], v[13], v[14]]];
        }
    }
    panic!("no row {code} {bpc} {n}");
}

/// The lcms code of the mode at an intent (`None` — Relative, as without `/ri`).
fn code(keep: KeepCmyk, ri: Option<&str>) -> u32 {
    let intent = match ri {
        Some("Perceptual") => 0,
        None | Some("RelativeColorimetric") => 1,
        Some("Saturation") => 2,
        Some(_) => return 3,
    };
    // No `match` on `KeepCmyk` outside `ifpdf-color` (Ch1b will add variants).
    if keep == KeepCmyk::LcmsKOnly {
        intent + 10
    } else if keep == KeepCmyk::LcmsKPlane {
        intent + 13
    } else {
        intent
    }
}

fn profiles(cmyk: &[u8]) -> Profiles {
    Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(cmyk),
        Arc::from(ISOCOATED),
    )
}

fn options(profiles: &Profiles, keep: KeepCmyk, bpc: bool, bits: Bits) -> Options {
    let mut options = Options::new(72);
    options.profiles = profiles.clone();
    options.bits = bits;
    options.bpc = bpc;
    // Outside `ifpdf-color` — only `..KeepBlack::OFF`, Ch1b will add fields.
    //
    #[allow(clippy::needless_update)]
    let keep_black = KeepBlack {
        cmyk: keep,
        ..KeepBlack::OFF
    };
    options.keep_black = keep_black;
    options
}

fn cmyk_at(rendered: &ifpdf_render::Rendered, x: u32, y: u32) -> [u16; 4] {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let mut out = [0u16; 4];
    for (value, plane) in out.iter_mut().zip(&plates.planes) {
        *value = match &plane.samples {
            Samples::U8(v) => u16::from(v[at]),
            Samples::U16(v) => v[at],
        };
    }
    out
}

/// Whole plates: equality of pages.
fn plates(rendered: &ifpdf_render::Rendered) -> Vec<Vec<u16>> {
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.iter().map(|&b| u16::from(b)).collect(),
            Samples::U16(v) => v.clone(),
        })
        .collect()
}

fn run(pdf: &Pdf, options: &Options) -> ifpdf_render::Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options).unwrap_or_else(|e| panic!("render: {e}"))
}

/// The plates of two renders are byte-equal (without printing the arrays).
fn same(a: &ifpdf_render::Rendered, b: &ifpdf_render::Rendered, what: &str) {
    let (a, b) = (plates(a), plates(b));
    let diff = a
        .iter()
        .zip(&b)
        .flat_map(|(x, y)| x.iter().zip(y))
        .filter(|(x, y)| x != y)
        .count();
    assert!(a == b, "{what}: different samples {diff}");
}

fn near(got: [u16; 4], want: [u16; 4], what: &str) {
    let ok = got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1);
    assert!(ok, "{what}: {got:?}, expected {want:?} ±1");
}

/// Where the object's CMYK colour comes from.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// ICCBased `<CGATS>` (object 5).
    Icc,
    /// DeviceCMYK under `/DefaultCMYK` `<CGATS>`.
    Default,
    /// DeviceCMYK at `Profiles::cmyk` = the set's profile.
    Device,
}

/// Eight 10 × 10 squares of the table inputs in a row; `ri` — at the start of the content.
fn squares(source: Source, ri: Option<&str>, profile: &[u8]) -> Pdf {
    let mut content = ri.map(|ri| format!("/{ri} ri\n")).unwrap_or_default();
    for (i, v) in INPUTS.iter().enumerate() {
        let op = match source {
            Source::Icc => format!("/C cs {v} scn"),
            Source::Default | Source::Device => format!("{v} k"),
        };
        content.push_str(&format!("{op} {} 0 10 10 re f\n", 10 * i));
    }
    let mut pdf = Pdf::new("0 0 80 10", &content);
    match source {
        Source::Icc => pdf.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >>".into(),
        Source::Default => {
            pdf.resources = "/ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >>".into()
        }
        Source::Device => {}
    }
    pdf.objects.push(stream("/N 4", profile));
    pdf
}

fn square(rendered: &ifpdf_render::Rendered, n: usize) -> [u16; 4] {
    cmyk_at(rendered, 10 * n as u32 + 5, 5)
}

/// A vector, three sources (ICCBased, `/DefaultCMYK`, DeviceCMYK at `Profiles::cmyk`), 8 and 16
/// bits: the constants of the table of codes 11, 14 (Relative, BPC on).
#[test]
fn vector_three_sources() {
    for (source, set) in [
        (Source::Icc, profiles(ISOCOATED)),
        (Source::Default, profiles(ISOCOATED)),
        (Source::Device, profiles(CGATS)),
    ] {
        let pdf = squares(source, None, CGATS);
        for keep in MODES {
            for (bits, k) in [(Bits::Sixteen, 0), (Bits::Eight, 1)] {
                let rendered = run(&pdf, &options(&set, keep, true, bits));
                for n in 0..INPUTS.len() {
                    let want = table(code(keep, None), true, n)[k];
                    near(
                        square(&rendered, n),
                        want,
                        &format!("{source:?} {keep:?} {bits:?} {n}"),
                    );
                }
            }
        }
    }
}

/// `/ri` and BPC reach the keep link (ICCBased `<CGATS>`), one combination per code path:
/// Perceptual with BPC on — the intent (with BPC on, Perceptual and Relative differ at all 8
/// inputs of the table); Relative with BPC on and off — the BPC flag, both ways (in the table
/// only Relative changes with BPC beyond ±1); Absolute with BPC on — the branch 'Absolute =
/// `OFF`'. Saturation and the other BPC halves are cut: the per-intent values are
/// `modes_match_lcms_table` of `ifpdf-icc`, the cache index `cache_index_is_injective`.
#[test]
fn intents_and_bpc() {
    let set = profiles(ISOCOATED);
    for (ri, bpc) in [
        ("Perceptual", true),
        ("RelativeColorimetric", true),
        ("RelativeColorimetric", false),
        ("AbsoluteColorimetric", true),
    ] {
        let pdf = squares(Source::Icc, Some(ri), CGATS);
        let off = run(&pdf, &options(&set, KeepCmyk::Off, bpc, Bits::Eight));
        for keep in MODES {
            let rendered = run(&pdf, &options(&set, keep, bpc, Bits::Eight));
            if ri == "AbsoluteColorimetric" {
                same(&rendered, &off, &format!("{ri} {keep:?} {bpc}"));
                continue;
            }
            for n in 0..INPUTS.len() {
                let want = table(code(keep, Some(ri)), bpc, n)[1];
                near(
                    square(&rendered, n),
                    want,
                    &format!("{ri} {keep:?} BPC {bpc} {n}"),
                );
            }
        }
    }
}

/// Identity (profile = P): DeviceCMYK at `Profiles::cmyk` = `<ISO>` and ICCBased `<ISO>` — both
/// modes = `OFF` at `0.01 0 0 1` and `0.5 0.4 0.3 0.6`.
#[test]
fn identity_is_off() {
    for (source, set) in [
        (Source::Device, profiles(ISOCOATED)),
        (Source::Icc, profiles(ISOCOATED)),
    ] {
        let pdf = squares(source, None, ISOCOATED);
        let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
        for keep in MODES {
            let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
            for n in [4, 5] {
                assert_eq!(
                    square(&rendered, n),
                    square(&off, n),
                    "{source:?} {keep:?} {n}"
                );
            }
        }
    }
}

/// A 1 × 1 image ICCBased `<CGATS>` `0 0 0 1`, 8 and 16 bits; an axial shading ICCBased `<CGATS>`
/// from `0 0 0 1` to `0.5 0 0 1` — the ends (the `/Extend` continuations).
#[test]
fn image_and_shading() {
    let set = profiles(ISOCOATED);
    for (bpc_image, data) in [
        (8, vec![0, 0, 0, 255]),
        (16, vec![0, 0, 0, 0, 0, 0, 255, 255]),
    ] {
        let mut pdf = Pdf::new("0 0 10 10", "q 10 0 0 10 0 0 cm /Im Do Q");
        pdf.resources = "/XObject << /Im 6 0 R >>".into();
        pdf.objects.push(stream("/N 4", CGATS));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 \
                 /ColorSpace [/ICCBased 5 0 R] /BitsPerComponent {bpc_image}"
            ),
            &data,
        ));
        for keep in MODES {
            for (bits, k) in [(Bits::Sixteen, 0), (Bits::Eight, 1)] {
                let rendered = run(&pdf, &options(&set, keep, true, bits));
                let want = table(code(keep, None), true, 0)[k];
                near(
                    cmyk_at(&rendered, 5, 5),
                    want,
                    &format!("изображение {bpc_image} {keep:?} {bits:?}"),
                );
            }
        }
    }
    let pdf = shading_page();
    for keep in MODES {
        for (bits, k) in [(Bits::Sixteen, 0), (Bits::Eight, 1)] {
            let rendered = run(&pdf, &options(&set, keep, true, bits));
            for (x, n) in [(5, 0), (66, 6)] {
                let want = table(code(keep, None), true, n)[k];
                near(
                    cmyk_at(&rendered, x, 5),
                    want,
                    &format!("шейдинг {keep:?} {bits:?} {x}"),
                );
            }
        }
    }
}

/// An axial shading ICCBased `<CGATS>` (object 6) on a 72 × 10 page: `x` < 20 — `0 0 0 1`, `x` > 52
/// — `0.5 0 0 1`.
fn shading_page() -> Pdf {
    let mut pdf = Pdf::new("0 0 72 10", "/Sh sh");
    pdf.resources = "/Shading << /Sh 6 0 R >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    pdf.objects.push(shading_dict().into_bytes());
    pdf
}

fn shading_dict() -> String {
    "<< /ShadingType 2 /ColorSpace [/ICCBased 5 0 R] /Coords [20 0 52 0] /Extend [true true] \
     /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [0.5 0 0 1] /N 1 >> >>"
        .into()
}

/// Indexed over ICCBased `<CGATS>` (the table input `0 0 0 1`) and a spot colourant with the
/// alternate `<CGATS>` without its own plate (drawn by the alternate, tone 1 → `0 0 0 1`): the
/// table constants (T1).
#[test]
fn indexed_and_spot() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new(
        "0 0 20 10",
        "/I cs 0 scn 0 0 10 10 re f /S cs 1 scn 10 0 10 10 re f",
    );
    pdf.resources = "/ColorSpace << /I [/Indexed [/ICCBased 5 0 R] 0 <000000FF>] \
                     /S [/Separation /Spot [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>"
        .into();
    pdf.objects.push(stream("/N 4", CGATS));
    for keep in MODES {
        let mut options = options(&set, keep, true, Bits::Eight);
        options.unavailable = vec![b"Spot".to_vec()];
        let rendered = run(&pdf, &options);
        let want = table(code(keep, None), true, 0)[1];
        near(square(&rendered, 0), want, &format!("Indexed {keep:?}"));
        near(square(&rendered, 1), want, &format!("плашка {keep:?}"));
    }
}

/// Non-CMYK sources — ICCBased sRGB and Lab — at both modes = `OFF`.
#[test]
fn non_cmyk_sources_are_off() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new(
        "0 0 20 10",
        "/R cs 0.1 0.2 0.3 scn 0 0 10 10 re f /L cs 30 10 -20 scn 10 0 10 10 re f",
    );
    pdf.resources =
        "/ColorSpace << /R [/ICCBased 5 0 R] /L [/Lab << /WhitePoint [0.9642 1 0.8249] >>] >>"
            .into();
    pdf.objects.push(stream("/N 3", SRGB));
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
        same(&rendered, &off, &format!("{keep:?}"));
    }
}

/// A CMYK group ≠ P: an isolated group `/CS` ICCBased `<PSO>`, `/BM /Multiply`, on white; inside
/// `<CGATS>` `0 0 0 1` and `0 0 0 0.5`. Both modes — the chain 'the mode before the group, the
/// ordinary one after': 8 bits — the gs numbers ±1; `OFF` — the chain of the ordinary 1 (the script
/// output, 8-bit stack).
#[test]
fn group_cmyk_not_output() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new("0 0 20 10", "/GS0 gs /F Do");
    pdf.resources = "/ExtGState << /GS0 << /BM /Multiply >> >> /XObject << /F 7 0 R >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    pdf.objects.push(stream("/N 4", PSO));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 10] \
         /Group << /S /Transparency /I true /CS [/ICCBased 6 0 R] >> \
         /Resources << /ColorSpace << /C [/ICCBased 5 0 R] >> >>",
        b"/C cs 0 0 0 1 scn 0 0 10 10 re f /C cs 0 0 0 0.5 scn 10 0 10 10 re f",
    ));
    let chain = [[169, 168, 177, 197], [114, 94, 95, 41]];
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Eight));
        for (n, want) in chain.iter().enumerate() {
            near(square(&rendered, n), *want, &format!("группа {keep:?} {n}"));
        }
    }
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Eight));
    for (n, want) in [[186, 169, 152, 198], [111, 84, 81, 28]].iter().enumerate() {
        near(square(&off, n), *want, &format!("group OFF {n}"));
    }
}

/// A page group `/CS /DeviceRGB` (a page with transparency: `/BM /Multiply` on white, otherwise the
/// page group is not composed): `<CGATS>` `0 0 0 1` at both modes = `OFF` (the destination is not
/// CMYK); the group acts — `OFF` with it ≠ `OFF` without it.
#[test]
fn rgb_page_group_is_off() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new("0 0 10 10", "/GS0 gs /C cs 0 0 0 1 scn 0 0 10 10 re f");
    pdf.resources =
        "/ColorSpace << /C [/ICCBased 5 0 R] >> /ExtGState << /GS0 << /BM /Multiply >> >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    let plain = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    pdf.page
        .push_str(" /Group << /S /Transparency /CS /DeviceRGB >>");
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    assert_ne!(
        cmyk_at(&off, 5, 5),
        cmyk_at(&plain, 5, 5),
        "the page group has no effect"
    );
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
        same(&rendered, &off, &format!("{keep:?}"));
    }
}

/// A luminosity soft mask with a `<CGATS>` shading inside; under the mask — DeviceCMYK at
/// `Profiles::cmyk` = P (identity). The plates at both modes = `OFF`: a mask is not a colour.
#[test]
fn soft_mask_is_off() {
    let set = profiles(ISOCOATED);
    let mut pdf = Pdf::new("0 0 72 10", "/GS1 gs 0.2 0.3 0.4 0.5 k 0 0 72 10 re f");
    pdf.resources =
        "/ExtGState << /GS1 << /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    pdf.objects.push(shading_dict().into_bytes());
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 10] \
         /Group << /S /Transparency /I true /CS /DeviceGray >> \
         /Resources << /Shading << /Sh 6 0 R >> >>",
        b"/Sh sh",
    ));
    let off = run(&pdf, &options(&set, KeepCmyk::Off, true, Bits::Sixteen));
    for keep in MODES {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Sixteen));
        same(&rendered, &off, &format!("{keep:?}"));
    }
}

/// A shared `Arc<Profiles>` (`Profiles::cmyk` = `<CGATS>`, BPC on): the runs `OFF`, `LcmsKOnly`,
/// `OFF` with DeviceCMYK `0 0 0 1` — each has its own links (the cache index with the mode).
#[test]
fn shared_profiles_keep_modes_apart() {
    let set = profiles(CGATS);
    let mut pdf = Pdf::new("0 0 10 10", "0 0 0 1 k 0 0 10 10 re f");
    pdf.resources = String::new();
    let off = table(1, true, 0)[1];
    let k_only = table(11, true, 0)[1];
    for (keep, want) in [
        (KeepCmyk::Off, off),
        (KeepCmyk::LcmsKOnly, k_only),
        (KeepCmyk::Off, off),
    ] {
        let rendered = run(&pdf, &options(&set, keep, true, Bits::Eight));
        near(cmyk_at(&rendered, 5, 5), want, &format!("{keep:?}"));
    }
}

/// Determinism at a mode: threads 1 and 18 — byte for byte; a second process (this test, started
/// again) — the same plate hash.
#[test]
fn determinism() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let set = profiles(ISOCOATED);
    let mut hasher = DefaultHasher::new();
    for keep in MODES {
        for pdf in [squares(Source::Icc, None, CGATS), shading_page()] {
            let mut options = options(&set, keep, true, Bits::Sixteen);
            options.threads = 1;
            let one = plates(&run(&pdf, &options));
            options.threads = 18;
            assert!(
                plates(&run(&pdf, &options)) == one,
                "{keep:?}: threads 1 and 18"
            );
            one.hash(&mut hasher);
        }
    }
    let hash = format!("{:016x}", hasher.finish());
    if std::env::var_os("PDFE_KEEP_BLACK_CHILD").is_some() {
        println!("хеш {hash}");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "determinism",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("PDFE_KEEP_BLACK_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("хеш {hash}")),
        "another process: {stdout}"
    );
}
