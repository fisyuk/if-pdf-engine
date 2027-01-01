//! The render to an RGB or gray device (`Options::process`).
//!
//! The synthetics M1–M17, M19–M25: a 10 × 10 pt page (M25 — 72 × 72), a rectangle over the whole
//! page, the value is the central pixel. Columns: `png16m` — `Rgb`, `pngalpha` — `Rgb` + `alpha`,
//! `pnggray` — `Gray`.
//!
//!
//!
//!
//!
//!
//! Catches: a wrong value or a panic of the device (`Rgb`, `Gray`) render paths; axes: device — the
//! conversion to the device space, hostile inputs — the error paths on it.

mod common;

use std::sync::Arc;

use common::{Pdf, open, stream};
use ifpdf_render::{Bits, Options, Plates, Process, Profiles, Samples};

const GREY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// A gs measurement column.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Col {
    /// `png16m`.
    Rgb,
    /// `pngalpha`.
    Alpha,
    /// `pnggray`.
    Gray,
}

/// The measurement profiles: sGrey, sRGB, ISOcoated; the output — `output` or sRGB (`Gray` —
/// sGrey).
fn options(col: Col, output: Option<&[u8]>) -> Options {
    let mut o = Options::new(72);
    let out: &[u8] = output.unwrap_or(if col == Col::Gray { GREY } else { SRGB });
    o.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(COATED),
        Arc::from(out),
    );
    o.process = if col == Col::Gray {
        Process::Gray
    } else {
        Process::Rgb
    };
    o.alpha = col == Col::Alpha;
    o
}

/// The central pixel: the plane values in order.
fn center(plates: &Plates) -> Vec<u8> {
    let (w, h) = (plates.width as usize, plates.height as usize);
    let at = (h / 2) * w + w / 2;
    plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v[at],
            Samples::U16(v) => (v[at] >> 8) as u8,
        })
        .collect()
}

fn render(pdf: &[u8], options: &Options) -> Result<Plates, ifpdf_render::Error> {
    let doc = open(pdf);
    let page = doc.page(1).expect("page").expect("the page is readable");
    ifpdf_render::render(&doc, &page, options).map(|r| r.plates)
}

fn pixel(pdf: &[u8], col: Col) -> Vec<u8> {
    let plates = render(pdf, &options(col, None)).unwrap_or_else(|e| panic!("{col:?}: {e}"));
    center(&plates)
}

/// A `size` × `size` pt page.
fn page(size: u32, resources: &str, content: &str) -> Pdf {
    let mut pdf = Pdf::new(&format!("0 0 {size} {size}"), content);
    pdf.resources = resources.into();
    pdf
}

const RECT: &str = "0 0 10 10 re f";
const GS_HALF: &str = "/ExtGState << /G0 << /ca 0.5 >> >>";
const OP_ON: &str = "/ExtGState << /OP << /OP true /op true /OPM 1 >> >>";

/// Form 5 0 R with an isolated group `/CS space` and the content `content`.
fn in_group(space: &str, resources: &str, content: &str) -> Pdf {
    let mut pdf = page(10, "/XObject << /Fm0 5 0 R >>", "/Fm0 Do");
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {resources} >> \
             /Group << /S /Transparency /I true /CS {space} >>"
        ),
        content.as_bytes(),
    )];
    pdf
}

/// Expectations: `png16m`, `pnggray`, `pngalpha` (`None` — not measured).
struct Case {
    name: String,
    pdf: Pdf,
    rgb: Option<[u8; 3]>,
    gray: Option<u8>,
    alpha: Option<[u8; 4]>,
}

fn case(
    name: &str,
    pdf: Pdf,
    rgb: Option<[u8; 3]>,
    gray: Option<u8>,
    alpha: Option<[u8; 4]>,
) -> Case {
    Case {
        name: name.into(),
        pdf,
        rgb,
        gray,
        alpha,
    }
}

fn fill(color: &str) -> Pdf {
    page(10, "", &format!("{color} {RECT}"))
}

fn sep(name: &str, alt: &str, c0: &str, c1: &str) -> String {
    format!(
        "/ColorSpace << /CS0 [/Separation /{name} {alt} << /FunctionType 2 /Domain [0 1] \
         /C0 [{c0}] /C1 [{c1}] /N 1 >>] >>"
    )
}

/// NChannel M22: `[/Cyan /Spot]`, Process DeviceCMYK, the alternate is CMYK 0 0 1 0, `Spot` has 0 1
/// 0 0.
fn m22(tones: &str) -> Pdf {
    let mut pdf = page(
        10,
        "/ColorSpace << /CS0 [/DeviceN [/Cyan /Spot] /DeviceCMYK 5 0 R << /Subtype /NChannel \
         /Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta /Yellow /Black] >> \
         /Colorants << /Spot [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
         /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> >>] >>",
        &format!("/CS0 cs {tones} scn {RECT}"),
    );
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{pop pop 0 0 1 0}",
    )];
    pdf
}

/// M22 without its CMYK `/Process`: the names `names`, the attributes entry `process` (may be
/// empty), M22's `/Colorants`; the alternate is CMYK 0 0 1 0 by a function of as many inputs as
/// names.
fn m22_no_cmyk(names: &str, process: &str, tones: &str) -> Pdf {
    let mut pdf = page(
        10,
        &format!(
            "/ColorSpace << /CS0 [/DeviceN [{names}] /DeviceCMYK 5 0 R << /Subtype /NChannel \
             {process} /Colorants << /Spot [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
             /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> >>] >>"
        ),
        &format!("/CS0 cs {tones} scn {RECT}"),
    );
    let inputs = names.split_whitespace().count();
    let domain = vec!["0 1"; inputs].join(" ");
    let pops = vec!["pop"; inputs].join(" ");
    pdf.objects = vec![stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{{pops} 0 0 1 0}}").as_bytes(),
    )];
    pdf
}

/// NChannel M23: `[/Red /Green /Blue /Spot]`, Process DeviceRGB, `Spot` has no `/Colorants` entry;
/// the alternate is RGB 0 0 1.
fn m23(tones: &str) -> Pdf {
    let mut pdf = page(
        10,
        "/ColorSpace << /CS0 [/DeviceN [/Red /Green /Blue /Spot] /DeviceRGB 5 0 R \
         << /Subtype /NChannel /Process << /ColorSpace /DeviceRGB \
         /Components [/Red /Green /Blue] >> >>] >>",
        &format!("/CS0 cs {tones} scn {RECT}"),
    );
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{pop pop pop pop 0 0 1}",
    )];
    pdf
}

const CAL_RGB: &str = "/DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8] \
                       /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]";
const CAL_GRAY: &str = "/DefaultGray [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 1.8 >>]";

