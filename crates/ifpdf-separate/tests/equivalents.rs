//! Spot ink equivalents and the composite with spot inks (brief S1-16, R10, A5; step 4).
//!
//! - `failing_equivalent_keeps_the_plates` — without gs: an equivalent that cannot be computed (a
//!   function error of the alternate; brief S1-263 P2-3) — the page is drawn without 'draft', the
//!   ink is on its plate, it has no `Plane::equivalent`, the composite is without it, with a
//!   `pdf.content` note.
//! - `unready_alternate_keeps_the_plates` — without gs: an alternate of a kind that is not ready
//!   at an ink with its own plate (brief S1-252, part 2) — the page is drawn without 'draft', the
//!   ink has no `Plane::equivalent`, the composite is without it, with a `pdf.content` note.
//! - `few_results_equivalent_draws_the_draft_composite` — without gs: a tint function that leaves
//!   fewer results than outputs (S1-172 D3, the `tint_spot` page) — the page is drawn without
//!   'draft', and its composite is the 'draft' composite.
//! - `equivalents_and_composite_follow_gs` — on macOS with gs: `Plane::equivalent` of the spot inks
//!   = the numbers of `%%SeparationColor` of `tiffsep` (the recipe with the profiles `gsref.txt`),
//!   the operation composite = gs `p1.tif` byte for byte; the plates of all pages equal the
//!   reference. Pages: the colour synthetics of S1-15 (`color.tsv`, 'matched', the `gsref` set) and
//!   the cases of the step 0 measurements (`measurements.md` M1–M5: Z1, Z2, the first registration,
//!   ICCBased alternates, Lab, CalRGB, intent, `All` before the spot ink registration). The cases
//!   'by the standard' (`Expect::StandardAs`, S1–S10 of S1-15, decision 2026-11-29 'the standard is
//!   stronger than gs') — likewise, but the gs reference is taken from the twin: a file that gs
//!   draws by the standard. Outside macOS — skipped; `PDFE_GSREF_SKIP=1` — an explicit skip.
//!
//! Catches: spot ink equivalents ≠ `%%SeparationColor` of gs, plates or the operation composite ≠
//! gs, an unready alternate refusing the plates of its ink; axes: the page (colour synthetics,
//! measurements, twins) — the alternate space and its conversion path; spot plates present or
//! not — the composite with spot inks (S1-81-P7: process-only pages, the first of each family).

#[allow(dead_code)]
#[path = "../../ifpdf-render/tests/color/cases.rs"]
mod color_cases;
#[path = "../../ifpdf-color/tests/common/mod.rs"]
mod colorkit;
#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;
mod util;

use std::collections::BTreeSet;
use std::sync::Mutex;

use common::{Pdf, Set, Temp, cache, gs_ready, input, plates_hash, stream, to_gsref};
use ifpdf_plates::{Equivalent, Ink, TiffCompression, tiff_composite};
use ifpdf_render::{ColorKind, Error, Rendered, Samples, render};
use util::*;

const PPI: u32 = 72;

/// A type 4 with division by zero: the alternate function is not computed (as the case `EqT` of
/// `ifpdf-color`; gs is silent and writes `0 0 0 0`; by brief S1-263 P2-3 the ink is left out of
/// the composite only).
fn broken() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 div 0 0 0 }",
    )
}

fn render_page(pdf: &[u8], draft: bool) -> Result<Rendered, Error> {
    render_page_with(pdf, draft, &[])
}

/// [`render_page`]; `kinds` — the S1-50 kinds in the set (gs rules: Ts1 grey, Ts2 Lab, Ts3 Cal).
fn render_page_with(pdf: &[u8], draft: bool, kinds: &[ColorKind]) -> Result<Rendered, Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page reads");
    let mut options = common::gs_options(PPI);
    options.draft = draft;
    // S1-50 Ts5a: the names (a) in the set are a means of the alternate path
    // (`common::NAMES_MEANS`).
    options.unavailable = common::names_means();
    for &kind in kinds {
        options.color_gs = options.color_gs.with(kind);
    }
    render(&doc, &page, &options)
}

/// Colour synthetics pages that left 'matched' by kind Ts1 (brief S1-50, part 1, 'Sets with gs
/// references'; the same lines as `KIND_ROWS` of the set `ifpdf-render/tests/color.rs` on
/// `tiffsep`, the reasons are there): by the standard DeviceGray → K = 1 − g without a curve and
/// without an intent, ICCBased sGrey — by its own profile; gs — the K curve by the intent and the
/// link of the 'first event'. Our plates ≠ gs, the Ts1 count > 0; with kind Ts1 in the set the
/// plates and equivalents = gs. The composite of the `separate` operation is not compared with gs:
/// the operation API has no kind switch (brief S1-50: in the API — only `bpc`).
const GRAY_ROWS: &[&str] = &[
    "§10-G",
    "§10-G18",
    "КП-CG-Perceptual",
    "КП-CG-RelativeColorimetric",
    "КП-CG-Saturation",
    "КП-CG-AbsoluteColorimetric",
    "И-icc-gray",
    "И-icc-gray-ramp-RelativeColorimetric",
    "И-gray-icc-first",
    "И-gray-dev-first",
    "И-gray-alt-first",
    "И-gray-idx-icc",
    "И-gray-icc-abs",
    "И-gray-cs",
    "И-gray-cs-after",
    "И-gray-cs-other",
    "И-gray-cs-fill",
    "О-cache-intent",
];

