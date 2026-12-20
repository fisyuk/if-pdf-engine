//! The own families of A3 S1-19 (the brief, 'Own families') on types 2 and 3: Os, R, P, O, Ts. The
//! seeds, ranges and the number of cases are fixed by this file before the first comparison with
//! gs; pages of 100 × 100 pt, resolutions 72, 150, 300, 600 ppi.
// The angle ranges are the literals 3.14 and 6.28, fixed before the first comparison with gs (the
// brief, 'Own families'): replacing them with `PI` would change the cases.
#![allow(clippy::approx_constant)]

use crate::cases::{Case, Expect, F01, FL, WHOLE, pattern_page, sh_page, t2, t3};
use crate::common::{ISOCOATED, Pdf, SRGB, stream};

const MB: &str = "0 0 100 100";
const PPIS: [u32; 4] = [72, 150, 300, 600];
const CMYK: &str = "/DeviceCMYK";

/// The seeds of the families (the brief: 'the seeds, ranges and the number of cases by a commit
/// before the first comparison').
const SEED_OS: u64 = 0x5119_0001;
const SEED_R: u64 = 0x5119_0002;
const SEED_P: u64 = 0x5119_0003;
const SEED_C: u64 = 0x5119_0005;

/// xorshift64*: the same sequence on all machines.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in [a, b), to hundredths (the lexer does not read an exponent).
    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((a + (b - a) * u) * 100.0).round() / 100.0
    }

    pub fn pick(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn chance(&mut self, p: f64) -> bool {
        self.range(0.0, 1.0) < p
    }
}

pub fn n(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s == "-0" { "0".into() } else { s }
}

/// A case of a family; for a gs complaint (R8, 'Ilya') the 'draft' is compared with gs.
fn case(name: String, pdf: Vec<u8>, expect: Expect) -> Case {
    let draft = matches!(expect, Expect::NotReady(label) if label == "Ilya");
    Case {
        name,
        pdf,
        ppis: PPIS.to_vec(),
        expect,
        warning: None,
        built: None,
        sixteen: None,
        draft,
    }
}

const EXTENDS: [&str; 4] = ["false false", "true false", "false true", "true true"];

/// A CTM rotation about the centre of the page and a clip `re W n` (random).
fn env(rng: &mut Rng) -> String {
    let mut out = String::new();
    if rng.chance(0.4) {
        let a = rng.range(-3.14, 3.14);
        let (c, s) = (a.cos(), a.sin());
        let tx = 50.0 - 50.0 * c + 50.0 * s;
        let ty = 50.0 - 50.0 * s - 50.0 * c;
        out.push_str(&format!(
            "{:.4} {:.4} {:.4} {:.4} {:.4} {:.4} cm ",
            c, s, -s, c, tx, ty
        ));
    }
    if rng.chance(0.5) {
        let x = rng.range(-5.0, 60.0);
        let y = rng.range(-5.0, 60.0);
        let w = rng.range(5.0, 70.0);
        let h = rng.range(5.0, 70.0);
        out.push_str(&format!("{} {} {} {} re W n", n(x), n(y), n(w), n(h)));
    }
    out.trim_end().to_string()
}