/// The synthetics M1–M17, M19–M25 with gs expectations.
fn synthetic() -> Vec<Case> {
    let op16 = format!("1 0 0 0 k {RECT} /OP gs 0 1 0 0 k {RECT}");
    let mut m12 = page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}"));
    m12.page
        .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
    let m10 = page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}"));
    let mut cases = vec![
        case(
            "m01",
            fill("0 1 0 rg"),
            Some([0, 255, 0]),
            Some(220),
            Some([0, 255, 0, 255]),
        ),
        case("m02", fill("0.5 g"), Some([127, 127, 127]), Some(127), None),
        case("m03", fill("0 0 0 1 k"), Some([26, 25, 24]), Some(26), None),
        case(
            "m04",
            fill("1 0 0 0 k"),
            Some([0, 158, 227]),
            Some(137),
            None,
        ),
        case(
            "m05",
            fill("1 0.5 0.25 rg"),
            Some([255, 127, 64]),
            Some(166),
            None,
        ),
        case(
            "m06",
            page(
                10,
                &sep("Red", "/DeviceRGB", "1 1 1", "0 0 1"),
                &format!("/CS0 cs 1 scn {RECT}"),
            ),
            Some([0, 0, 255]),
            Some(70),
            None,
        ),
        case(
            "m07",
            page(
                10,
                &sep("All", "/DeviceGray", "1", "0.5"),
                &format!("/CS0 cs 0.25 scn {RECT}"),
            ),
            Some([191, 191, 191]),
            Some(191),
            None,
        ),
        case(
            "m08",
            page(
                10,
                &sep("Cyan", "/DeviceCMYK", "0 0 0 0", "0 1 0 0"),
                &format!("/CS0 cs 1 scn {RECT}"),
            ),
            Some([230, 0, 125]),
            Some(118),
            None,
        ),
        case(
            "m09",
            page(
                10,
                &sep("None", "/DeviceGray", "1", "0"),
                &format!("0 1 0 rg {RECT} /CS0 cs 1 scn {RECT}"),
            ),
            Some([0, 255, 0]),
            Some(220),
            None,
        ),
        case("m10", m10, Some([255, 127, 127]), Some(192), None),
        case(
            "m11",
            page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}")),
            None,
            None,
            Some([255, 0, 0, 128]),
        ),
        case(
            "m12",
            m12,
            Some([245, 161, 128]),
            Some(182),
            Some([229, 40, 19, 128]),
        ),
        case(
            "m14",
            page(10, GS_HALF, &format!("1 0 0 0 k {RECT}")),
            Some([0, 158, 227]),
            None,
            None,
        ),
        case(
            "m15a",
            page(10, GS_HALF, &format!("0.07 0.93 0.51 0.33 k {RECT}")),
            Some([165, 31, 63]),
            None,
            None,
        ),
        case(
            "m15b",
            fill("0.07 0.93 0.51 0.33 k"),
            Some([165, 31, 63]),
            None,
            None,
        ),
        case(
            "m16",
            page(10, OP_ON, &op16),
            Some([230, 0, 125]),
            Some(118),
            None,
        ),
        case(
            "m17",
            page(10, "", ""),
            Some([255, 255, 255]),
            None,
            Some([255, 255, 255, 0]),
        ),
        case(
            "m19",
            in_group("/DeviceRGB", "", &format!("1 0 0 0 k {RECT}")),
            Some([0, 158, 227]),
            None,
            None,
        ),
    ];
    for (name, space, rgb) in [
        ("m20rgb", "/DeviceRGB", [165, 31, 63]),
        ("m20cmyk", "/DeviceCMYK", [165, 32, 63]),
        ("m20gray", "/DeviceGray", [88, 88, 88]),
    ] {
        cases.push(case(
            name,
            in_group(space, "", &format!("0.07 0.93 0.51 0.33 k {RECT}")),
            Some(rgb),
            None,
            None,
        ));
    }
    for (name, space, rgb) in [
        ("m21cmyk", "/DeviceCMYK", [0, 158, 227]),
        ("m21gray", "/DeviceGray", [137, 137, 137]),
    ] {
        cases.push(case(
            name,
            in_group(space, "", &format!("1 0 0 0 k {RECT}")),
            Some(rgb),
            None,
            None,
        ));
    }
    // K4: the engine draws an NChannel with `/Process` by components — the tints 1 0 equal M4.
    cases.push(case(
        "m22a",
        m22("1 0"),
        Some([0, 158, 227]),
        Some(137),
        None,
    ));
    //
    //
    //
    cases.push(case(
        "m22b",
        m22("0 1"),
        Some([230, 0, 125]),
        Some(118),
        None,
    ));
    cases.push(case(
        "m22c",
        m22("1 1"),
        Some([47, 37, 131]),
        Some(51),
        None,
    ));
    // An NChannel of spot colourants only, no `/Process`, goes by components: `Spot` at tint 1 is
    // its own `/Colorants` Separation, as `m22b` paints it (gs: the whole alternate, 255 237 0,
    // measure `s1200` `nc_spot_t`).
    cases.push(case(
        "m22s",
        m22_no_cmyk("/Spot", "", "1"),
        Some([230, 0, 125]),
        None,
        None,
    ));
    // A name Cyan…Black without `/Process` (broken input, Table 70) keeps the whole alternate, as
    // gs paints M22.
    cases.push(case(
        "m22n",
        m22_no_cmyk("/Cyan /Spot", "", "1 1"),
        Some([255, 237, 0]),
        None,
        None,
    ));
    // A `/Process` with no `/Components` (broken input, Table 71) is not an absent one: the whole
    // alternate, today's engine value.
    cases.push(case(
        "m22r",
        m22_no_cmyk("/Spot", "/Process << /ColorSpace /DeviceRGB >>", "1"),
        Some([255, 237, 0]),
        None,
        None,
    ));
    //
    //
    //
    let cmyk = format!("/G0 gs 0.07 0.93 0.51 0.33 k {RECT}");
    for (name, space, content, rgb, gray) in [
        (
            "pg_gray_rg",
            "/DeviceGray",
            format!("/G0 gs 1 0 0 rg {RECT}"),
            [192, 192, 192],
            192,
        ),
        (
            "pg_gray_k",
            "/DeviceGray",
            cmyk.clone(),
            [171, 171, 171],
            171,
        ),
        ("pg_rgb_k", "/DeviceRGB", cmyk, [210, 143, 159], 162),
    ] {
        let mut pdf = page(10, GS_HALF, &content);
        pdf.page
            .push_str(&format!(" /Group << /S /Transparency /CS {space} >>"));
        cases.push(case(name, pdf, Some(rgb), Some(gray), None));
    }
    for (name, tones) in [
        ("m23a", "1 0 0 0"),
        ("m23b", "1 0 0 1"),
        ("m23c", "0.5 0.5 0.5 0"),
    ] {
        cases.push(case(name, m23(tones), Some([0, 0, 255]), Some(70), None));
    }
    // K5: overprint in a CMYK group on `Gray` is not executed — 118, as without `/OP`.
    cases.push(case(
        "m24op",
        in_group("/DeviceCMYK", OP_ON, &op16),
        Some([230, 0, 125]),
        Some(118),
        Some([230, 0, 125, 255]),
    ));
    cases.push(case(
        "m24",
        in_group(
            "/DeviceCMYK",
            "",
            &format!("1 0 0 0 k {RECT} 0 1 0 0 k {RECT}"),
        ),
        Some([230, 0, 125]),
        Some(118),
        None,
    ));
    cases
}

/// M25 (`/DefaultRGB` and `/DefaultGray` through CIE): 146 ± 1 on all channels; without `/Default*`
/// — 127.
fn m25() -> Vec<(&'static str, Pdf, u8, u8)> {
    let rect = "0 0 72 72 re f";
    vec![
        (
            "m25rgb",
            page(
                72,
                &format!("/ColorSpace << {CAL_RGB} >>"),
                &format!("0.5 0.5 0.5 rg {rect}"),
            ),
            146,
            1,
        ),
        (
            "m25gray",
            page(
                72,
                &format!("/ColorSpace << {CAL_GRAY} >>"),
                &format!("0.5 g {rect}"),
            ),
            146,
            1,
        ),
        (
            "m25none",
            page(72, "", &format!("0.5 0.5 0.5 rg {rect}")),
            127,
            0,
        ),
    ]
}