/// Pages that left 'matched' by kinds Ts2 and Ts3 (brief S1-50, part 2; the same `tiffsep` lines as
/// `KIND_ROWS` of the set `ifpdf-render/tests/color.rs`, and the page of measurement M3): page,
/// kind and reason. By the standard the plates or equivalents ≠ gs, the count of each kind of the
/// line > 0; with the kinds of the line in the set (and Ts1, if the page is in [`GRAY_ROWS`]) the
/// plates and equivalents = gs; the operation composite is not compared with gs (as for
/// [`GRAY_ROWS`]).
const LAB_CAL_ROWS: &[(&str, ColorKind, &str)] = &[
    // §10, family G: and CalGray (Ts1 — by `GRAY_ROWS`).
    ("§10-G", ColorKind::Cal, common::CAL_WHY),
    ("§10-R", ColorKind::LabWhite, common::LAB_WHITE_WHY),
    ("И-calrgb-0", ColorKind::Cal, common::CAL_WHY),
    ("И-calgray-0", ColorKind::Cal, common::CAL_WHY),
    ("И-calrgb-1", ColorKind::Cal, common::CAL_WHY),
    ("И-calgray-1", ColorKind::Cal, common::CAL_WHY),
    ("О-lab-OP0", ColorKind::LabWhite, common::LAB_WHITE_WHY),
    ("О-lab-OP1", ColorKind::LabWhite, common::LAB_WHITE_WHY),
    // The CalRGB D65 γ 2.2 alternate of spot ink `C0`: plates = gs, equivalent ≠.
    ("М3 icc lab calrgb", ColorKind::Cal, common::CAL_WHY),
    // S1-50 landing 8 (D:312): C12 in the set of this row — ISO 18619 at Saturation from PSO
    // leaves gs (the lcms black point compensation); the `tiffsep` row of `color.rs`.
    (
        "И-icc-pso-saturation",
        ColorKind::BpcIso,
        "C12: ISO 18619 black point compensation at Saturation",
    ),
];

/// The S1-50 kinds of the line `name`: Ts1 by [`GRAY_ROWS`], Ts2 and Ts3 by [`LAB_CAL_ROWS`].
fn kinds_of(name: &str) -> Vec<ColorKind> {
    let gray = GRAY_ROWS.contains(&name).then_some(ColorKind::Gray);
    gray.into_iter()
        .chain(
            LAB_CAL_ROWS
                .iter()
                .filter(|(case, ..)| *case == name)
                .map(|&(_, kind, _)| kind),
        )
        .collect()
}

/// Two spot inks: `Good` with the alternate DeviceCMYK is painted directly, `Bad` with the
/// alternate `bad` — `bad_ops` (painting or one registration `cs`).
fn two_spots(bad: &str, bad_ops: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(
        "0 0 8 8",
        &format!("0.2 0 0 0 k 0 0 8 8 re f /G cs 1 scn 0 0 4 8 re f {bad_ops}"),
    );
    pdf.resources = format!(
        "/ColorSpace << /G [/Separation /Good /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
         /C0 [0 0 0 0] /C1 [0 0.5 0 0] /N 1 >>] /B [/Separation /Bad {bad}] >>"
    );
    pdf.objects = objects;
    pdf.bytes()
}