/// The function of an axial: (a dictionary or a reference, objects, the expectation).
fn axial_function(rng: &mut Rng, d0: f64, d1: f64) -> (String, Vec<Vec<u8>>, Expect) {
    let (lo, hi) = (d0.min(d1), d0.max(d1));
    let dom = format!("/Domain [{} {}]", n(lo), n(hi));
    let c = |rng: &mut Rng| format!("{} {} 0 0", n(rng.range(0.0, 1.0)), n(rng.range(0.0, 1.0)));
    match rng.pick(5) {
        0 => (
            format!(
                "<< /FunctionType 2 {dom} /C0 [{}] /C1 [{}] /N {} >>",
                c(rng),
                c(rng),
                n(rng.range(0.5, 2.0))
            ),
            Vec::new(),
            Expect::Match,
        ),
        1 => {
            let b = n(lo + (hi - lo) * rng.range(0.2, 0.8));
            let sub = |rng: &mut Rng| {
                format!(
                    "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {} >>",
                    c(rng),
                    c(rng),
                    n(rng.range(0.5, 2.0))
                )
            };
            let encode = if rng.chance(0.5) {
                "0 1 0 1"
            } else {
                "1 0 0 1"
            };
            (
                format!(
                    "<< /FunctionType 3 {dom} /Functions [{} {}] /Bounds [{b}] /Encode [{encode}] >>",
                    sub(rng),
                    sub(rng)
                ),
                Vec::new(),
                Expect::Match,
            )
        }
        2 | 3 => {
            let size = 2 + rng.pick(8);
            let cubic = rng.chance(0.25);
            let data: Vec<u8> = (0..size)
                .flat_map(|_| [(rng.next() % 256) as u8, (rng.next() % 256) as u8, 0, 0])
                .collect();
            let order = if cubic { " /Order 3" } else { "" };
            (
                "6 0 R".into(),
                vec![stream(
                    &format!(
                        "/FunctionType 0 {dom} /Range [0 1 0 1 0 1 0 1] /Size [{size}] \
                         /BitsPerSample 8{order}"
                    ),
                    &data,
                )],
                // A cubic table is drawn (brief S1-263 P3-2; its former 'draft' was byte for byte
                // with gs, brief S1-28 A3). With `/Size` < 4, `/Order 3` does not apply (ISO
                // 32000-1 §7.10.2): `/Size [3]` has a twin in `os`.
                Expect::Match,
            )
        }
        _ => {
            let k = n(rng.range(0.2, 1.0));
            let program = if rng.chance(0.5) {
                format!("{{ dup mul {k} mul 0 0 0 }}")
            } else {
                format!("{{ {k} mul 1 exch sub dup 0.5 mul 0 0 }}")
            };
            (
                "6 0 R".into(),
                vec![stream(
                    &format!("/FunctionType 4 {dom} /Range [0 1 0 1 0 1 0 1]"),
                    program.as_bytes(),
                )],
                Expect::Match,
            )
        }
    }
}

/// Os: random axials (100).
fn os() -> Vec<Case> {
    let mut rng = Rng(SEED_OS);
    let mut out = Vec::new();
    for i in 0..100 {
        let env = env(&mut rng);
        let (x0, y0) = (rng.range(-20.0, 120.0), rng.range(-20.0, 120.0));
        let (x1, y1) = if rng.chance(0.15) {
            // short axis
            (x0 + rng.range(-3.0, 3.0), y0 + rng.range(-3.0, 3.0))
        } else {
            (rng.range(-20.0, 120.0), rng.range(-20.0, 120.0))
        };
        let (d0, d1) = if rng.chance(0.3) {
            let a = rng.range(0.0, 2.0);
            (a, a + rng.range(0.1, 3.0))
        } else {
            (0.0, 1.0)
        };
        let (d0, d1) = if rng.chance(0.15) { (d1, d0) } else { (d0, d1) };
        let (function, objects, expect) = axial_function(&mut rng, d0, d1);
        let extend = EXTENDS[rng.pick(4)];
        let domain = if (d0, d1) == (0.0, 1.0) {
            String::new()
        } else {
            format!(" /Domain [{} {}]", n(d0), n(d1))
        };
        let coords = format!("{} {} {} {}", n(x0), n(y0), n(x1), n(y1));
        let shading = t2(CMYK, &coords, extend, &function, &domain);
        let mut c = case(
            format!("os-{i:03}"),
            sh_page(MB, &env, &shading, objects.clone(), ""),
            expect,
        );
        // `/Order 3` with `/Size [3]`: by the standard (ISO 32000-1 §7.10.2) it does not apply, the
        // function is linear; gs computes a cubic (repeated diff review of part 2, item 4). The
        // twin is the same function with `/Order 1`.
        let at = |o: &[u8], pat: &[u8]| o.windows(pat.len()).position(|w| w == pat);
        let order3 = b" /Order 3";
        if objects
            .first()
            .is_some_and(|o| at(o, order3).is_some() && at(o, b"/Size [3]").is_some())
        {
            // Byte for byte: the stream holds binary samples.
            let twin: Vec<Vec<u8>> = objects
                .iter()
                .map(|o| match at(o, order3) {
                    Some(k) => [&o[..k], &o[k + order3.len()..]].concat(),
                    None => o.clone(),
                })
                .collect();
            c.expect = Expect::Standard {
                equivalent: sh_page(MB, &env, &shading, twin, ""),
                window: WHOLE,
            };
            c.warning = Some("pdf.by_standard");
        }
        // os-010: the corner of a piece exactly at `/Bounds [0.75]` (`research/26` §19.4 item 1).
        // By the standard (S2, ISO 32000-1 §7.10.4) it is the right subfunction, gs takes the left
        // one; the coordinator's decision is by the standard. The twin has the boundary one f32
        // step below 0.75: gs on it takes the right subfunction at the corner 0.75.
        if i == 10 && function.contains("/Bounds [0.75]") {
            let twin = function.replace("/Bounds [0.75]", "/Bounds [0.7499999]");
            c.expect = Expect::Standard {
                equivalent: sh_page(
                    MB,
                    &env,
                    &t2(CMYK, &coords, extend, &twin, &domain),
                    objects,
                    "",
                ),
                window: WHOLE,
            };
            c.warning = Some("pdf.by_standard");
        }
        out.push(c);
    }
    out
}