/// K1: the synthetics — the engine values equal the expectations byte for byte on `Rgb`, `Gray`,
/// `Rgb` + `alpha`.
#[test]
fn synthetic_matches_gs() {
    let mut bad = Vec::new();
    for c in synthetic() {
        let bytes = c.pdf.bytes();
        let checks: [(Col, Option<Vec<u8>>); 3] = [
            (Col::Rgb, c.rgb.map(|v| v.to_vec())),
            (Col::Gray, c.gray.map(|v| vec![v])),
            (Col::Alpha, c.alpha.map(|v| v.to_vec())),
        ];
        for (col, want) in checks {
            let Some(want) = want else { continue };
            // Compared with gs: explicit `bpc: true`.
            let mut gs = options(col, None);
            gs.bpc = true;
            let plates = render(&bytes, &gs).unwrap_or_else(|e| panic!("{col:?}: {e}"));
            let got = center(&plates);
            if got != want {
                bad.push(format!("{} {col:?}: {got:?}, gs {want:?}", c.name));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn default_spaces_by_cie() {
    let mut bad = Vec::new();
    for (name, pdf, want, tolerance) in m25() {
        for col in [Col::Rgb, Col::Gray] {
            let got = match render(&pdf.bytes(), &options(col, None)) {
                Ok(plates) => center(&plates),
                Err(e) => {
                    bad.push(format!("{name} {col:?}: {e}"));
                    continue;
                }
            };
            if got.iter().any(|&v| v.abs_diff(want) > tolerance) {
                bad.push(format!("{name} {col:?}: {got:?}, gs {want} ± {tolerance}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A matrix RGB: the primaries and the white point of `sRGB.icc`, the curves — gamma 1.8 (a `curv`
/// with one u8Fixed8 value 461/256); the Profile ID is zeroed.
fn gamma18_rgb() -> Vec<u8> {
    let mut p = SRGB.to_vec();
    // A tag — from a 4-byte boundary (ICC.1 §7.3.1).
    p.resize(p.len().next_multiple_of(4), 0);
    let at = p.len();
    p.extend(b"curv\0\0\0\0");
    p.extend(1u32.to_be_bytes());
    p.extend(461u16.to_be_bytes());
    p.extend([0u8; 2]);
    let count = u32::from_be_bytes(p[128..132].try_into().unwrap()) as usize;
    for i in 0..count {
        let entry = 132 + 12 * i;
        if [b"rTRC", b"gTRC", b"bTRC"].contains(&&p[entry..entry + 4].try_into().unwrap()) {
            p[entry + 4..entry + 8].copy_from_slice(&(at as u32).to_be_bytes());
            p[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
        }
    }
    let size = p.len() as u32;
    p[0..4].copy_from_slice(&size.to_be_bytes());
    p[84..100].fill(0);
    p
}

/// The own test M10: a page group ICCBased RGB with gamma 1.8 — blending in the group space, then
/// the conversion 3 → 3 into sRGB: the group's (1, 0.5, 0.5) — R ≥ 254, G and B in [140, 152] (the
/// calculation ≈ 146). Without the conversion — M10 (255, 127, 127).
#[test]
fn icc_page_group_converts_three_to_three() {
    let profile = gamma18_rgb();
    let mut pdf = page(10, GS_HALF, &format!("/G0 gs 1 0 0 rg {RECT}"));
    pdf.page
        .push_str(" /Group << /S /Transparency /CS [/ICCBased 5 0 R] >>");
    pdf.objects = vec![stream("/N 3", &profile)];
    let got = pixel(&pdf.bytes(), Col::Rgb);
    assert!(
        got[0] >= 254 && (140..=152).contains(&got[1]) && (140..=152).contains(&got[2]),
        "{got:?}"
    );
}

/// The rollback 'DeviceRGB on `Rgb` goes by a link': the device profile is a matrix RGB with gamma
/// 1.8; DeviceRGB without conversion — `0.5 0.5 0.5 rg` gives 127.
#[test]
fn device_rgb_without_link() {
    let profile = gamma18_rgb();
    let pdf = fill("0.5 0.5 0.5 rg").bytes();
    let plates = render(&pdf, &options(Col::Rgb, Some(&profile))).expect("render");
    assert_eq!(center(&plates), [127, 127, 127]);
}

/// A DeviceN of only `None` draws nothing (§8.6.6.5), the alternate is not taken.
#[test]
fn devicen_of_none_paints_nothing() {
    let mut pdf = page(
        10,
        "/ColorSpace << /CS0 [/DeviceN [/None /None] /DeviceRGB 5 0 R] >>",
        &format!("0 1 0 rg {RECT} /CS0 cs 1 1 scn {RECT}"),
    );
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{pop pop 1 0 0}",
    )];
    let bytes = pdf.bytes();
    assert_eq!(pixel(&bytes, Col::Rgb), [0, 255, 0]);
    assert_eq!(pixel(&bytes, Col::Gray), [220]);
}

/// The painted set: pixels where at least one plane is not white (`Rgb`, `Gray`) or not empty
/// (`Cmyk`).
fn painted(plates: &Plates, additive: bool) -> Vec<bool> {
    let n = (plates.width * plates.height) as usize;
    let blank = if additive { 255 } else { 0 };
    (0..n)
        .map(|i| {
            plates.planes.iter().any(|plane| match &plane.samples {
                Samples::U8(v) => v[i] != blank,
                Samples::U16(v) => (v[i] >> 8) as u8 != blank,
            })
        })
        .collect()
}

/// Six lines of TrueType text (`pdfetest-sans.ttf`) 5.5…13.7 pt with fractional starts on a 240 ×
/// 112 pt page; `pre` — the content before the text, `resources` — the resources beyond the font.
/// At the bottom right (x 120…240, y 0…20) there is no text.
fn text_page(pre: &str, resources: &str) -> Vec<u8> {
    text_pdf(pre, resources).bytes()
}

/// [`text_page`] before the serialization, for a page dictionary of its own.
fn text_pdf(pre: &str, resources: &str) -> Pdf {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");
    let font = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut text = String::new();
    for (k, size) in [5.5, 7.0, 8.3, 9.5, 11.0, 13.7].iter().enumerate() {
        text.push_str(&format!(
            "BT /F1 {size} Tf {} {} Td (Hamburgefonstiv QqWw 0123456789) Tj ET ",
            3.0 + 0.37 * k as f64,
            8.0 + 17.0 * k as f64
        ));
    }
    let mut pdf = Pdf::new("0 0 240 112", &format!("{pre}0 g {text}"));
    let widths = vec!["600"; 95].join(" ");
    pdf.resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans \
         /FirstChar 32 /LastChar 126 /Widths [{widths}] /FontDescriptor 6 0 R >> >> {resources}"
    );
    pdf.objects = vec![
        stream(&format!("/Length1 {}", font.len()), &font),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
           /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
    ];
    pdf
}

/// N1 of step 4: on a page without transparency gs does not turn the compositor on, and a TrueType
/// glyph is placed as a bitmap, as on CMYK; the T1 rule (an outline with the 'centre' fill) — only
/// where gs would turn the compositor on. The relation: the text coverage on `Rgb` and `Gray`
/// equals the coverage on `Cmyk`.
#[test]
fn text_without_transparency_as_on_cmyk() {
    let bytes = text_page("", "");
    let cmyk = render(&bytes, &Options::new(72)).expect("Cmyk render");
    let want = painted(&cmyk, false);
    assert!(
        want.iter().filter(|&&p| p).count() > 1000,
        "the text is drawn"
    );
    for col in [Col::Rgb, Col::Gray] {
        let plates = render(&bytes, &options(col, None)).expect("render");
        let got = painted(&plates, true);
        let differ = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{col:?}: the text coverage is not as on Cmyk");
    }
}

/// On `Rgb` and `Gray` the glyph is always a bitmap, as without the compositor — like gs on
/// `png16m` and `pnggray`; on `Cmyk` under the compositor — the T1 rule (an outline with the
/// 'centre' fill), like `tiffsep`. The relation: a page with a `/ca 0.5` square outside the text
/// against the same page with an opaque square — the coverage on `Rgb` and `Gray` is equal, on
/// `Cmyk` it is not (the page turns the compositor on). On `Cmyk` with `glyph_bitmap_in_compositor`
/// (the gs CMYK composite class, `tiff32nc`) the coverage is equal too, as on `Rgb` and `Gray`.
///
///
#[test]
fn text_with_transparency_as_without_on_device() {
    let square = "1 0 0 0 k 150 1 80 18 re f Q ";
    let opaque = text_page(&format!("q {square}"), "");
    let transparent = text_page(
        &format!("q /T gs {square}"),
        "/ExtGState << /T << /ca 0.5 >> >>",
    );
    let cmyk_differ = |options: &Options| {
        let cmyk = |bytes: &[u8]| painted(&render(bytes, options).expect("Cmyk render"), false);
        cmyk(&opaque)
            .iter()
            .zip(&cmyk(&transparent))
            .filter(|(a, b)| a != b)
            .count()
    };
    assert!(
        cmyk_differ(&Options::new(72)) > 0,
        "Cmyk: the T1 rule under the compositor did not fire"
    );
    let mut composite = Options::new(72);
    composite.glyph_bitmap_in_compositor = true;
    assert_eq!(
        cmyk_differ(&composite),
        0,
        "Cmyk with glyph_bitmap_in_compositor: the text coverage depends on the transparency on \
         the page"
    );
    for col in [Col::Rgb, Col::Gray] {
        let got =
            |bytes: &[u8]| painted(&render(bytes, &options(col, None)).expect("render"), true);
        let want = got(&opaque);
        assert!(
            want.iter().filter(|&&p| p).count() > 1000,
            "the text is drawn"
        );
        let differ = got(&transparent)
            .iter()
            .zip(&want)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            differ, 0,
            "{col:?}: the text coverage depends on the transparency on the page"
        );
    }
}

/// gs has two rasters that act only while its compositor runs, the glyph filled as an outline and
/// the 'transparent painting' of a path; on a page that only the engine composes gs takes neither.
/// The relation: the painted pixels of such a page are those of the page without the sign. Each
/// case is a code path of its own: the reason to compose (a page group space, a chain of three
/// references, `/BM` as an array) and the raster it reaches. The last assertion: the page still
/// counts as composed for a 1-bit device (`Options::screen`), and its samples come back at 8 bits.
///
#[test]
fn page_composed_by_engine_alone_keeps_the_raster() {
    const GROUP: &str = " /Group << /S /Transparency /CS /DeviceRGB >>";
    let text = |pre: &str, state: &str, group: &str| {
        let mut pdf = text_pdf(pre, &format!("/ExtGState << /N << /SA true {state} >> >>"));
        pdf.page.push_str(group);
        pdf.bytes()
    };
    let lines = |state: &str, group: &str| {
        let mut content = String::from("0.2 w /N gs 0 0 0 1 K ");
        for k in 0..12 {
            let (x, y) = (2.0 + 0.94 + 0.07 * k as f64, 3.5 + 5.0 * k as f64);
            content.push_str(&format!("{x} {y} m {} {y} l S ", x + 37.3));
        }
        let mut pdf = Pdf::new("0 0 48 64", &content);
        pdf.resources = format!("/ExtGState << /N << /SA true {state} >> >>");
        pdf.page.push_str(group);
        pdf.objects = vec![b"6 0 R".to_vec(), b"7 0 R".to_vec(), b"0.99".to_vec()];
        pdf.bytes()
    };
    let cmyk = || Options::new(72);
    let grouped = text("", "", GROUP);
    let stroked = "/N gs 1 Tr 0.3 w ";
    let mut changed = Vec::new();
    for (case, options, additive, with, without, floor) in [
        (
            "text, a page group space, Cmyk",
            cmyk(),
            false,
            grouped.clone(),
            text("", "", ""),
            1000,
        ),
        (
            "lines under /OP, a page group space, Cmyk",
            cmyk(),
            false,
            lines("/OP true", GROUP),
            lines("/OP true", ""),
            400,
        ),
        (
            "lines with /CA behind three references, Rgb",
            options(Col::Rgb, None),
            true,
            lines("/CA 5 0 R", ""),
            lines("", ""),
            400,
        ),
        (
            "text in Tr 1 with /BM as an array, Cmyk",
            cmyk(),
            false,
            text(stroked, "/BM [/Multiply]", ""),
            text(stroked, "", ""),
            1000,
        ),
    ] {
        let got = |bytes: &[u8]| painted(&render(bytes, &options).expect(case), additive);
        let (with, without) = (got(&with), got(&without));
        assert!(
            without.iter().filter(|&&p| p).count() > floor,
            "{case}: the page is drawn"
        );
        let differ = with.iter().zip(&without).filter(|(a, b)| a != b).count();
        if differ != 0 {
            changed.push((case, differ));
        }
    }
    assert!(
        changed.is_empty(),
        "the sign changes the raster: {changed:?}"
    );
    let mut screen = cmyk();
    (screen.screen, screen.bits) = (true, Bits::Sixteen);
    let plates = render(&grouped, &screen).expect("the screen input");
    assert!(
        (plates.planes.iter()).all(|plane| matches!(plane.samples, Samples::U8(_))),
        "a page the engine composes is an 8-bit composite for a 1-bit device"
    );
}

/// N1-remainder of step 4: on a page without transparency a stroke with `/OP true` in DeviceCMYK
/// has no 'transparent painting' sign for the gs compositor: gs does not turn the compositor on,
/// and a thin line is rasterized as on CMYK. The relation: the coverage of thin lines starting
/// inside a pixel on `Rgb` and `Gray` equals the coverage on `Cmyk`.
#[test]
fn overprint_stroke_without_transparency_as_on_cmyk() {
    let mut lines = String::new();
    for k in 0..12 {
        let (x, y) = (2.0 + 0.94 + 0.07 * k as f64, 3.5 + 5.0 * k as f64);
        lines.push_str(&format!("{x} {y} m {} {y} l S ", x + 37.3));
    }
    let mut pdf = Pdf::new("0 0 48 64", &format!("0.2 w /G gs 0 0 0 1 K {lines}"));
    pdf.resources = "/ExtGState << /G << /Type /ExtGState /OP true /SA true >> >>".into();
    let bytes = pdf.bytes();
    let cmyk = render(&bytes, &Options::new(72)).expect("Cmyk render");
    let want = painted(&cmyk, false);
    assert!(
        want.iter().filter(|&&p| p).count() > 400,
        "the lines are drawn"
    );
    for col in [Col::Rgb, Col::Gray] {
        let plates = render(&bytes, &options(col, None)).expect("render");
        let got = painted(&plates, true);
        let differ = got.iter().zip(&want).filter(|(a, b)| a != b).count();
        assert_eq!(
            differ, 0,
            "{col:?}: the line coverage with OP is not as on Cmyk"
        );
    }
}

/// On a page where gs turns the compositor on (a `/ca 0.5` square outside the lines), `png16m` and
/// `pnggray` rasterize a stroke with `/OP true` as without it, and with `/CA 0.5` — with the
/// 'transparent painting' sign, like `tiffsep`. The relations: the thin line coverage on `Rgb` and
/// `Gray` with `/OP` equals the coverage without it, with `/CA` — the coverage on `Cmyk`; on
/// `Cmyk` `/OP` changes the coverage.
///
#[test]
fn overprint_stroke_with_transparency_on_device() {
    let lines_page = |gs: &str| {
        let mut lines = String::new();
        for k in 0..12 {
            let (x, y) = (2.0 + 0.94 + 0.07 * k as f64, 3.5 + 5.0 * k as f64);
            lines.push_str(&format!("{x} {y} m {} {y} l S ", x + 37.3));
        }
        let mut pdf = Pdf::new(
            "0 0 48 64",
            &format!("q /T gs 1 0 0 0 k 43 0 4 64 re f Q 0.2 w /{gs} gs 0 0 0 1 K {lines}"),
        );
        pdf.resources = "/ExtGState << /T << /ca 0.5 >> /N << /SA true >> \
             /O << /OP true /SA true >> /C << /CA 0.5 /SA true >> >>"
            .into();
        pdf.bytes()
    };
    let (plain, op, ca) = (lines_page("N"), lines_page("O"), lines_page("C"));
    let differ = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    let cmyk = |bytes: &[u8]| {
        painted(
            &render(bytes, &Options::new(72)).expect("Cmyk render"),
            false,
        )
    };
    assert!(
        differ(&cmyk(&op), &cmyk(&plain)) > 0,
        "Cmyk: /OP gave no flag"
    );
    for col in [Col::Rgb, Col::Gray] {
        let device =
            |bytes: &[u8]| painted(&render(bytes, &options(col, None)).expect("render"), true);
        let want = device(&plain);
        assert!(
            want.iter().filter(|&&p| p).count() > 400,
            "the lines are drawn"
        );
        assert_eq!(
            differ(&device(&op), &want),
            0,
            "{col:?}: /OP changes the line coverage"
        );
        assert_eq!(
            differ(&device(&ca), &cmyk(&ca)),
            0,
            "{col:?}: the line coverage with /CA is not as on Cmyk"
        );
    }
}

/// A fill with `/op true /OP true /OPM 1` is rasterized by gs `png16m` and `pnggray` as without
/// overprint — on a page with transparency (a `/ca 0.5` square outside the triangles) and without
/// it; `tiffsep` — differently. The relations: the coverage of triangles with fractional vertices
/// on `Rgb` and `Gray` with `/op` equals the coverage without it on both pages; on `Cmyk` with the
/// page with transparency `/op` changes the coverage.
///
#[test]
fn overprint_fill_on_device() {
    let triangles_page = |transparent: bool, gs: &str| {
        let mut triangles = String::new();
        for k in 0..60 {
            let (x, y) = (
                1.3 + 7.1 * (k % 6) as f64 + 0.03 * k as f64,
                1.7 + 6.2 * (k / 6) as f64,
            );
            triangles.push_str(&format!(
                "{x} {y} m {} {} l {} {} l h f ",
                x + 5.37,
                y + 0.41,
                x + 1.93,
                y + 4.66
            ));
        }
        let square = if transparent {
            "q /T gs 1 0 0 0 k 50 0 4 70 re f Q "
        } else {
            ""
        };
        let mut pdf = Pdf::new(
            "0 0 56 70",
            &format!("{square}/{gs} gs 0 0 0 0.5 k {triangles}"),
        );
        pdf.resources = "/ExtGState << /T << /ca 0.5 >> /N << /SA true >> \
             /O << /op true /OP true /OPM 1 >> >>"
            .into();
        pdf.bytes()
    };
    let differ = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    let cmyk = |bytes: &[u8]| {
        painted(
            &render(bytes, &Options::new(72)).expect("Cmyk render"),
            false,
        )
    };
    assert!(
        differ(
            &cmyk(&triangles_page(true, "O")),
            &cmyk(&triangles_page(true, "N"))
        ) > 0,
        "Cmyk: /op gave no flag"
    );
    for transparent in [true, false] {
        let (plain, op) = (
            triangles_page(transparent, "N"),
            triangles_page(transparent, "O"),
        );
        for col in [Col::Rgb, Col::Gray] {
            let device =
                |bytes: &[u8]| painted(&render(bytes, &options(col, None)).expect("render"), true);
            let want = device(&plain);
            assert!(
                want.iter().filter(|&&p| p).count() > 400,
                "the triangles are drawn"
            );
            assert_eq!(
                differ(&device(&op), &want),
                0,
                "{col:?}, transparency {transparent}: /op changes the fill coverage"
            );
        }
    }
}

/// A glyph with `/BM /Darken` and `/OP true /op true /OPM 1` over a spot colourant is rasterized by
/// gs `png16m` and `pnggray` the same as without overprint flags (`Tr` 0, 2, 6), `tiffsep` —
/// differently. The relation: on `Rgb` and `Gray` a `Tr` 2 text page with the flags is
/// byte-for-byte equal to the page without them.
///
#[test]
fn overprint_glyph_with_blend_on_device() {
    // Lines of 5…12.5 pt with fractional starts over the `text_page` lines: more glyph edges.
    let mut rows = String::new();
    for k in 0..16 {
        let size = 5.0 + 0.5 * f64::from(k);
        rows.push_str(&format!(
            "BT /F1 {size} Tf {} {} Td (aeocsgmnuv aeocsgmnuv aeocsg) Tj ET ",
            1.0 + 0.13 * f64::from(k),
            2.37 + 6.9 * f64::from(k)
        ));
    }
    let text = |g: &str| {
        text_page(
            &format!("/CS0 cs 0.7 scn 0 0 240 112 re f /G gs 0.6 0.5 0.4 0.8 K 0.3 w 2 Tr {rows}"),
            &format!(
                "{} /ExtGState << /G << {g} >> >>",
                sep("Spot1", "/DeviceCMYK", "0 0 0 0", "0 1 0 0")
            ),
        )
    };
    let plain = text("/BM /Darken");
    let op = text("/BM /Darken /OP true /op true /OPM 1");
    // Guard: on `Cmyk` the flags change the page, so the page still goes through the
    // flagged paint path the device check below relies on.
    let planes = |bytes: &[u8], o: &Options| {
        render(bytes, o)
            .expect("render")
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                Samples::U8(v) => v.clone(),
                Samples::U16(v) => v.iter().map(|&s| (s >> 8) as u8).collect(),
            })
            .collect::<Vec<_>>()
    };
    let cmyk = Options::new(72);
    assert_ne!(
        planes(&plain, &cmyk),
        planes(&op, &cmyk),
        "Cmyk: /op, /OP change the page"
    );
    for col in [Col::Rgb, Col::Gray] {
        let samples = |bytes: &[u8]| planes(bytes, &options(col, None));
        let want = samples(&plain);
        let painted = want[0].iter().filter(|&&s| s < 100).count();
        assert!(painted > 1000, "{col:?}: the text is drawn ({painted})");
        let got = samples(&op);
        let differ = (0..want[0].len())
            .filter(|&i| want.iter().zip(&got).any(|(a, b)| a[i] != b[i]))
            .count();
        assert_eq!(differ, 0, "{col:?}: /op, /OP change the glyph with Darken");
    }
}

/// On `Rgb` and `Gray` the compositor is on for every page, and a stroke by a shading pattern is
/// drawn there as an object, like a solid colour (until P2 it was refused before the pass).
/// Relation (T1, a pattern covers what a solid colour would): on each device the painted set of
/// the shaded stroke equals the painted set of its solid twin, and both equal the set on `Cmyk`,
/// which draws the stroke without the compositor.
#[test]
fn stroke_shading_pattern_draws_on_device() {
    let pattern = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
                   /ColorSpace /DeviceRGB /Coords [0 0 10 0] /Function << /FunctionType 2 \
                   /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>";
    let line = "2 w 1 5 m 9 5 l S";
    let shaded = page(10, pattern, &format!("/Pattern CS /P0 SCN {line}")).bytes();
    let solid = page(10, "", &format!("1 0 0 RG {line}")).bytes();
    let cmyk = render(&shaded, &Options::new(72)).unwrap_or_else(|e| panic!("Cmyk: {e}"));
    let want = painted(&cmyk, false);
    assert!(want.iter().any(|&p| p), "the stroke is drawn on Cmyk");
    for col in [Col::Rgb, Col::Gray] {
        let o = options(col, None);
        let got = render(&shaded, &o).unwrap_or_else(|e| panic!("{col:?}, shading: {e}"));
        let twin = render(&solid, &o).unwrap_or_else(|e| panic!("{col:?}, solid: {e}"));
        let got = painted(&got, true);
        assert_eq!(
            got,
            painted(&twin, true),
            "{col:?}: not the solid twin's set"
        );
        assert_eq!(got, want, "{col:?}: not the set on Cmyk");
    }
}

/// N2 of step 4: the buffer of the page group `/CS /DeviceRGB` on `Gray` is three channels, a
/// shading and an image write all of them (gs `pnggray`: 209 with the group and without it). The
/// relation: with the group — as without it.
#[test]
fn page_group_wider_than_device() {
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 0] \
                   /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
                   /C0 [0.968627 0.756863 0.909804] /C1 [0.968627 0.756863 0.909804] /N 1 >> >>";
    let image = "q 10 0 0 10 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID f7c1e8> EI Q";
    for (name, resources, content) in [
        (
            "шейдинг",
            format!("/Shading << /Sh0 {shading} >>"),
            "/Sh0 sh",
        ),
        ("изображение", String::new(), image),
    ] {
        let plain = page(10, &resources, content);
        let mut grouped = page(10, &resources, content);
        grouped
            .page
            .push_str(" /Group << /S /Transparency /CS /DeviceRGB >>");
        let a = pixel(&plain.bytes(), Col::Gray);
        let b = pixel(&grouped.bytes(), Col::Gray);
        assert!(a[0] < 250, "{name}: drawn ({a:?})");
        assert!(
            a[0].abs_diff(b[0]) <= 1,
            "{name}: with the group {b:?}, without it {a:?}"
        );
    }
}

/// The output planes: `Red`, `Green`, `Blue` (+ `Alpha`) or `Gray`; without equivalents, capacity
/// and free slots.
#[test]
fn device_planes() {
    let bytes = fill("0 1 0 rg").bytes();
    for (col, names) in [
        (Col::Rgb, &["Red", "Green", "Blue"][..]),
        (Col::Alpha, &["Red", "Green", "Blue", "Alpha"][..]),
        (Col::Gray, &["Gray"][..]),
    ] {
        let plates = render(&bytes, &options(col, None)).expect("render");
        let got: Vec<&[u8]> = plates.planes.iter().map(|p| p.name.as_bytes()).collect();
        let want: Vec<&[u8]> = names.iter().map(|n| n.as_bytes()).collect();
        assert_eq!(got, want, "{col:?}");
        assert!(plates.planes.iter().all(|p| p.equivalent.is_none()));
        assert_eq!((plates.capacity, plates.free), (0, 0));
        assert!(plates.shared.is_none());
    }
}

/// K4: incompatible options — `Err` with the code `render.options`, not a panic.
#[test]
fn options_errors() {
    let bytes = fill("0 1 0 rg").bytes();
    let mut cases = Vec::new();
    let mut o = options(Col::Gray, None);
    o.alpha = true;
    cases.push(("alpha with Gray", o));
    let mut o = Options::new(72);
    o.alpha = true;
    cases.push(("alpha with Cmyk", o));
    let mut o = options(Col::Rgb, None);
    o.bits = Bits::Sixteen;
    cases.push(("16 bits with Rgb", o));
    // 16 bits with Gray only under `screen`; `screen` only with 16 bits, not Rgb.
    let mut o = options(Col::Gray, None);
    o.bits = Bits::Sixteen;
    cases.push(("16 bits with Gray", o));
    let mut o = options(Col::Gray, None);
    o.screen = true;
    cases.push(("screen with 8 bits", o));
    let mut o = options(Col::Rgb, None);
    o.bits = Bits::Sixteen;
    o.screen = true;
    cases.push(("screen with Rgb", o));
    // The composite contone samples only with 8 bits.
    let mut o = Options::new(72);
    o.bits = Bits::Sixteen;
    o.contone_samples = true;
    cases.push(("contone_samples with 16 bits", o));
    let mut o = Options::new(72);
    o.process = Process::Rgb;
    cases.push(("Rgb with CMYK output", o));
    cases.push(("Gray with sRGB output", options(Col::Gray, Some(SRGB))));
    cases.push(("Rgb with sGrey output", options(Col::Rgb, Some(GREY))));
    for (what, o) in cases {
        match render(&bytes, &o) {
            Err(e) => assert_eq!(e.code(), "render.options", "{what}: {e}"),
            Ok(_) => panic!("{what}: render without an error"),
        }
    }
    // `Cmyk` with a non-CMYK output — the old refusal.
    let mut o = options(Col::Rgb, None);
    o.process = Process::Cmyk;
    let code = render(&bytes, &o).err().map(|e| e.code());
    assert_eq!(code, Some("pdf.unsupported"));
}

/// The sample at (1, 1) of the plane `name` (8-bit samples as they are).
fn sample11(plates: &Plates, name: &[u8]) -> u16 {
    let at = plates.width as usize + 1;
    let plane = plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("no plane {}", String::from_utf8_lossy(name)));
    match &plane.samples {
        Samples::U8(v) => u16::from(v[at]),
        Samples::U16(v) => v[at],
    }
}

/// An inline image over a `w` × `h` pt page at 72 ppi, one sample per pixel: `head` the image
/// keys, `data` the samples in hex.
fn inline_image(w: u32, h: u32, head: &str, data: &str) -> Pdf {
    let mut pdf = Pdf::new(
        &format!("0 0 {w} {h}"),
        &format!("q {w} 0 0 {h} 0 0 cm BI /W {w} /H {h} {head} /F /AHx ID {data}> EI Q"),
    );
    pdf.resources = String::new();
    pdf
}

/// The planes of a render, each as 8-bit samples.
fn planes8(pdf: &Pdf, o: &Options) -> Vec<Vec<u8>> {
    let plates = render(&pdf.bytes(), o).unwrap_or_else(|e| panic!("render: {e}"));
    plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.clone(),
            Samples::U16(v) => v.iter().map(|x| (x >> 8) as u8).collect(),
        })
        .collect()
}

/// The image samples of a composite contone device, render API at 72 ppi, one sample per pixel.
/// (a) Rule A: under `contone_samples` a DeviceGray 16-bit image of every value equals the 8-bit
/// image of round(v/257) (`s1166_w16`); without it the plates keep `frac`: a DeviceCMYK 16-bit K
/// 0x8000 gives K 127, where round(v/257) is 128. (b) Rule B: under `contone_samples` a
/// DeviceRGB 8-bit image, samples 128, `/Decode [0.1 0.9 …]` equals the plain image of ⌊f·255⌋ =
/// 127, while the DeviceGray image with the same sample and `/Decode` equals the fill of f.
/// Catches `frac` kept under `contone_samples` (263 values), rule A leaking to the plates, the
/// floor missing on RGB and the floor applied to Gray on the contone devices. A 16-bit image
/// through an ICC transform enters it with its 16-bit sample and the device byte is
/// round(u′/257) of the output. (c) `Rgb`: a 2 × 1 DeviceGray image of 1664 and 1665 (one
/// `frac`, 832; `s1166_w16` `w_g16`) gives 6 and 7 on each plane; (d) `Gray`: a 2 × 1 DeviceCMYK
/// image of a `w_c16` sample and the sample of the same `frac` per component gives 40 and 39,
/// with black point compensation as the CLI renders `pnggray`. The bytes are gs's. Catches the
/// `frac` input kept (one byte for both).
///
///
///
#[test]
fn composite_samples() {
    let contone = |mut o: Options| {
        o.contone_samples = true;
        o
    };
    // (a) Every 16-bit value once, and its twin of round(v/257) computed as ⌊v/257 + ½⌋.
    let hex16: String = (0..=u16::MAX).map(|v| format!("{v:04x}")).collect();
    let hex8: String = (0..=u16::MAX)
        .map(|v| format!("{:02x}", (f64::from(v) / 257.0 + 0.5).floor() as u8))
        .collect();
    let gray = contone(options(Col::Gray, None));
    let wide = planes8(&inline_image(256, 256, "/CS /G /BPC 16", &hex16), &gray);
    let twin = planes8(&inline_image(256, 256, "/CS /G /BPC 8", &hex8), &gray);
    let differ = wide[0].iter().zip(&twin[0]).filter(|(a, b)| a != b).count();
    assert_eq!(
        differ, 0,
        "(a) Gray: pixels off the 8-bit image of round(v/257)"
    );
    let k = planes8(
        &inline_image(1, 1, "/CS /CMYK /BPC 16", "0000000000008000"),
        &Options::new(72),
    );
    assert_eq!(k[3], [127], "(a) Cmyk plates: frac of K 0x8000");
    // (b) RGB with `/Decode`: the plain image of ⌊f·255⌋; Gray with it: the fill of f.
    let f = 0.501_568_6_f32;
    let rgb = contone(options(Col::Rgb, None));
    let decoded = inline_image(
        1,
        1,
        "/CS /RGB /BPC 8 /D [0.1 0.9 0.1 0.9 0.1 0.9]",
        "808080",
    );
    let plain = inline_image(1, 1, "/CS /RGB /BPC 8", "7f7f7f");
    assert_eq!(planes8(&decoded, &rgb), planes8(&plain, &rgb), "(b) Rgb");
    let decoded = inline_image(1, 1, "/CS /G /BPC 8 /D [0.1 0.9]", "80");
    let fill = page(1, "", &format!("{f:.9} g 0 0 1 1 re f"));
    assert_eq!(planes8(&decoded, &gray), planes8(&fill, &gray), "(b) Gray");
    // (c), (d): two 16-bit samples of one `frac`, two device bytes.
    let hex = |samples: &[u16]| {
        samples
            .iter()
            .map(|v| format!("{v:04x}"))
            .collect::<String>()
    };
    let pair = inline_image(2, 1, "/CS /G /BPC 16", &hex(&[1664, 1665]));
    assert_eq!(planes8(&pair, &rgb), vec![vec![6, 7]; 3], "(c) Rgb");
    let pair = inline_image(
        2,
        1,
        "/CS /CMYK /BPC 16",
        &hex(&[17460, 61285, 39101, 48075, 17461, 61284, 39102, 48076]),
    );
    // The CLI's black point compensation on `pnggray`, with which `s1166_p2u` measured the
    // bytes (without it the engine draws 52 for both).
    let mut bpc = gray.clone();
    bpc.bpc = true;
    assert_eq!(planes8(&pair, &bpc), [[40, 39]], "(d) Gray");
}

/// The value each paint gives the screen input on `Gray` and on the `Cmyk` plates (the Black
/// plate), 4 × 4 pt at 72 ppi, the sample at (1, 1). The level of a fill at frac 16382 is the frac
/// itself (n = ⌊w/2⌋ − ⌊w/8192⌋), which the raw cv misses there; on the plates the screen sample is
/// `quant::screen_w` of the plate cv of the render without `screen`. An 8-bit image keeps its 8-bit
/// sample; a constant shading, a 4-bit image, a coloured tiling cell and a stencil mask of the same
/// value take the fill's level; a 16-bit image the level of its own cv. Catches `ScreenValue::Solid
/// => cv` (the `k6` hole), a direct-plate writer that stores the cv unmapped or `257·e(cv)`, an
/// 8-bit image taken as a solid paint and a solid image taken from its 8-bit reduction.
///
#[test]
fn screen_input_values() {
    let n = |w: u16| w / 2 - w / 8192;
    let w0 = (0..=u16::MAX).find(|&w| n(w) == 16382).expect("w0");
    let c = (f64::from(w0) + 0.5) / 65535.0;
    let screen = |mut o: Options| {
        o.bits = Bits::Sixteen;
        o.screen = true;
        o
    };
    let sample = |pdf: &Pdf, o: &Options, name: &[u8]| {
        let plates = render(&pdf.bytes(), o).unwrap_or_else(|e| panic!("render: {e}"));
        sample11(&plates, name)
    };
    let cmyk16 = {
        let mut o = Options::new(72);
        o.bits = Bits::Sixteen;
        o
    };
    let cmyk = screen(Options::new(72));
    // (a) A fill at frac 16382.
    let gray = sample(
        &page(4, "", &format!("{c:.9} g 0 0 4 4 re f")),
        &screen(options(Col::Gray, None)),
        b"Gray",
    );
    assert_eq!(n(gray), 16382, "(a) Gray: {gray}");
    let fill = page(4, "", &format!("0 0 0 {c:.9} k 0 0 4 4 re f"));
    let s = sample(&fill, &cmyk, b"Black");
    let p = sample(&fill, &cmyk16, b"Black");
    assert_eq!(n(s), 16382, "(a) Cmyk: {s}");
    assert_eq!(s, ifpdf_color::quant::screen_w(p), "(a) Cmyk: plate {p}");
    // (b) An 8-bit DeviceGray image keeps its 8-bit sample; with `/Decode` that of the plain
    // image of ⌊f·255⌋ = 127. On the plates of a page without spot plates it is on gs's 8-bit
    // screen path: the code of its byte.
    //
    let image8 = page(
        4,
        "",
        "q 4 0 0 4 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 /D [0 0.5] /F /AHx ID ff> EI Q",
    );
    let plain8 = page(
        4,
        "",
        "q 4 0 0 4 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7f> EI Q",
    );
    let s8 = sample(&plain8, &Options::new(72), b"Black");
    let code = ifpdf_plates::Screen::byte_code(u8::try_from(s8).expect("8-bit sample"));
    assert_eq!(sample(&image8, &cmyk, b"Black"), code, "(b)");
    // (c), (e), (f), (g): the paints of the fill's value take its level.
    let shading = page(
        4,
        &format!(
            "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 4 0] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 {c:.9}] /C1 [0 0 0 {c:.9}] \
             /N 1 >> /Extend [true true] >> >>"
        ),
        "/Sh0 sh",
    );
    let image4 = page(
        4,
        "",
        &format!(
            "q 4 0 0 4 0 0 cm BI /W 1 /H 1 /CS /CMYK /BPC 4 /D [0 1 0 1 0 1 {c:.9} 1] \
             /F /AHx ID 0000> EI Q"
        ),
    );
    let mut tiling = page(
        4,
        "/Pattern << /P0 5 0 R >>",
        "/Pattern cs /P0 scn 0 0 4 4 re f",
    );
    tiling.objects = vec![stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 \
         /YStep 4 /Resources << >>",
        format!("0 0 0 {c:.9} k 0 0 4 4 re f").as_bytes(),
    )];
    // (g) A stencil mask in the fill colour.
    let stencil = page(
        4,
        "",
        &format!("0 0 0 {c:.9} k q 4 0 0 4 0 0 cm BI /W 1 /H 1 /IM true /F /AHx ID 00> EI Q"),
    );
    for (what, pdf) in [
        ("(c)", &shading),
        ("(e)", &image4),
        ("(f)", &tiling),
        ("(g)", &stencil),
    ] {
        assert_eq!(sample(pdf, &cmyk, b"Black"), s, "{what}");
    }
    // (d) A 16-bit DeviceCMYK image: the level of its own plate cv.
    let image16 = page(
        4,
        "",
        &format!(
            "q 4 0 0 4 0 0 cm BI /W 1 /H 1 /CS /CMYK /BPC 16 /F /AHx ID 000000000000{w0:04x}> \
             EI Q"
        ),
    );
    let p16 = sample(&image16, &cmyk16, b"Black");
    assert_eq!(
        sample(&image16, &cmyk, b"Black"),
        ifpdf_color::quant::screen_w(p16),
        "(d): plate {p16}"
    );
}