/// An alternate function error (brief S1-263 P2-3; gs is silent and writes `0 0 0 0`, S1-263
/// measure `p2` `eqv_err1`): the page is drawn without 'draft', the ink `Bad` is on its plate, it
/// has no `Plane::equivalent`, one `pdf.content` note names it, the operation gives neither
/// `render.not_ready` nor `render.draft`, and its composite is that of the plates with an
/// equivalent. Catches the page refusal kept and the ink put back into the composite.
#[test]
fn failing_equivalent_keeps_the_plates() {
    let pdf = two_spots(
        "/DeviceCMYK 5 0 R",
        "/B cs 0.5 scn 2 2 4 4 re f",
        vec![broken()],
    );
    let rendered = render_page(&pdf, false).expect("drawn without 'draft'");
    let planes = &rendered.plates.planes;
    let named: Vec<(&[u8], bool)> = planes
        .iter()
        .map(|p| (p.name.as_bytes(), p.equivalent.is_some()))
        .collect();
    assert_eq!(
        named,
        [
            (&b"Cyan"[..], true),
            (b"Magenta", true),
            (b"Yellow", true),
            (b"Black", true),
            (b"Good", true),
            (b"Bad", false)
        ]
    );
    let notes = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content" && w.text.starts_with("colourant Bad: "))
        .count();
    assert_eq!(notes, 1, "{:?}", rendered.warnings);
    let engine = engine();
    let normal = run(
        &engine,
        sep::Options {
            ppi: PPI,
            bpc: true,
            ..Default::default()
        },
        &pdf,
    );
    assert!(
        !normal
            .outcome
            .messages
            .iter()
            .any(|m| m.code == "render.not_ready" || m.code == "render.draft"),
        "{:?}",
        normal.outcome.messages
    );
    let inks: Vec<(Ink<'_>, Equivalent)> = planes
        .iter()
        .filter_map(|p| match (&p.samples, p.equivalent) {
            (Samples::U8(v), Some(e)) => Some((Ink::U8(v), Equivalent(e))),
            _ => None,
        })
        .collect();
    let (w, h) = (rendered.plates.width, rendered.plates.height);
    let want = tiff_composite(w, h, &inks, PPI, TiffCompression::Lzw, u64::MAX).unwrap();
    assert_eq!(output(&normal, "p1.tif").bytes, want);
    let Samples::U8(bad) = &planes[5].samples else {
        unreachable!()
    };
    assert!(bad.iter().any(|&v| v > 0), "the plate of Bad is painted");
}

/// A not-ready kind of the alternate (CalRGB without nine numbers of `/Matrix`) at a spot ink with
/// its own plate, only registered (`cs`, Z4) or painted (brief S1-252, part 2; ISO 32000-2
/// §8.6.6.4: with the colourant available the alternate is not used): the page is drawn without
/// 'draft', the ink is on its plate if painted, it has no `Plane::equivalent`, a `pdf.content`
/// note names it, and the operation composite is that of the plates with an equivalent.
#[test]
fn unready_alternate_keeps_the_plates() {
    let engine = engine();
    for (ops, painted) in [("/B cs", false), ("/B cs 0.5 scn 2 2 4 4 re f", true)] {
        let pdf = two_spots(
            "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Matrix [1 0 0] >>] << /FunctionType 2 \
             /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>",
            ops,
            Vec::new(),
        );
        let rendered = render_page(&pdf, false).expect("drawn without 'draft'");
        let planes = &rendered.plates.planes;
        let named: Vec<(&[u8], bool)> = planes
            .iter()
            .map(|p| (p.name.as_bytes(), p.equivalent.is_some()))
            .collect();
        assert_eq!(
            named,
            [
                (&b"Cyan"[..], true),
                (b"Magenta", true),
                (b"Yellow", true),
                (b"Black", true),
                (b"Good", true),
                (b"Bad", false)
            ]
        );
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.code == "pdf.content" && w.text.starts_with("colourant Bad: ")),
            "{:?}",
            rendered.warnings
        );
        let normal = run(
            &engine,
            sep::Options {
                ppi: PPI,
                bpc: true,
                ..Default::default()
            },
            &pdf,
        );
        assert_ne!(
            normal.outcome.status,
            Status::Error,
            "{:?}",
            normal.outcome.messages
        );
        let inks: Vec<(Ink<'_>, Equivalent)> = planes
            .iter()
            .filter_map(|p| match (&p.samples, p.equivalent) {
                (Samples::U8(v), Some(e)) => Some((Ink::U8(v), Equivalent(e))),
                _ => None,
            })
            .collect();
        let (w, h) = (rendered.plates.width, rendered.plates.height);
        let want = tiff_composite(w, h, &inks, PPI, TiffCompression::Lzw, u64::MAX).unwrap();
        assert_eq!(output(&normal, "p1.tif").bytes, want);
        let Samples::U8(bad) = &planes[5].samples else {
            unreachable!()
        };
        assert_eq!(bad.iter().any(|&v| v > 0), painted);
    }
}

/// S1-172 D3: the `tint_spot` page of `docs/tasks/S1-172/method/s1172_gen.py`, a Separation
/// whose tint function leaves three results for four outputs. gs `tiffsep` draws it as the
/// engine 'draft' does (`gssep` = `draftsep` in `docs/tasks/S1-172/measurements.md`); without
/// 'draft' the operation gives no error, and its composite is the 'draft' composite.
#[test]
fn few_results_equivalent_draws_the_draft_composite() {
    let mut pdf = Pdf::new(
        "0 0 200 200",
        "0.2 0 0 0 k 0 0 200 200 re f /CS0 cs 0.7 scn 20 20 100 100 re f",
    );
    pdf.resources = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK 5 0 R] >>".to_string();
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup dup }",
    )];
    let pdf = pdf.bytes();
    let engine = engine();
    let options = |draft| sep::Options {
        ppi: PPI,
        draft,
        ..Default::default()
    };
    let normal = run(&engine, options(false), &pdf);
    assert_ne!(
        normal.outcome.status,
        Status::Error,
        "{:?}",
        normal.outcome.messages
    );
    let draft = run(&engine, options(true), &pdf);
    assert_ne!(
        draft.outcome.status,
        Status::Error,
        "{:?}",
        draft.outcome.messages
    );
    assert_eq!(
        output(&normal, "p1.tif").bytes,
        output(&draft, "p1.tif").bytes
    );
}