/// R: radials (60), ten kinds of geometry each.
fn r() -> Vec<Case> {
    let mut rng = Rng(SEED_R);
    let mut out = Vec::new();
    for i in 0..60 {
        let kind = i % 10;
        let mut env = env(&mut rng);
        let mut extend = EXTENDS[rng.pick(4)];
        let (cx, cy) = (rng.range(20.0, 80.0), rng.range(20.0, 80.0));
        let coords = match kind {
            // concentric
            0 => {
                let (a, b) = (rng.range(0.0, 40.0), rng.range(5.0, 60.0));
                [cx, cy, a, cx, cy, b]
            }
            // one inside another with a shift
            1 => {
                let big = rng.range(30.0, 60.0);
                let (dx, dy) = (rng.range(-10.0, 10.0), rng.range(-10.0, 10.0));
                let small = rng.range(0.0, big - 15.0);
                if rng.chance(0.5) {
                    [cx, cy, big, cx + dx, cy + dy, small]
                } else {
                    [cx + dx, cy + dy, small, cx, cy, big]
                }
            }
            // acute cone: dr < d/3
            2 => {
                let d = rng.range(30.0, 70.0);
                let a = rng.range(0.0, 3.14);
                let r0 = rng.range(2.0, 15.0);
                let r1 = r0 + rng.range(0.0, d / 3.0 - 0.5);
                [cx, cy, r0, cx + d * a.cos(), cy + d * a.sin(), r1]
            }
            // obtuse cone: d/3 < dr ≤ d/√2 (here the 'st.' rollback changes the result) and larger
            3 => {
                let d = rng.range(20.0, 50.0);
                let a = rng.range(0.0, 6.28);
                let r0 = rng.range(2.0, 10.0);
                let r1 = r0 + d * rng.range(0.36, 0.69);
                [cx, cy, r0, cx + d * a.cos(), cy + d * a.sin(), r1]
            }
            // cylinder
            4 => {
                let d = rng.range(10.0, 60.0);
                let a = rng.range(0.0, 6.28);
                let r = rng.range(5.0, 30.0);
                [cx, cy, r, cx + d * a.cos(), cy + d * a.sin(), r]
            }
            // internal tangency
            5 => {
                let big = rng.range(20.0, 45.0);
                let small = rng.range(3.0, big - 5.0);
                let a = rng.range(0.0, 6.28);
                let d = big - small;
                if rng.chance(0.5) {
                    [cx, cy, big, cx + d * a.cos(), cy + d * a.sin(), small]
                } else {
                    [cx + d * a.cos(), cy + d * a.sin(), small, cx, cy, big]
                }
            }
            // 'big', the box at circle 0 (inside it)
            6 => {
                extend = "true true";
                env = format!("{} {} 6 6 re W n", n(cx - 3.0), n(cy - 3.0));
                [
                    cx,
                    cy,
                    rng.range(20.0, 40.0),
                    cx,
                    cy,
                    rng.range(300.0, 900.0),
                ]
            }
            // 'big', the box behind circle 1
            7 => {
                extend = "true true";
                let r1 = rng.range(10.0, 25.0);
                env = format!("{} {} 6 6 re W n", n(cx + r1 + 3.0), n(cy + r1 + 3.0));
                [cx, cy, rng.range(1.0, 8.0), cx, cy, r1]
            }
            // 'big', the box to the side behind circle 1
            8 => {
                let r1 = rng.range(10.0, 25.0);
                env = format!("{} {} 6 6 re W n", n(cx + r1 + 4.0), n(cy - 3.0));
                [cx, cy, rng.range(1.0, 8.0), cx, cy, r1]
            }
            // the centre is outside the page
            _ => {
                let (ox, oy) = (rng.range(-80.0, 180.0), rng.range(110.0, 180.0));
                [
                    ox,
                    oy,
                    rng.range(0.0, 30.0),
                    ox + rng.range(-40.0, 40.0),
                    oy - rng.range(20.0, 90.0),
                    rng.range(30.0, 120.0),
                ]
            }
        };
        let coords: Vec<String> = coords.iter().map(|&v| n(v.max(-1000.0))).collect();
        let f = if rng.chance(0.5) { FL } else { F01 };
        let shading = t3(CMYK, &coords.join(" "), extend, f, "");
        let pdf = sh_page(MB, &env, &shading, Vec::new(), "");
        // r-029 is 'big' without `Extend` under a clip `re W n` (§8.4): gs does not draw, by the
        // standard it is drawn (diff review of part 2, item 6; like r26-152 and 154). The twin is
        // the same shading without the clip, the window is the pixels touched by the clip
        // rectangle, its own at each resolution.
        if i == 29 {
            let rect: Vec<f64> = env
                .strip_suffix(" re W n")
                .expect("r-029: clip re W n")
                .split(' ')
                .map(|v| v.parse().unwrap())
                .collect();
            for ppi in PPIS {
                let mut c = case(
                    format!("r-{i:03}"),
                    pdf.clone(),
                    Expect::Standard {
                        equivalent: sh_page(MB, "", &shading, Vec::new(), ""),
                        window: touched(&rect, ppi),
                    },
                );
                c.ppis = vec![ppi];
                c.warning = Some("pdf.by_standard");
                out.push(c);
            }
            continue;
        }
        out.push(case(format!("r-{i:03}"), pdf, Expect::MatchOrStandard));
    }
    out
}