/// K5: 70 Separations on `Rgb` — no `spots` refusal; the colour goes through the alternates (each
/// colourant has its own alternate DeviceRGB, the last one covers the page).
#[test]
fn many_separations_go_by_alternates() {
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 0..70 {
        spaces.push_str(&format!(
            "/S{i} [/Separation /Ink{i} /DeviceRGB << /FunctionType 2 /Domain [0 1] \
             /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] "
        ));
        content.push_str(&format!("/S{i} cs 1 scn {RECT} "));
    }
    let pdf = page(10, &format!("/ColorSpace << {spaces} >>"), &content).bytes();
    for col in [Col::Rgb, Col::Gray] {
        let plates = render(&pdf, &options(col, None)).unwrap_or_else(|e| panic!("{col:?}: {e}"));
        let want: &[u8] = if col == Col::Rgb { &[0, 0, 255] } else { &[70] };
        assert_eq!(center(&plates), want, "{col:?}");
    }
}

/// Plane samples as one line: the `render_rows` passes — in a row.
fn joined(parts: &[Plates]) -> Vec<Vec<u8>> {
    let n = parts.first().map_or(0, |p| p.planes.len());
    (0..n)
        .map(|i| {
            parts
                .iter()
                .flat_map(|p| match &p.planes[i].samples {
                    Samples::U8(v) => v.clone(),
                    Samples::U16(v) => v.iter().map(|&x| (x >> 8) as u8).collect(),
                })
                .collect()
        })
        .collect()
}