/// S1-189 D4 (measure `s1189_psd`): the page of
/// [`few_results_equivalent_draws_the_draft_composite`] written as PSD without 'draft'. gs
/// `psdcmyk` writes that spot plate as the same page whose tint function is `{ pop 0 0 0 1 }`
/// (`ps_fill` and `eq_rgbshort` have the bytes of `eq_0001`): the operation gives no error, and
/// `p1.psd` equals that page's. Catches the refusal and the 'draft' white or another value in
/// resource 1007.
#[test]
fn few_results_equivalent_writes_psd_black() {
    let page = |function: &[u8]| {
        let mut pdf = Pdf::new(
            "0 0 200 200",
            "0.2 0 0 0 k 0 0 200 200 re f /CS0 cs 0.7 scn 20 20 100 100 re f",
        );
        pdf.resources = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK 5 0 R] >>".to_string();
        pdf.objects = vec![stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            function,
        )];
        pdf.bytes()
    };
    let engine = engine();
    let options = sep::Options {
        ppi: PPI,
        format: sep::Format::Psd,
        composite: false,
        compression: sep::Compression::None,
        ..Default::default()
    };
    let short = run(&engine, options.clone(), &page(b"{ dup dup }"));
    assert_ne!(
        short.outcome.status,
        Status::Error,
        "{:?}",
        short.outcome.messages
    );
    let black = run(&engine, options, &page(b"{ pop 0 0 0 1 }"));
    assert_ne!(
        black.outcome.status,
        Status::Error,
        "{:?}",
        black.outcome.messages
    );
    assert!(
        output(&short, "p1.psd").bytes == output(&black, "p1.psd").bytes,
        "the PSD differs from that of the function {{ pop 0 0 0 1 }}"
    );
}

// ---------- comparison with gs ----------

/// Pages of the step 0 measurements: name and PDF. Cells 4 × 4 pt, profiles — the set `gsref`.
fn measured_pages() -> Vec<(String, Vec<u8>)> {
    let cmyk =
        |c1: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1 >>");
    let rgb = |c1: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [{c1}] /N 1 >>");
    let cell = |k: usize| format!("{} 0 4 4 re f", 4 * k);
    let mut pages = Vec::new();
    let mut page = |name: &str, content: String, resources: String, objects: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new("0 0 64 8", &content);
        pdf.resources = resources;
        pdf.objects = objects;
        pages.push((name.to_string(), pdf.bytes()));
    };
    // Z1, Z2: Separation with the alternate DeviceCMYK and DeviceRGB.
    page(
        "З1-З2 separation",
        format!(
            "/A cs 1 scn {} /B cs 1 scn {} /R cs 1 scn {}",
            cell(0),
            cell(1),
            cell(2)
        ),
        format!(
            "/ColorSpace << /A [/Separation /S1 /DeviceCMYK {}] /B [/Separation /S2 /DeviceCMYK \
             {}] /R [/Separation /SpotR /DeviceRGB {}] >>",
            cmyk("0.2 0.4 0.6 0.8"),
            cmyk("0.123 0.456 0.789 0.333"),
            rgb("1 0 0")
        ),
        Vec::new(),
    );
    // DeviceN (x, y) → (0.3x, 0.6y, 0, 0); with `/Colorants` at DX — the entry outweighs the
    // function.
    let devn = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.6 mul exch 0.3 mul exch 0 0 }",
    );
    let colorants = format!(
        "<< /Colorants << /DX [/Separation /DX /DeviceCMYK {}] >> >>",
        cmyk("0 0 0.9 0")
    );
    page(
        "З2 devicen",
        format!("/N cs 1 1 scn {}", cell(0)),
        "/ColorSpace << /N [/DeviceN [/DX /DY] /DeviceCMYK 5 0 R] >>".into(),
        vec![devn.clone()],
    );
    page(
        "З2 devicen colorants",
        format!("/N cs 1 1 scn {}", cell(0)),
        format!("/ColorSpace << /N [/DeviceN [/DX /DY] /DeviceCMYK 5 0 R {colorants}] >>"),
        vec![devn.clone()],
    );
    // One name with two alternates — by the first registration, both orders (M1, M2).
    for (name, first, second) in [("З2 first A-B", "A", "B"), ("З2 first B-A", "B", "A")] {
        page(
            name,
            format!(
                "/{first} cs 1 scn {} /{second} cs 1 scn {}",
                cell(0),
                cell(1)
            ),
            format!(
                "/ColorSpace << /A [/Separation /SpotA /DeviceCMYK {}] /B [/Separation /SpotA \
                 /DeviceCMYK {}] >>",
                cmyk("0.5 0 0 0"),
                cmyk("0 0.5 0 0")
            ),
            Vec::new(),
        );
    }
    for (name, content) in [
        ("М2 devicen-separation", "/N cs 1 1 scn {0} /X cs 1 scn {1}"),
        ("М2 separation-devicen", "/X cs 1 scn {1} /N cs 1 1 scn {0}"),
    ] {
        page(
            name,
            content.replace("{0}", &cell(0)).replace("{1}", &cell(1)),
            format!(
                "/ColorSpace << /N [/DeviceN [/DX /DY] /DeviceCMYK 5 0 R] /X [/Separation /DX \
                 /DeviceCMYK {}] >>",
                cmyk("0 0 0.9 0")
            ),
            vec![devn.clone()],
        );
    }
    // The alternates ICCBased (sRGB), Lab, CalRGB (M3).
    let srgb = stream("/N 3", common::SRGB);
    page(
        "М3 icc lab calrgb",
        format!(
            "/I cs 1 scn {} /L cs 1 scn {} /C cs 1 scn {}",
            cell(0),
            cell(1),
            cell(2)
        ),
        format!(
            "/ColorSpace << /I [/Separation /I0 [/ICCBased 5 0 R] {}] /L [/Separation /L0 [/Lab \
             << /WhitePoint [0.9642 1 0.8249] >>] << /FunctionType 2 /Domain [0 1] /C0 [100 0 \
             0] /C1 [50 20 -30] /N 1 >>] /C [/Separation /C0 [/CalRGB << /WhitePoint [0.9505 1 \
             1.089] /Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 \
             0.1805 0.0722 0.9505] >>] {}] >>",
            rgb("0.2 0.7 0.3"),
            rgb("1 0 0")
        ),
        vec![srgb],
    );
    // The intent (M5): without `ri`; `ri` and `/RI` before `cs`; `ri` after `cs`; `q … cs Q`.
    let intent = "/ColorSpace << /R [/Separation /SpotR /DeviceRGB << /FunctionType 2 /Domain \
                  [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>] >> /ExtGState << /P << /RI \
                  /Perceptual >> >>";
    for (name, content) in [
        ("М5 без ri", "/R cs 1 scn {0}"),
        ("М5 ri до cs", "/Perceptual ri /R cs 1 scn {0}"),
        ("М5 /RI до cs", "/P gs /R cs 1 scn {0}"),
        ("М5 ri после cs", "/R cs /Perceptual ri 1 scn {0}"),
        ("М5 q ri cs Q", "q /Perceptual ri /R cs Q /R cs 1 scn {0}"),
        ("М5 q ri Q", "q /Perceptual ri Q /R cs 1 scn {0}"),
    ] {
        page(
            name,
            content.replace("{0}", &cell(0)),
            intent.into(),
            Vec::new(),
        );
    }
    // `All` before the spot ink registration (M4): its plate carries the tone `All` and enters the
    // composite.
    page(
        "М4 all",
        format!(
            "/E cs 1 scn {} /A cs 0.5 scn {} /L cs 1 scn {}",
            cell(0),
            cell(1),
            cell(2)
        ),
        format!(
            "/ColorSpace << /E [/Separation /SpotEarly /DeviceCMYK {}] /A [/Separation /All \
             /DeviceCMYK {}] /L [/Separation /SpotLate /DeviceCMYK {}] /N [/Separation \
             /SpotNever /DeviceCMYK {}] >>",
            cmyk("0.5 0 0 0"),
            cmyk("0 0 0 1"),
            cmyk("0 0.5 0 0"),
            cmyk("0 0 0.5 0")
        ),
        Vec::new(),
    );
    pages
}