/// The pixels of the page `MB` at `ppi` touched by the rectangle `[x y w h]` (pt): `[x0, y0, x1,
/// y1)` in rows from the top, within the page. The side of the raster is `100·s` with rounding; the
/// row counts from the top of the raster: `side − y·s`.
fn touched(rect: &[f64], ppi: u32) -> [u32; 4] {
    let s = f64::from(ppi) / 72.0;
    let side = (100.0 * s).round();
    let [x, y, w, h] = [0, 1, 2, 3].map(|k| rect.get(k).copied().unwrap_or(0.0));
    let clamp = |v: f64| v.clamp(0.0, side) as u32;
    [
        clamp((x * s).floor()),
        clamp((side - (y + h) * s).floor()),
        clamp(((x + w) * s).ceil()),
        clamp((side - y * s).ceil()),
    ]
}

/// P: patterns (20).
fn p() -> Vec<Case> {
    let mut rng = Rng(SEED_P);
    let mut out = Vec::new();
    for i in 0..20 {
        let radial = i % 2 == 1;
        let shading = if radial {
            t3(CMYK, "50 50 5 50 50 45", EXTENDS[rng.pick(4)], FL, "")
        } else {
            t2(CMYK, "10 20 90 80", EXTENDS[rng.pick(4)], FL, "")
        };
        let mut extra = String::new();
        if rng.chance(0.6) {
            let a = rng.range(-1.0, 1.0);
            let s = rng.range(0.5, 1.5);
            extra.push_str(&format!(
                " /Matrix [{:.4} {:.4} {:.4} {:.4} {} {}]",
                s * a.cos(),
                s * a.sin(),
                -s * a.sin(),
                s * a.cos(),
                n(rng.range(-20.0, 20.0)),
                n(rng.range(-20.0, 20.0))
            ));
        }
        let shading = match i % 5 {
            1 => shading.replace(">>", "/BBox [20.3 15 80.6 85.2] >>"),
            2 => shading.replace(">>", "/Background [0 0.5 0 0] >>"),
            _ => shading,
        };
        let path = match i % 4 {
            0 => format!(
                "{} {} {} {} re f",
                n(rng.range(0.0, 20.0)),
                n(rng.range(0.0, 20.0)),
                n(rng.range(50.0, 80.0)),
                n(rng.range(50.0, 80.0))
            ),
            1 => "10 10 m 90 10 l 50 90 l h 30 30 m 70 30 l 50 70 l h f*".into(),
            2 => "10 50 m 10 100 90 0 90 50 c 90 90 10 90 10 50 c f".into(),
            _ => "q 5 5 70 70 re W n q 30 30 m 95 30 l 60 95 l h W n 0 0 100 100 re f Q Q".into(),
        };
        let content = format!("/Pattern cs /P0 scn {path}");
        let pdf = if i >= 16 {
            // A nested form: a pattern fill inside a Form XObject with its own matrix.
            let mut pdf = Pdf::new(MB, "q 0.8 0 0 0.8 10 10 cm /Fm0 Do Q");
            pdf.resources = "/XObject << /Fm0 5 0 R >>".into();
            pdf.objects.push(stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Resources << /Pattern << /P0 6 0 R >> >>",
                content.as_bytes(),
            ));
            pdf.objects
                .push(format!("<< /PatternType 2 /Shading 7 0 R{extra} >>").into_bytes());
            pdf.objects.push(shading.into_bytes());
            pdf.bytes()
        } else {
            pattern_page(MB, &content, &extra, &shading)
        };
        out.push(case(format!("p-{i:03}"), pdf, Expect::Match));
    }
    out
}