/// K6: the `robust.rs` inputs (`tests/common/robust.rs`, the same seeds, the start of their
/// sequences) on `Rgb` and `Gray` — `Ok` or `Err`, not a panic. The `transparency_bombs.rs` inputs
/// — there too at `PDFE_BOMBS_DEVICES=1` (release, `--ignored`).
///
/// Count: the seeds are fixed, so every run feeds the same inputs and a repeat after the first
/// green run catches nothing new; a debug run takes the first 100 of each of the 3 sequences (per
/// byte file for the second), a release run all 1 000. The share of `Ok` renders asserted stays
/// the one of the full run: more than 1 in 7.
#[test]
fn robust_inputs_on_device() {
    use common::robust::*;
    fn exercise(bytes: &[u8], options: &Options, ok: &mut usize) {
        let Ok(doc) = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes.to_vec()),
            &ifpdf_model::Limits::default(),
        ) else {
            return;
        };
        let Some(Ok(page)) = doc.page(1) else {
            return;
        };
        match ifpdf_render::render(&doc, &page, options) {
            Ok(_) => *ok += 1,
            Err(e) => assert_ne!(e.code(), "render.options", "{e}"),
        }
    }
    let count = if cfg!(debug_assertions) { 100 } else { 1_000 };
    let total = count * (2 + BYTE_FILES.len());
    for process in [Process::Rgb, Process::Gray] {
        let mut ok = 0;
        let mut rng = common::Lcg(0x5114_a6a6);
        for k in 0..count {
            let mut content = String::new();
            for _ in 0..10 {
                content.push_str("q ");
                content.push_str(&random_path(&mut rng));
                content.push_str("Q ");
            }
            let mut base = common::gs_options(if k % 2 == 0 { 72 } else { 150 });
            base.draft = k % 4 == 3;
            let bytes = Pdf::new("0 0 20 20", &content).bytes();
            exercise(&bytes, &common::robust::on_device(&base, process), &mut ok);
        }
        let mut rng = common::Lcg(0x5114_b17e);
        let options = on_device(&common::gs_options(72), process);
        for content in BYTE_FILES {
            let mut pdf = Pdf::new("0 0 100 100", content);
            pdf.resources = BYTE_RESOURCES.into();
            for _ in 0..count {
                let mut mutated = pdf.clone();
                let at = rng.below(mutated.content.len() as u64) as usize;
                mutated.content[at] = REPLACEMENTS[rng.below(6) as usize];
                exercise(&mutated.bytes(), &options, &mut ok);
            }
        }
        let mut rng = common::Lcg(0x5115_a6c5);
        for k in 0..count {
            let mut objects = Vec::new();
            let mut spaces = String::new();
            let mut content = String::new();
            for i in 0..4 {
                let (space, n) = random_space(&mut rng, &mut objects, 0);
                spaces.push_str(&format!("/X{i} {space} "));
                let count = if rng.below(6) == 0 {
                    rng.below(10) as usize
                } else {
                    n
                };
                let tones: Vec<String> = (0..count).map(|_| tone_of(&mut rng)).collect();
                if rng.below(4) == 0 {
                    content.push_str("/OP gs ");
                }
                if rng.below(6) == 0 {
                    content.push_str(["/Perceptual ri ", "/Saturation ri "][rng.below(2) as usize]);
                }
                let op = ["scn", "sc"][rng.below(2) as usize];
                content.push_str(&format!(
                    "/X{i} cs {} {op} {} 0 5 5 re f ",
                    tones.join(" "),
                    5 * i
                ));
            }
            let mut pdf = Pdf::new("0 0 20 20", &content);
            pdf.resources = format!(
                "/ColorSpace << {spaces}>> /ExtGState << /OP << /OP true /op true /OPM 1 >> >>"
            );
            pdf.objects = objects;
            let mut base = common::gs_options(72);
            base.draft = k % 4 == 3;
            exercise(&pdf.bytes(), &on_device(&base, process), &mut ok);
        }
        eprintln!("K6 {process:?}: Ok {ok} of {total}");
        assert!(ok > total / 7, "{process:?}: Ok {ok} of {total}");
    }
}