/// Pages 'by the standard' for the equivalent (S1–S5 of S1-15, decision 2026-11-29 'the standard is
/// stronger than gs'): a spot ink has a tint function that gs computes not by the standard at tone
/// 1 (Separation) or at the unit vector (DeviceN). Name, page, twin — the same spot ink with a
/// function that gs computes by the standard.
fn standard_pages() -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let cell = |k: usize| format!("{} 0 4 4 re f", 4 * k);
    let page = |space: &str, content: &str, objects: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new("0 0 64 8", content);
        pdf.resources = format!("/ColorSpace << /S {space} >>");
        pdf.objects = objects;
        pdf.bytes()
    };
    let separation = format!("/S cs 1 scn {} 0.5 scn {}", cell(0), cell(1));
    let calc = |domain: &str, program: &str| {
        stream(
            &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
            program.as_bytes(),
        )
    };
    let mut pages = Vec::new();
    // S5: `gt not` — at tone 1 by the standard false (C = 1), in gs `true not` — true (C = 0.5).
    // The twin — `le`.
    pages.push((
        "С5 not".to_string(),
        page(
            "[/Separation /SpotNot /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc("0 1", "{ dup 0.7 gt not { 0.5 mul } if 0.2 0 0 }")],
        ),
        page(
            "[/Separation /SpotNot /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc("0 1", "{ dup 0.7 le { 0.5 mul } if 0.2 0 0 }")],
        ),
    ));
    // S5 by registration only (`cs` without painting, the plate is empty): `pdf.by_standard` gives
    // one equivalent path (diff review of step 4, item 6).
    let only_cs = "0.2 0 0 0 k 0 0 8 8 re f /S cs";
    pages.push((
        "С5 not, только cs".to_string(),
        page(
            "[/Separation /SpotNotCs /DeviceCMYK 5 0 R]",
            only_cs,
            vec![calc("0 1", "{ dup 0.7 gt not { 0.5 mul } if 0.2 0 0 }")],
        ),
        page(
            "[/Separation /SpotNotCs /DeviceCMYK 5 0 R]",
            only_cs,
            vec![calc("0 1", "{ dup 0.7 le { 0.5 mul } if 0.2 0 0 }")],
        ),
    ));
    // S2: type 3 with `/Domain [0 2] /Bounds [1]` — tone 1 exactly on the boundary: by the standard
    // the right subfunction (`0 0.6 0 0`), in gs the left (`0.4 0 0 0`; diff review of step 4, item
    // 2). The twin — type 4 with the same value on [0, 1].
    let bounds = "[/Separation /SpotBounds /DeviceCMYK << /FunctionType 3 /Domain [0 2] \
                  /Functions [5 0 R 6 0 R] /Bounds [1] /Encode [0 1 0 1] >>]";
    let sub = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>").into_bytes()
    };
    pages.push((
        "С2 type 3 bounds".to_string(),
        page(
            bounds,
            &separation,
            vec![sub("0 0 0 0", "0.4 0 0 0"), sub("0 0.6 0 0", "0 1 0 0")],
        ),
        page(
            "[/Separation /SpotBounds /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc(
                "0 1",
                "{ dup 1 ge { pop 0 0.6 0 0 } { 0.4 mul 0 0 0 } ifelse }",
            )],
        ),
    ));
    // S4: an input beyond `/Domain` [0.2 0.7] — clamped by the standard (tone 1 → 0.7). The twin —
    // a clamp in the program at `/Domain [0 1]`.
    pages.push((
        "С4 domain".to_string(),
        page(
            "[/Separation /SpotDomain /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc("0.2 0.7", "{ dup 0.5 mul exch 1 exch sub 0 0 }")],
        ),
        page(
            "[/Separation /SpotDomain /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc(
                "0 1",
                "{ dup 0.2 lt { pop 0.2 } if dup 0.7 gt { pop 0.7 } if dup 0.5 mul exch 1 exch \
                 sub 0 0 }",
            )],
        ),
    ));
    // S4 at DeviceN: the zero of the unit vector is clamped too (to 0.2).
    let devn = "[/DeviceN [/DomA /DomB] /DeviceCMYK 5 0 R]";
    let devn_ops = format!("/S cs 1 0 scn {} 0 1 scn {}", cell(0), cell(1));
    let clamp = "dup 0.2 lt { pop 0.2 } if dup 0.7 gt { pop 0.7 } if";
    pages.push((
        "С4 devicen domain".to_string(),
        page(
            devn,
            &devn_ops,
            vec![stream(
                "/FunctionType 4 /Domain [0.2 0.7 0.2 0.7] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0.5 mul exch 0.8 mul exch 0 0 }",
            )],
        ),
        page(
            devn,
            &devn_ops,
            vec![stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                format!("{{ {clamp} exch {clamp} exch 0.5 mul exch 0.8 mul exch 0 0 }}").as_bytes(),
            )],
        ),
    ));
    // S3 at type 4: the first output 1.5 at `/Range [0 0.6 …]` — by the standard 0.6, in gs 1.5
    // (the DeviceCMYK clamp — 1). The twin — a clamp in the program.
    pages.push((
        "С3 type 4 range".to_string(),
        page(
            "[/Separation /SpotRange4 /DeviceCMYK 5 0 R]",
            &separation,
            vec![stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 0.6 0 1 0 1 0 1]",
                b"{ dup 0.5 add exch 0.3 0 }",
            )],
        ),
        page(
            "[/Separation /SpotRange4 /DeviceCMYK 5 0 R]",
            &separation,
            vec![calc(
                "0 1",
                "{ dup 0.5 add exch 0.3 0 4 -1 roll dup 0.6 gt { pop 0.6 } if 4 1 roll }",
            )],
        ),
    ));
    // S3 at type 3: its own `/Range` by the standard clamps the subfunction output. The twin — the
    // same `/Range` at type 2 subfunctions (gs applies it), at type 3 — without it.
    let t2 = |c0: &str, c1: &str, range: &str| {
        format!("<< /FunctionType 2 /Domain [0 1]{range} /C0 [{c0}] /C1 [{c1}] /N 1 >>")
            .into_bytes()
    };
    let range = " /Range [0 0.6 0 0.4 0 1 0 1]";
    let stitch = |range: &str| {
        format!(
            "[/Separation /SpotRange3 /DeviceCMYK << /FunctionType 3 /Domain [0 1]{range} \
             /Functions [5 0 R 6 0 R] /Bounds [0.45] /Encode [0 1 0 1] >>]"
        )
    };
    pages.push((
        "С3 type 3 range".to_string(),
        page(
            &stitch(range),
            &separation,
            vec![
                t2("0 0 0 0", "0.3 0.3 0 0", ""),
                t2("0 0 0.5 0", "1 1 0.5 0", ""),
            ],
        ),
        page(
            &stitch(""),
            &separation,
            vec![
                t2("0 0 0 0", "0.3 0.3 0 0", range),
                t2("0 0 0.5 0", "1 1 0.5 0", range),
            ],
        ),
    ));
    // S1: type 0 `/Order 3` with `/Encode [3 0]` — by the standard tone 1 → sample 0, gs does not
    // take `/Encode` into account (sample 3). The twin — `/Order 1` (at a grid node the same
    // sample).
    let samples: Vec<u8> = [
        [0x33, 0x10, 0, 0],
        [0x80, 0x20, 0, 0],
        [0xc0, 0x40, 0x10, 0],
        [0xff, 0x80, 0x20, 0],
    ]
    .concat();
    let sampled = |order: u8| {
        stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [4] \
                 /BitsPerSample 8 /Order {order} /Encode [3 0]"
            ),
            &samples,
        )
    };
    pages.push((
        "С1 type 0 order 3 encode".to_string(),
        page(
            "[/Separation /SpotOrder3 /DeviceCMYK 5 0 R]",
            &separation,
            vec![sampled(3)],
        ),
        page(
            "[/Separation /SpotOrder3 /DeviceCMYK 5 0 R]",
            &separation,
            vec![sampled(1)],
        ),
    ));
    pages
}