/// Indexed on CMYK: index 0 is white, 1–3 are C, M, Y.
const INDEXED: &str = "[/Indexed /DeviceCMYK 3 <00000000 FF000000 00FF0000 0000FF00>]";
/// Index 0 → 3.
const F_INDEX: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [3] /N 1 >>";

/// O: parse errors of §2 and the R8 kinds (20): the expectations are by step 0 (`measurements.md`
/// §1).
fn o() -> Vec<Case> {
    let refuse = Expect::NotReady("Ilya");
    let ff = "false false";
    let list: Vec<(&str, String, Expect)> = vec![
        (
            "function with 1 output on CMYK",
            t2(
                CMYK,
                "10 0 90 0",
                ff,
                "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
                "",
            ),
            refuse.clone(),
        ),
        (
            "Domain of type 2 with 3 numbers",
            t2(CMYK, "10 0 90 0", ff, FL, " /Domain [0 1 2]"),
            refuse.clone(),
        ),
        (
            "negative r0",
            t3(CMYK, "50 50 -5 50 50 40", ff, FL, ""),
            refuse.clone(),
        ),
        (
            "Coords of type 2 with 5 numbers",
            t2(CMYK, "10 0 90 0 5", ff, FL, ""),
            refuse.clone(),
        ),
        (
            "no Function",
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [10 0 90 0] >>".into(),
            refuse.clone(),
        ),
        (
            "equal ends of the Domain of type 3",
            t3(CMYK, "50 50 0 50 50 40", ff, FL, " /Domain [0.3 0.3]"),
            refuse.clone(),
        ),
        (
            "the Domain of the function does not cover the Domain of the shading",
            t2(CMYK, "10 0 90 0", ff, FL, " /Domain [0 2]"),
            refuse.clone(),
        ),
        (
            "a sub-function does not cover the Encode",
            t2(
                CMYK,
                "10 0 90 0",
                ff,
                &format!(
                    "<< /FunctionType 3 /Domain [0 1] /Functions [{F01} {F01}] /Bounds [0.5] /Encode [0 2 0 1] >>"
                ),
                "",
            ),
            refuse.clone(),
        ),
        (
            "Extend with 3 values",
            t2(CMYK, "10 0 90 0", "true true true", FL, ""),
            refuse.clone(),
        ),
        (
            "Extend with numbers",
            t2(CMYK, "10 0 90 0", "1 0", FL, ""),
            refuse.clone(),
        ),
        (
            "BBox with 3 numbers",
            t2(CMYK, "10 0 90 0", ff, FL, " /BBox [10 10 50]"),
            refuse.clone(),
        ),
        (
            "Domain of type 3 with 5 numbers",
            t3(CMYK, "50 50 0 50 50 40", ff, FL, " /Domain [0 1 5 7 9]"),
            refuse.clone(),
        ),
        (
            "function with 2 inputs",
            t2(
                CMYK,
                "10 0 90 0",
                ff,
                "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] >>",
                "",
            ),
            refuse,
        ),
        (
            "Coords of type 2 with 3 numbers",
            t2(CMYK, "10 30 90", ff, FL, ""),
            Expect::Match,
        ),
        (
            "Extend with 1 value",
            t2(CMYK, "10 0 90 0", "true", FL, ""),
            Expect::Match,
        ),
        (
            "Extend empty",
            t2(CMYK, "10 0 90 0", "", FL, ""),
            Expect::Match,
        ),
        (
            "BBox with 5 numbers",
            t2(CMYK, "10 0 90 0", ff, FL, " /BBox [20 15 70 80 7]"),
            Expect::Match,
        ),
        (
            "BBox ±10^9",
            t2(
                CMYK,
                "10 0 90 0",
                ff,
                FL,
                " /BBox [-1000000000 -1000000000 1000000000 1000000000]",
            ),
            Expect::Match,
        ),
        (
            "Domain of type 3 with 4 numbers",
            t3(CMYK, "50 50 0 50 50 40", ff, FL, " /Domain [0 1 0 1]"),
            Expect::Match,
        ),
        (
            "inverted BBox",
            t2(CMYK, "10 0 90 0", ff, FL, " /BBox [70.6 80 20.3 15]"),
            Expect::Match,
        ),
        // Indexed on types 2 and 3 is 'shall not' (ISO 32000-2 §8.7.4.4): broken input, the
        // shading is not drawn, the page is, with a `pdf.content` note (brief S1-252, D3, D2). gs
        // draws it silently: by the standard, the reference is gs on the page without it.
        (
            "Indexed on type 2",
            t2(INDEXED, "10 0 90 0", ff, F_INDEX, ""),
            Expect::Standard {
                equivalent: Pdf::new(MB, "").bytes(),
                window: WHOLE,
            },
        ),
        (
            "Indexed on type 3",
            t3(INDEXED, "50 50 5 50 50 40", ff, F_INDEX, ""),
            Expect::Standard {
                equivalent: Pdf::new(MB, "").bytes(),
                window: WHOLE,
            },
        ),
    ];
    list.into_iter()
        .enumerate()
        .map(|(i, (_what, shading, expect))| {
            // A type 4 function without a stream is a dictionary object: gs does not accept it
            // (like Zh29–Zh32).
            let shading = shading.replace(
                "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] >>",
                "6 0 R",
            );
            let objects = if shading.contains("6 0 R") {
                vec![stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ pop 0 0 0 }",
                )]
            } else {
                Vec::new()
            };
            let mut c = case(
                format!("o-{i:03}"),
                sh_page(MB, "", &shading, objects, ""),
                expect,
            );
            if shading.contains(INDEXED) {
                c.draft = false;
                c.warning = Some("pdf.content");
            }
            c
        })
        .collect()
}