/// K3: the same bytes at `Rgb` and `Gray` — M10 and M12 on a 600 × 600 pt page: two runs, 1 and 4
/// threads, `render` and `render_rows` with `pass_rows` 2.
#[test]
fn same_bytes_across_threads_and_passes() {
    let big = |group: bool| {
        let mut pdf = page(600, GS_HALF, "/G0 gs 1 0 0 rg 0 0 600 600 re f");
        if group {
            pdf.page
                .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        }
        pdf.bytes()
    };
    for bytes in [big(false), big(true)] {
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        for col in [Col::Rgb, Col::Alpha, Col::Gray] {
            let mut outs = Vec::new();
            for threads in [1, 4, 1, 4] {
                let mut o = options(col, None);
                o.threads = threads;
                let whole = ifpdf_render::render(&doc, &page, &o)
                    .expect("render")
                    .plates;
                outs.push(joined(&[whole]));
                o.pass_rows = 2;
                let mut parts = Vec::new();
                ifpdf_render::render_rows(&doc, &page, &o, &mut |_, plates| {
                    parts.push(plates);
                    Ok(())
                })
                .expect("render_rows");
                outs.push(joined(&parts));
            }
            assert!(outs.windows(2).all(|w| w[0] == w[1]), "{col:?}");
        }
    }
}