/// A known divergence of a page 'by the standard': our equivalent ≠ gs `%%SeparationColor` on the
/// page itself (otherwise the line is stale), the render and the operation have `pdf.by_standard`.
fn differs_from_gs(
    cache: &gsref::Cache,
    dir: &std::path::Path,
    name: &str,
    pdf: &[u8],
) -> Vec<String> {
    let mut errors = Vec::new();
    let rendered = match render_page(pdf, false) {
        Ok(rendered) => rendered,
        Err(e) => return vec![format!("{name}: рендер {e}")],
    };
    if !rendered
        .warnings
        .iter()
        .any(|w| w.code == ifpdf_color::BY_STANDARD)
    {
        errors.push(format!(
            "{name}: the render has no {}",
            ifpdf_color::BY_STANDARD
        ));
    }
    let op = run(
        &engine(),
        sep::Options {
            ppi: PPI,
            bpc: true,
            unavailable: common::names_means(),
            ..Default::default()
        },
        pdf,
    );
    if !op
        .outcome
        .messages
        .iter()
        .any(|m| m.code == ifpdf_color::BY_STANDARD)
    {
        errors.push(format!(
            "{name}: the operation has no {}",
            ifpdf_color::BY_STANDARD
        ));
    }
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, PPI);
    recipe.profiles = Some(Set::Gsref.recipe());
    let input = input(dir, &format!("{name}-gs"), pdf);
    let reference = {
        let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
        gsref::reference_full(cache, &input, 1, &recipe)
    };
    match reference {
        Ok((reference, _)) => {
            let ours: Vec<Option<[u16; 4]>> = rendered.plates.planes[4..]
                .iter()
                .map(|p| p.equivalent)
                .collect();
            let theirs: Vec<Option<[u16; 4]>> = reference
                .composite
                .iter()
                .flat_map(|c| c.colors.iter().map(|c| Some(*c)))
                .collect();
            if ours == theirs {
                errors.push(format!(
                    "{name}: by the standard, yet the equivalents matched gs ({ours:?}): the page is stale"
                ));
            }
        }
        Err(e) => errors.push(format!("{name}: нет эталона gs: {e:?}")),
    }
    errors
}