/// Ts: colour spaces on types 2 and 3 (30).
fn c() -> Vec<Case> {
    let mut rng = Rng(SEED_C);
    let mut out = Vec::new();
    let tint =
        |outs: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{outs}] /N 1 >>");
    for i in 0..30 {
        let kind = i % 10;
        let mut objects: Vec<Vec<u8>> = Vec::new();
        let expect = Expect::Match;
        let (space, function) = match kind {
            0 => (
                format!("[/Separation /Spot{i} /DeviceCMYK {}]", tint("0 .5 1 0")),
                "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_string(),
            ),
            1..=4 => {
                let k = kind + 1;
                let names: Vec<String> = (0..k).map(|j| format!("/Ink{i}x{j}")).collect();
                let c0 = vec!["0"; k].join(" ");
                let c1: Vec<String> = (0..k).map(|_| n(rng.range(0.2, 1.0))).collect();
                (
                    format!("[/DeviceN [{}] /DeviceCMYK 6 0 R]", names.join(" ")),
                    format!(
                        "<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{}] /N 1 >>",
                        c1.join(" ")
                    ),
                )
            }
            5 => (
                "/DeviceGray".into(),
                "<< /FunctionType 2 /Domain [0 1] /C0 [0.1] /C1 [0.9] /N 1 >>".into(),
            ),
            6 => (
                "/DeviceRGB".into(),
                format!(
                    "<< /FunctionType 2 /Domain [0 1] /C0 [{} {} {}] /C1 [{} {} {}] /N 1 >>",
                    n(rng.range(0.0, 1.0)),
                    n(rng.range(0.0, 1.0)),
                    n(rng.range(0.0, 1.0)),
                    n(rng.range(0.0, 1.0)),
                    n(rng.range(0.0, 1.0)),
                    n(rng.range(0.0, 1.0))
                ),
            ),
            7 => {
                objects.push(stream("/N 3", SRGB));
                (
                    "[/ICCBased 6 0 R]".into(),
                    "<< /FunctionType 2 /Domain [0 1] /C0 [1 0.2 0] /C1 [0 0.3 1] /N 1 >>".into(),
                )
            }
            8 => {
                objects.push(stream("/N 4", ISOCOATED));
                (
                    "[/ICCBased 6 0 R]".into(),
                    "<< /FunctionType 2 /Domain [0 1] /C0 [0 0.2 0.9 0] /C1 [0.8 0 0.1 0.2] /N 1 >>".into(),
                )
            }
            _ => {
                // Lab with the default Range (−100…100) is the R11 branch (a), lifted (S1-28 R4).
                (
                    "[/Lab << /WhitePoint [0.9505 1 1.089] >>]".into(),
                    "<< /FunctionType 2 /Domain [0 1] /C0 [30 -20 40] /C1 [80 50 -30] /N 1 >>"
                        .into(),
                )
            }
        };
        if (1..=4).contains(&kind) {
            // The alternate function of DeviceN: k inputs → 4 outputs (PostScript).
            let k = kind + 1;
            let mut prog = String::from("{ ");
            for _ in 1..k {
                prog.push_str("pop ");
            }
            prog.push_str("dup 0.5 mul exch dup 0.3 mul exch 0 }");
            let domain = vec!["0 1"; k].join(" ");
            objects.push(stream(
                &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
                prog.as_bytes(),
            ));
        }
        let ext = EXTENDS[rng.pick(4)];
        let shading = if i % 2 == 0 {
            t2(&space, "10 20 90 70", ext, &function, "")
        } else {
            t3(&space, "40 50 5 55 50 45", ext, &function, "")
        };
        // Overprint: OP and OPM 1 on some pages (the shading's OPM is 0, §3.1).
        let (env, res) = if i % 3 == 0 {
            (
                "/GS0 gs 0 0 0 0.3 k 0 0 100 100 re f".to_string(),
                " /ExtGState << /GS0 << /op true /OP true /OPM 1 >> >>".to_string(),
            )
        } else {
            (String::new(), String::new())
        };
        let content = if env.is_empty() {
            String::new()
        } else {
            format!("{env} /Sh0 sh")
        };
        out.push(case(
            format!("c-{i:03}"),
            sh_page(MB, &content, &shading, objects, &res),
            expect,
        ));
    }
    // DeviceN with 9 colourants by one table function (9 outputs) is the R11 branch (b), replacing
    // the last one. The generator was changed after the first comparison: it was a type 2 function,
    // which has no 'grid' rule (`result.md`, 'Deviations').
    if let Some(last) = out.last_mut() {
        let names: Vec<String> = (0..9).map(|j| format!("/Nine{j}")).collect();
        let mut prog = String::from("{ ");
        for _ in 0..8 {
            prog.push_str("pop ");
        }
        prog.push_str("0 0 0 }");
        let domain = ["0 1"; 9].join(" ");
        let shading = t2(
            &format!("[/DeviceN [{}] /DeviceCMYK 6 0 R]", names.join(" ")),
            "10 20 90 70",
            "false false",
            "7 0 R",
            "",
        );
        let mut samples = vec![0u8; 9];
        samples.extend([128u8; 9]);
        last.pdf = sh_page(
            MB,
            "",
            &shading,
            vec![
                stream(
                    &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
                    prog.as_bytes(),
                ),
                stream(
                    &format!(
                        "/FunctionType 0 /Domain [0 1] /Range [{domain}] /Size [2] \
                         /BitsPerSample 8"
                    ),
                    &samples,
                ),
            ],
            "",
        );
        // DeviceN with 9 colourants by one function is kind Ts9, ready (S1-28, R2).
        last.expect = Expect::Match;
    }
    out
}

/// All A3 families (part 2).
pub fn all() -> Vec<Case> {
    let mut out = os();
    out.extend(r());
    out.extend(p());
    out.extend(o());
    out.extend(c());
    out
}