//
#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    /// `Cmyk`: the plates of gs.
    Plates,
    /// `Cmyk` with `glyph_bitmap_in_compositor`: `tiff32nc`.
    Composite,
    Rgb,
    Gray,
    /// The plates, the images in the content of a luminosity mask over a black page.
    InMask,
    /// As `InMask`, there in a group: gs keeps the rules of the plates.
    InMaskGroup,
    /// As `InMask`, there under a soft mask of the state, all white: the rules of the plates too.
    InMaskState,
}

impl Class {
    fn in_mask(self) -> bool {
        matches!(
            self,
            Class::InMask | Class::InMaskGroup | Class::InMaskState
        )
    }

    fn options(self) -> Options {
        match self {
            Class::Plates | Class::InMask | Class::InMaskGroup | Class::InMaskState => {
                Options::new(72)
            }
            Class::Composite => {
                let mut o = Options::new(72);
                o.glyph_bitmap_in_compositor = true;
                o
            }
            Class::Rgb => options(Col::Rgb, None),
            Class::Gray => options(Col::Gray, None),
        }
    }

    /// The page of `content`, which draws the XObjects `names`; the `objects` are 5, 6, ….
    fn page(self, (w, h): (u32, u32), content: &str, names: &str, objects: &[Vec<u8>]) -> Vec<u8> {
        let mut pdf = Pdf::new(&format!("0 0 {w} {h}"), content);
        pdf.objects = objects.to_vec();
        pdf.resources = format!("/XObject << {names} >>");
        if self.in_mask() {
            let form = |resources: &str, keys: &str, content: &[u8]| {
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 {w} {h}] /Resources << {resources} >> \
                         /Group << /S /Transparency {keys} >>"
                    ),
                    content,
                )
            };
            if self == Class::InMaskGroup {
                let inner = 5 + pdf.objects.len();
                (pdf.objects).push(form(&pdf.resources, "", content.as_bytes()));
                pdf.resources = format!("/XObject << /Y {inner} 0 R >>");
                pdf.content = b"/Y Do".to_vec();
            }
            let keys = "/I true /CS /DeviceGray";
            if self == Class::InMaskState {
                let white = 5 + pdf.objects.len();
                (pdf.objects).push(form("", keys, format!("1 g 0 0 {w} {h} re f").as_bytes()));
                pdf.resources.push_str(&format!(
                    " /ExtGState << /W << /SMask << /S /Luminosity /G {white} 0 R >> >> >>"
                ));
                pdf.content = format!("/W gs {content}").into_bytes();
            }
            let group = 5 + pdf.objects.len();
            (pdf.objects).push(form(&pdf.resources, keys, &pdf.content));
            pdf.content = format!("/M gs 0 g 0 0 {w} {h} re f").into_bytes();
            pdf.resources =
                format!("/ExtGState << /M << /SMask << /S /Luminosity /G {group} 0 R >> >> >>");
        }
        pdf.bytes()
    }
}