/// The gs reference is built by one process at once.
static GS: Mutex<()> = Mutex::new(());

/// The page `pdf` against the `tiffsep` reference with the composite, taken from `reference_pdf`
/// (for 'matched' — the same page, for 'by the standard' — the twin): errors as lines and the count
/// of spot inks. The plates must equal the reference: then the composite is compared too. `None`
/// — the page is skipped by the rule of [`kept`] and not rendered; `families` — the families
/// whose page without spot plates already ran.
fn against_gs(
    cache: &gsref::Cache,
    dir: &std::path::Path,
    name: &str,
    pdf: &[u8],
    reference_pdf: &[u8],
    families: &mut BTreeSet<String>,
) -> Option<(Vec<String>, usize)> {
    let mut errors = Vec::new();
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, PPI);
    recipe.profiles = Some(Set::Gsref.recipe());
    let input = input(dir, name, reference_pdf);
    let reference = {
        let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
        gsref::reference_full(cache, &input, 1, &recipe)
    };
    let reference = match reference {
        Ok((reference, _)) => reference,
        Err(e) => return Some((vec![format!("{name}: нет эталона gs: {e:?}")], 0)),
    };
    if !kept(name, &reference, families) {
        return None;
    }
    let Some(composite) = &reference.composite else {
        return Some((vec![format!("{name}: у эталона нет композита")], 0));
    };
    let theirs: Vec<(Vec<u8>, Option<[u16; 4]>)> = reference
        .plates
        .iter()
        .skip(4)
        .zip(&composite.colors)
        .map(|(p, c)| (p.name.clone(), Some(*c)))
        .collect();
    let equivalents = |rendered: &Rendered| -> Vec<(Vec<u8>, Option<[u16; 4]>)> {
        rendered.plates.planes[4..]
            .iter()
            .map(|p| (p.name.as_bytes().to_vec(), p.equivalent))
            .collect()
    };
    let kinds = kinds_of(name);
    if !kinds.is_empty() {
        match render_page(pdf, false) {
            Ok(own) => {
                // Ts1 (`GRAY_ROWS`) — by plates; Ts2, Ts3 — by plates or equivalents.
                let lab_cal = kinds.iter().any(|&k| k != ColorKind::Gray);
                if plates_hash(&to_gsref(&own.plates)) == plates_hash(&reference)
                    && (!lab_cal || equivalents(&own) == theirs)
                {
                    errors.push(format!(
                        "{name}: by the standard = gs, but the row is in GRAY_ROWS or LAB_CAL_ROWS"
                    ));
                }
                for &kind in &kinds {
                    if own.spent.color_gs_differs[kind.index()] == 0 {
                        errors.push(format!(
                            "{name}: ≠ gs without a count of kind {}",
                            kind.name()
                        ));
                    }
                }
            }
            Err(e) => errors.push(format!("{name}: рендер {e}")),
        }
    }
    let rendered = match render_page_with(pdf, false, &kinds) {
        Ok(rendered) => rendered,
        Err(e) => return Some((vec![format!("{name}: рендер {e}")], 0)),
    };
    let ours = equivalents(&rendered);
    if ours != theirs || reference.plates.len() - 4 != composite.colors.len() {
        errors.push(format!(
            "{name}: equivalents {ours:?}, %%SeparationColor {theirs:?}"
        ));
    }
    let spots = ours.len();
    if plates_hash(&to_gsref(&rendered.plates)) != plates_hash(&reference) {
        errors.push(format!("{name}: plates ≠ gs"));
    } else if kinds.is_empty() {
        let op = run(
            &engine(),
            sep::Options {
                ppi: PPI,
                bpc: true,
                unavailable: common::names_means(),
                ..Default::default()
            },
            pdf,
        );
        if op.outcome.status == Status::Error {
            errors.push(format!("{name}: operation {}", error_text(&op)));
        } else {
            let (w, h, cmyk) =
                gsref::read::tiff_composite(&output(&op, "p1.tif").bytes, 1 << 32).unwrap();
            if (w, h) != (composite.width, composite.height) || cmyk != composite.cmyk {
                let diff = cmyk
                    .iter()
                    .zip(&composite.cmyk)
                    .filter(|(a, b)| a != b)
                    .count();
                errors.push(format!("{name}: the composite ≠ gs p1.tif, bytes {diff}"));
            }
        }
    }
    Some((errors, spots))
}

/// Whether a page runs (S1-81-P7, decision 6), decided from its gs reference, taken before our
/// render: a page whose reference has spot plates (more than 4) always runs; of the others, the
/// first of each family — the page name up to its first `-` or space, so a twin (the original's
/// name with a suffix) falls into the original's family. The spot plates, the equivalents and the
/// composite with spot inks are the paths this test exists for; a process-only page differs from
/// the first of its family only in the colour path, which `ifpdf-render` tests against gs.
fn kept(name: &str, reference: &gsref::Rendered, families: &mut BTreeSet<String>) -> bool {
    if reference.plates.len() > 4 {
        return true;
    }
    let family = name.split(['-', ' ']).next().unwrap_or(name);
    families.insert(family.to_string())
}

/// The pages run by a rule decided at run time from the gs reference, taken before our render
/// (S1-81-P7, decision 6; [`kept`]): every page whose reference has spot plates (more than 4);
/// of the others, the first of each family, the family being the page name up to its first `-`
/// or space. A skipped page is not rendered; the printed counts give pages, rendered and with
/// spot inks.
#[test]
fn equivalents_and_composite_follow_gs() {
    if !gs_ready("equivalents_and_composite_follow_gs") {
        return;
    }
    let cache = cache();
    let inputs = Temp::new("separate-equivalents");
    // The page and the reference file: for 'by the standard' — the twin.
    let mut pages: Vec<(String, Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    let mut standard = 0;
    for c in color_cases::all() {
        if c.set != Set::Gsref {
            continue;
        }
        match c.expect {
            color_cases::Expect::Match => pages.push((c.name, c.pdf, None)),
            color_cases::Expect::StandardAs(_) => {
                let twin = c.twin.expect("a 'by the standard' one has a twin");
                pages.push((format!("{}-двойник", c.name), c.pdf, Some(twin)));
                standard += 1;
            }
            _ => {}
        }
    }
    let synthetic = pages.len();
    pages.extend(measured_pages().into_iter().map(|(n, p)| (n, p, None)));
    let measured = pages.len() - synthetic;
    let mut errors = Vec::new();
    // Equivalents 'by the standard': against the twin, and gs on the page itself — otherwise.
    let equivalents = standard_pages();
    for (name, pdf, _) in &equivalents {
        errors.extend(differs_from_gs(&cache, &inputs.0, name, pdf));
    }
    pages.extend(
        equivalents
            .into_iter()
            .map(|(n, p, twin)| (format!("{n}-двойник"), p, Some(twin))),
    );
    let (mut with_spots, mut rendered) = (0, 0);
    let mut families = BTreeSet::new();
    for (name, pdf, twin) in &pages {
        let reference = twin.as_ref().unwrap_or(pdf);
        let Some((e, spots)) = against_gs(&cache, &inputs.0, name, pdf, reference, &mut families)
        else {
            continue;
        };
        errors.extend(e);
        with_spots += usize::from(spots > 0);
        rendered += 1;
    }
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "equivalents and composite against gs{kept}: {} errors:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!(
        "equivalents and composite = gs: pages {} (colour synthetics {synthetic}, of them by the standard — against the twin — {standard}; measurements {measured}; equivalents by the standard — against the twin — {}), rendered {rendered}, with spot inks {with_spots}",
        pages.len(),
        pages.len() - synthetic - measured
    );
}