/// Which of two samples takes a pixel whose centre lies on the edge between them, by the class of
/// the device, the kind of image and its pose. An image of 16 samples of two colours in turn is
/// drawn on 8 px along its row, so every centre lies on such an edge and a patch is flat: of the
/// later sample by [a, b), of the earlier one by (a, b]. Source: gs 10.08.0, the table of D1.
///
///
/// Catches a wrong class, a space sent to the wrong rule, a colour key asked where it is in
/// effect and not in the dictionary (an own `/SMask` puts it out of effect, not out of the rule),
/// and a mask of the image or of the state forgotten inside a luminosity mask.
#[test]
fn edge_between_two_samples_by_class() {
    // The name, the dictionary, the first sample and the second one (dark, light); by [a, b) in
    // portrait and landscape: on the plates, in the composite class.
    type Kind = (
        &'static str,
        &'static str,
        &'static [u8],
        &'static [u8],
        [bool; 2],
        [bool; 2],
    );
    const LOW: bool = true;
    const HIGH: bool = false;
    const RGB8: &str = "/ColorSpace /DeviceRGB /BitsPerComponent 8";
    const OWN_SMASK: &str = "rgb 8, an own /SMask";
    let kinds: [Kind; 8] = [
        (
            "gray 8",
            "/ColorSpace /DeviceGray /BitsPerComponent 8",
            &[0],
            &[255],
            [LOW; 2],
            [LOW; 2],
        ),
        ("rgb 8", RGB8, &[0; 3], &[255; 3], [HIGH; 2], [LOW, HIGH]),
        (
            "DeviceN 8",
            "/ColorSpace [/DeviceN [/Cyan /Magenta] /DeviceCMYK 5 0 R] /BitsPerComponent 8",
            &[255; 2],
            &[0; 2],
            [HIGH; 2],
            [HIGH; 2],
        ),
        (
            "rgb 16",
            "/ColorSpace /DeviceRGB /BitsPerComponent 16",
            &[0; 6],
            &[255; 6],
            [HIGH, LOW],
            [HIGH; 2],
        ),
        (
            "rgb 8, a colour key",
            "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [1 1 1 1 1 1]",
            &[0; 3],
            &[255; 3],
            [HIGH; 2],
            [HIGH; 2],
        ),
        (
            "rgb 8, a colour key beside an own /SMask",
            "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [1 1 1 1 1 1] /SMask 6 0 R",
            &[0; 3],
            &[255; 3],
            [HIGH; 2],
            [HIGH; 2],
        ),
        (
            OWN_SMASK,
            "/ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R",
            &[0; 3],
            &[255; 3],
            [HIGH; 2],
            [LOW, HIGH],
        ),
        // A black image, the samples are those of its own mask: the composite rule on the plates.
        (
            "gray 16, an own /SMask",
            "",
            &[255; 2],
            &[0; 2],
            [HIGH; 2],
            [HIGH; 2],
        ),
    ];
    let image = |dict: &str, first: &[u8], second: &[u8]| {
        let row: Vec<u8> = (0..8).flat_map(|_| [first, second].concat()).collect();
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 16 /Height 1 {dict}"),
            &row,
        )
    };
    let one = |dict: &str, sample: &[u8]| {
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 {dict}"),
            sample,
        )
    };
    let mut objects = vec![
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{0 0}",
        ),
        one("/ColorSpace /DeviceGray /BitsPerComponent 8", &[255]),
    ];
    let (mut names, mut content) = (String::new(), String::new());
    for (k, &(name, dict, first, second, ..)) in kinds.iter().enumerate() {
        names.push_str(&format!("/I{k} {} 0 R ", 5 + objects.len()));
        if dict.is_empty() {
            let mask = 6 + objects.len();
            objects.push(one(
                &format!("/ColorSpace /DeviceGray /BitsPerComponent 8 /SMask {mask} 0 R"),
                &[0],
            ));
            let gray16 = "/ColorSpace /DeviceGray /BitsPerComponent 16";
            objects.push(image(gray16, first, second));
        } else {
            objects.push(image(dict, first, second));
        }
        assert!(!name.is_empty());
        let x = 2 + 12 * k;
        // The row runs in the growing device coordinate: to the right, then down.
        content.push_str(&format!("q 8 0 0 8 {x} 14 cm /I{k} Do Q "));
        content.push_str(&format!("q 0 -8 8 0 {x} 10 cm /I{k} Do Q "));
    }
    let size = (12 * kinds.len() as u32 + 2, 24);
    for class in [
        Class::Plates,
        Class::Composite,
        Class::Rgb,
        Class::Gray,
        Class::InMask,
        Class::InMaskGroup,
        Class::InMaskState,
    ] {
        let bytes = class.page(size, &content, &names, &objects);
        let plates = render(&bytes, &class.options()).expect("render");
        let additive = matches!(class, Class::Rgb | Class::Gray);
        let dark = |x: usize, y: usize| {
            let at = y * plates.width as usize + x;
            let ink = plates.planes.iter().map(|plane| match &plane.samples {
                Samples::U8(v) => v[at],
                Samples::U16(v) => (v[at] >> 8) as u8,
            });
            let most = ink.clone().max().unwrap();
            if additive { most < 200 } else { most > 100 }
        };
        for (k, &(name, .., on_plates, composite)) in kinds.iter().enumerate() {
            // The backdrop of the mask is as black as the image of the last kind.
            if class.in_mask() && name.starts_with("gray 16") {
                continue;
            }
            let rule = match class {
                Class::Plates | Class::InMaskGroup | Class::InMaskState => on_plates,
                // Its own mask keeps it out of the composite rule there.
                Class::InMask if name == OWN_SMASK => on_plates,
                _ => composite,
            };
            for (pose, low) in rule.into_iter().enumerate() {
                let (x0, y0) = (2 + 12 * k, 2 + 12 * pose);
                let got: Vec<bool> = (y0..y0 + 8)
                    .flat_map(|y| (x0..x0 + 8).map(move |x| (x, y)))
                    .map(|(x, y)| dark(x, y))
                    .collect();
                // By [a, b) the later sample, the light one; a light sample of the mask lets the
                // black page through.
                let want = low == class.in_mask();
                assert!(
                    got.iter().all(|&dark| dark == want),
                    "{class:?}, {name}, {}: by [a, b) {low}, dark px {} of 64",
                    ["portrait", "landscape"][pose],
                    got.iter().filter(|&&dark| dark).count()
                );
            }
        }
    }
}

/// An image with `/Interpolate` enlarged to more rows is converted before the filter in the
/// composite class. Its twin is an image of the space painted into, made of the levels the engine
/// gives to each sample without the key at 1 px a sample: with the key the two are equal within a
/// level, reduced they are not. A Separation image is filtered first and is not its twin. Source:
/// gs 10.08.0.
///
/// Catches the order lost on one of the ways: beside a spot plate, with one component, in the
/// content of a luminosity mask on the plates, and in the rows of the workers.
#[test]
fn filter_takes_the_colours_of_an_enlargement() {
    // The class, the space, its components, the samples of a side, whether the twin is equal at an
    // enlargement.
    let cases = [
        (Class::Composite, "/DeviceRGB", 3, 20, true),
        (
            Class::Composite,
            "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]",
            1,
            20,
            true,
        ),
        // RGB into the gray of a mask is linear within a level: the order would not show.
        (Class::InMask, "/DeviceCMYK", 4, 20, true),
        // A device with plates of its own for the colourant would not show the order.
        (
            Class::Rgb,
            "[/Separation /Spot /DeviceCMYK 6 0 R]",
            1,
            20,
            false,
        ),
        // Samples enough for the workers.
        (Class::Composite, "/DeviceRGB", 3, 256, true),
    ];
    let tint = "/FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.7 0.2 0.4] /N 1";
    for (class, space, comps, side, equal) in cases {
        let mut seed = 7u32;
        let samples: Vec<u8> = (0..side * side * comps)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8
            })
            .collect();
        // The page of an image of `space` drawn at `px`, beside a square of a spot colour.
        let draw = |space: &str, data: &[u8], px: usize, key: bool, threads: usize| {
            let mut objects = vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {side} /Height {side} \
                     /BitsPerComponent 8 /ColorSpace {space} /Interpolate {key}"
                ),
                data,
            )];
            objects.push(format!("<< {tint} >>").into_bytes());
            objects.push(stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /ColorSpace \
                 << /S [/Separation /Other /DeviceCMYK 6 0 R] >> >>",
                b"/S cs 0.5 scn 0 0 2 2 re f",
            ));
            let page = px as u32 + 8;
            let content = format!("q {px} 0 0 {px} 4 4 cm /I Do Q /F Do");
            let bytes = class.page((page, page), &content, "/I 5 0 R /F 7 0 R", &objects);
            let mut options = class.options();
            options.contone_samples = class != Class::InMask;
            options.threads = threads;
            render(&bytes, &options).expect("render")
        };
        let process: &[usize] = match class {
            Class::InMask => &[3],
            Class::Rgb => &[0, 1, 2],
            _ => &[0, 1, 2, 3],
        };
        let levels = |plates: &Plates, px: usize| -> Vec<u8> {
            let at = |x: usize, y: usize| y * plates.width as usize + x;
            let plane = |p: usize| match &plates.planes[p].samples {
                Samples::U8(v) => v,
                Samples::U16(_) => panic!("8-bit plates"),
            };
            (0..px * px)
                .flat_map(|i| process.iter().map(move |&p| (i, p)))
                .map(|(i, p)| plane(p)[at(4 + i % px, 4 + i / px)])
                .collect()
        };
        let twin = levels(&draw(space, &samples, side, false, 1), side);
        let own = match class {
            Class::InMask => "/DeviceGray",
            Class::Rgb => "/DeviceRGB",
            _ => "/DeviceCMYK",
        };
        for (px, same) in [(side + side / 5, equal), (side / 2, false)] {
            let got = draw(space, &samples, px, true, 1);
            assert_eq!(
                got.planes,
                draw(space, &samples, px, true, 8).planes,
                "{class:?}, {space}, {side}: 1 and 8 threads"
            );
            let (got, of) = (levels(&got, px), levels(&draw(own, &twin, px, true, 1), px));
            let far = got.iter().zip(&of).map(|(a, b)| a.abs_diff(*b)).max();
            assert_eq!(
                far <= Some(1),
                same,
                "{class:?}, {space}, {side} samples at {px} px: {far:?} levels from its twin"
            );
        }
    }
}
