//! F is type 1, S is meshes 4–7, O is mesh and type 1 errors, Ts is colour spaces on types 4 and 6.
//! The seeds, ranges and the number of cases are fixed by this file before the first comparison
//! with gs; pages of 100 × 100 pt, resolutions 72, 150, 300, 600 ppi. The 'smooth colour'
//! expectation is with the R12 twin (the same geometry with solid colours) and a page without
//! shading (M in gs).
// The angle range is the literal 6.28, fixed before the first comparison with gs (as in
// `families.rs`).
#![allow(clippy::approx_constant)]

use crate::cases::{Case, Expect};
use crate::common::{ISOCOATED, Pdf, SRGB, stream};
use crate::families::{Rng, n};
use crate::meshes::{Mesh, Record, rect_inner, rect_points, twin};

const SEED_F: u64 = 0x5119_0011;
const SEED_S: u64 = 0x5119_0012;
const SEED_C: u64 = 0x5119_0014;

const MB: &str = "0 0 100 100";
const PPIS: [u32; 4] = [72, 150, 300, 600];
/// The mesh coordinates of the families: `Decode [0 100]` is the whole page.
const XY: (f64, f64) = (0.0, 100.0);

/// The page: the environment `env`, then `/Sh0 sh` (without it, with `sh = false`, a page without
/// shading); the shading is object 5, then `objects`; `res` is the resources beyond `/Shading`.
pub(crate) fn page(env: &str, res: &str, shading: &[u8], objects: &[Vec<u8>], sh: bool) -> Vec<u8> {
    let content = match (env.is_empty(), sh) {
        (_, false) => env.to_string(),
        (true, true) => "/Sh0 sh".into(),
        (false, true) => format!("{env} /Sh0 sh"),
    };
    let mut pdf = Pdf::new(MB, &content);
    pdf.resources = format!("/Shading << /Sh0 5 0 R >>{res}");
    pdf.objects.push(shading.to_vec());
    pdf.objects.extend(objects.iter().cloned());
    pdf.bytes()
}

/// Types 4 to 7: the cases outside the class against gs on their own page, which gs draws at its
/// smoothness 0.02. They go against gs at `/SM 0`, where gs is nearest to the colour of each
/// pixel by the standard.
const FINE: &[&str] = &[
    "с-002",
    "с-003",
    "с-006",
    "с-010",
    "с-011",
    "с-012",
    "с-015",
    "с-018",
    "с-022",
    "с-023",
    "с-026",
    "с-027",
    "с-028",
    "с-030",
    "с-031",
    "с-033",
    "с-034",
    "с-035",
    "с-038",
    "с-039",
    "с-040",
    "с-042",
    "с-043",
    "с-050",
    "с-051",
    "цс-003",
    "цс-004",
    "цс-005",
    "цс-007",
    "цс-008",
    "цс-009",
    "цс-010",
    "цс-011",
    "р11-icc-lab-013",
    "р11-icc-lab-018",
    "р11-lab-003",
    "р11-lab-007",
    "р11-lab-015",
    "р11-lab-019",
    "р11-т45-008",
    "р11-ц9-сетка-4",
    "р11-ц9-сетка-6",
];

/// The cases that differ from gs at `/SM 0` too, each with its reason. Types 4 and 5: all their
/// disputed pixels lie in the strip half a pixel wide along a side of an element, outside its
/// triangle: the standard names no colour there, the engine takes that of the nearest point of the
/// triangle, gs another one. Types 6 and 7: the pixels lie in such a strip, at the envelope of a
/// fold, within a pixel of the edge of the visible sheet, inside a fold, where gs shows another
/// sheet of the same patch (by ISO 32000-2, 8.7.4.5.7, the largest `v` counts, then the largest
/// `u`), or on a slope of over 13 levels a pixel, where gs has the colour of the same sheet beside
/// the centre: [`crate::steep`] has those pixels and bounds the place. Each pixel was checked
/// against the exact value; the distances are in levels of 255.
///
pub(crate) const EDGES: &[(&str, &str)] = &[
    (
        "с-028",
        "6 pixels: the engine 0.6 off the exact value, gs 20",
    ),
    (
        "с-033",
        "2 pixels: the engine 0.6 off the exact value, gs 19",
    ),
    (
        "с-040",
        "16 pixels of two sides that coincide with different colours, so the nearest point has two \
         values: the engine's rule takes the later side",
    ),
    (
        "цс-004",
        "1 pixel: the engine 0.6 off the exact value, gs 14",
    ),
    (
        "цс-008",
        "1 pixel: the engine 0.3 off the exact value, gs 21",
    ),
    (
        "цс-010",
        "20 pixels: the engine 0.7 off the exact value, gs 112",
    ),
    (
        "р11-lab-019",
        "9 pixels: the engine equal to a page of the exact colour, gs 29 off it",
    ),
    (
        "р11-lab-шире-сетка-4",
        "2 pixels: the engine equal to a page of the exact colour, gs 27 off it",
    ),
    (
        "р11-icc-шире-сетка-4",
        "1 pixel: the engine equal to a page of the exact colour, gs 99 off it",
    ),
    (
        "р11-т45-008",
        "1 pixel: the engine 0.9 off the exact value, gs 15",
    ),
    (
        "р11-ц9-сетка-4",
        "2 pixels: the engine 0.6 off the exact value, gs 15",
    ),
    (
        "r26-110",
        "130 pixels: the engine 0.3 off the exact value, gs 235",
    ),
    (
        "r26-112",
        "5 pixels: the engine 0.7 off the exact value, gs 150",
    ),
    (
        "с-002",
        "49 pixels at 72 ppi, 105, 232, 449 at 150, 300, 600, some inside a fold: the engine \
         1.0 off the exact value, gs 214",
    ),
    (
        "с-006",
        "59 pixels: the engine 1.0 off the exact value, gs 36",
    ),
    (
        "с-010",
        "31 pixels at 72 ppi, 75, 199, 384 at 150, 300, 600, some inside a fold: the engine 0.9 \
         off the exact value, gs 90",
    ),
    (
        "с-011",
        "12 pixels: the engine 0.7 off the exact value, gs 65; 1 in the strip of an upper \
         patch, gs in one colour the same",
    ),
    (
        "с-015",
        "49 pixels, some inside a fold: the engine 0.9 off the exact value, gs 125",
    ),
    (
        "с-018",
        "42 pixels at 72 ppi, 119, 248, 490 at 150, 300, 600, some inside a fold: the engine \
         1.1 off the exact value, gs 135; 4 that gs leaves out in one colour too; 1 in the \
         strip of an upper patch, gs in one colour the same; 1 on a steep slope",
    ),
    (
        "с-022",
        "40 pixels at 72 ppi, 97, 252, 464 at 150, 300, 600, some inside a fold: the engine 0.8 \
         off the exact value, gs 89; 2 that gs leaves out in one colour too",
    ),
    (
        "с-023",
        "6 pixels: the engine 0.5 off the exact value, gs 70",
    ),
    (
        "с-026",
        "49 pixels at 72 ppi, 108, 221, 499 at 150, 300, 600, some inside a fold: the engine \
         1.1 off the exact value, gs 255; 1 that gs leaves out in one colour too",
    ),
    (
        "с-027",
        "57 pixels, some inside a fold: the engine 0.8 off the exact value, gs 167",
    ),
    (
        "с-030",
        "7 pixels at 72 ppi, 16, 47, 77 at 150, 300, 600: the engine 0.8 off the exact value, \
         gs 196",
    ),
    (
        "с-031",
        "11 pixels: the engine 0.9 off the exact value, gs 34",
    ),
    (
        "с-034",
        "29 pixels: the engine 1.0 off the exact value, gs 141",
    ),
    (
        "с-035",
        "49 pixels, some inside a fold: the engine 0.9 off the exact value, gs 199",
    ),
    (
        "с-038",
        "3 pixels: the engine 1.0 off the exact value, gs 32",
    ),
    (
        "с-039",
        "42 pixels: the engine 0.9 off the exact value, gs 122",
    ),
    (
        "с-042",
        "27 pixels at 72 ppi, 65, 123, 274 at 150, 300, 600, some inside a fold: the engine \
         0.8 off the exact value, gs 134; 1 that gs leaves out in one colour too",
    ),
    (
        "с-043",
        "9 pixels: the engine 0.7 off the exact value, gs 37",
    ),
    (
        "с-050",
        "26 pixels: the engine 0.8 off the exact value, gs 131",
    ),
    (
        "с-051",
        "44 pixels, some inside a fold: the engine 1.3 off the exact value, gs 253",
    ),
    (
        "цс-003",
        "48 pixels at 72 ppi, 100, 191, 461 at 150, 300, 600, some inside a fold: the engine \
         0.9 off the exact value, gs 158; 2 that gs leaves out in one colour too",
    ),
    (
        "цс-005",
        "21 pixels, some inside a fold: the engine 0.8 off the exact value, gs 56",
    ),
    (
        "цс-009",
        "49 pixels: the engine 0.8 off the exact value, gs 107",
    ),
    (
        "цс-011",
        "48 pixels at 72 ppi, 76, 182, 346 at 150, 300, 600: the engine 0.9 off the exact \
         value, gs 196; 1 in the strip of an upper patch, gs in one colour the same",
    ),
    (
        "р11-ц9-сетка-6",
        "6 pixels: the engine 0.7 off the exact value, gs 41",
    ),
    (
        "с-003",
        "1 pixel in the strip of an upper patch: the engine has its colour, gs that of the \
         lower one; in one colour gs paints the strip too",
    ),
    (
        "цс-007",
        "16 pixels, some inside a fold: the engine equal to a page of the exact colour, gs 57 off it",
    ),
    (
        "р11-lab-007",
        "44 pixels, some inside a fold: the engine equal to a page of the exact colour, gs 206 off it",
    ),
    (
        "р11-icc-lab-018",
        "9 pixels: the engine equal to a page of the exact colour, gs 122 off it",
    ),
    (
        "р11-lab-шире-сетка-6",
        "17 pixels: the engine equal to a page of the exact colour, at one pixel to a page of a \
         colour within 1/16 pixel, gs 46 off it; 1 on a steep slope",
    ),
    (
        "р11-lab-015",
        "25 pixels, 10 of them on a steep slope: the engine equal to a page of the exact colour, gs \
         34 off it",
    ),
    (
        "р11-icc-шире-сетка-6",
        "21 pixels: the engine within 2 of a page of the exact colour, gs 86 off it",
    ),
];

/// The environment and the resources `env`, `res` with `/SM 0` in front.
pub(crate) fn fine(env: &str, res: &str) -> (String, String) {
    const SM: &str = "/ExtGState << /SM0 << /SM 0 >> ";
    let res = if res.contains("/ExtGState << ") {
        res.replacen("/ExtGState << ", SM, 1)
    } else {
        format!("{res} {SM}>>")
    };
    (format!("/SM0 gs {env}").trim_end().to_string(), res)
}

/// A 'smooth colour' case: the twin is the shading `twin` with the objects `twin_objects`.
pub(crate) fn smooth(
    name: String,
    (env, res): (&str, &str),
    (shading, objects): (&[u8], &[Vec<u8>]),
    (twin, twin_objects): (&[u8], &[Vec<u8>]),
) -> Case {
    let pdf = page(env, res, shading, objects, true);
    let twin = page(env, res, twin, twin_objects, true);
    let blank = page(env, res, shading, objects, false);
    let expect = if FINE.contains(&name.as_str()) {
        let (env, res) = fine(env, res);
        // `t` up to 1.5 over a function of the domain [0 1]: gs clips it at the vertex, the standard
        // at the call (D1), so gs gets the function continued by its value at 1.
        let wide = "/Function << /FunctionType 3 /Domain [0 1.5] /Bounds [1] /Encode [0 1 1 1] \
                    /Functions [6 0 R 6 0 R] >>";
        let shading = if find(shading, b" 0 1.5]").is_some() {
            replace(shading, "/Function 6 0 R", wide)
        } else {
            shading.to_vec()
        };
        Expect::SmoothStandard {
            equivalent: page(&env, &res, &shading, objects, true),
            twin,
            blank,
        }
    } else {
        Expect::Smooth { twin, blank }
    };
    Case {
        name,
        pdf,
        ppis: PPIS.to_vec(),
        expect,
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    }
}

fn plain(name: String, pdf: Vec<u8>, expect: Expect, draft: bool) -> Case {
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

/// A type 4 function with two inputs → CMYK (object 6).
pub(crate) fn ps2(program: &str) -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    )
}

/// The F programs: (x, y) → CMYK.
const PS2: [&str; 6] = [
    "{ 2 copy mul 3 1 roll pop 0 0 }",
    "{ 360 mul sin 1 add 2 div exch 360 mul cos 1 add 2 div 0 0 }",
    "{ add 2 div 0 exch 0 0 }",
    "{ dup mul exch dup mul add 2 div 0 0 0 }",
    "{ 2 copy gt { pop } { exch pop } ifelse 0 0 0 }",
    "{ exch 0.5 sub abs 2 mul exch 0.5 sub abs 2 mul 0 0 }",
];
/// The constant function of a type 1 twin.
pub(crate) const CONST2: &str = "{ pop pop 0.6 0 0 0 }";

/// A clip `re W n` with a random box.
pub(crate) fn clip(rng: &mut Rng) -> String {
    format!(
        "{} {} {} {} re W n",
        n(rng.range(5.0, 30.0)),
        n(rng.range(5.0, 30.0)),
        n(rng.range(40.0, 70.0)),
        n(rng.range(40.0, 70.0))
    )
}

/// F: type 1 (20): `Matrix` with rotation and scaling, `Domain`, a clip, type 4 functions; every
/// fifth is a table function with two inputs (kind F1).
///
fn f() -> Vec<Case> {
    let mut rng = Rng(SEED_F);
    let mut out = Vec::new();
    for i in 0..20 {
        let s = rng.range(40.0, 90.0);
        let a = rng.range(0.0, 6.28);
        let (sin, cos) = (a.sin(), a.cos());
        let (cx, cy) = (rng.range(40.0, 60.0), rng.range(40.0, 60.0));
        let m = [
            s * cos,
            s * sin,
            -s * sin,
            s * cos,
            cx - 0.5 * s * cos + 0.5 * s * sin,
            cy - 0.5 * s * sin - 0.5 * s * cos,
        ];
        let matrix: Vec<String> = m.iter().map(|v| n(*v)).collect();
        let domain = if rng.chance(0.4) {
            format!(
                "{} {} {} {}",
                n(rng.range(0.0, 0.4)),
                n(rng.range(0.6, 1.0)),
                n(rng.range(0.0, 0.4)),
                n(rng.range(0.6, 1.0))
            )
        } else {
            "0 1 0 1".into()
        };
        let env = if rng.chance(0.3) {
            clip(&mut rng)
        } else {
            String::new()
        };
        let shading = format!(
            "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [{domain}] /Matrix [{}] \
             /Function 6 0 R >>",
            matrix.join(" ")
        )
        .into_bytes();
        let name = format!("ф-{i:03}");
        if i % 5 == 4 {
            let (w, h) = (2 + rng.pick(3), 2 + rng.pick(3));
            let data: Vec<u8> = (0..w * h * 4)
                .map(|k| {
                    if k % 4 < 2 {
                        (rng.next() % 256) as u8
                    } else {
                        0
                    }
                })
                .collect();
            let table = stream(
                &format!(
                    "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] \
                     /Size [{w} {h}] /BitsPerSample 8"
                ),
                &data,
            );
            // Kind F1: 'smooth colour', like the other type 1.
            out.push(smooth(
                name,
                (&env, ""),
                (&shading, std::slice::from_ref(&table)),
                (&shading, &[ps2(CONST2)]),
            ));
            continue;
        }
        let program = PS2[rng.pick(PS2.len())];
        out.push(smooth(
            name,
            (&env, ""),
            (&shading, &[ps2(program)]),
            (&shading, &[ps2(CONST2)]),
        ));
    }
    out
}

/// Mesh colours.
pub(crate) enum Colors {
    /// Direct, `k` components in [0, 1].
    Direct(usize),
    /// A function of one argument; `t` in `Decode` `(d0, d1)`.
    Function(f64, f64),
    /// Indexed: indices 0…`hival`.
    Indexed(u32),
}

impl Colors {
    fn sample(&self, rng: &mut Rng) -> Vec<f64> {
        match *self {
            Colors::Direct(k) => (0..k).map(|_| rng.range(0.0, 1.0)).collect(),
            Colors::Function(d0, d1) => vec![rng.range(d0, d1)],
            Colors::Indexed(hival) => vec![rng.pick(hival as usize + 1) as f64],
        }
    }
}

/// A random point: usually on the page, sometimes beyond its edge.
fn point(rng: &mut Rng, wide: bool) -> (f64, f64) {
    let (a, b) = if wide { (-15.0, 115.0) } else { (5.0, 95.0) };
    (rng.range(a, b), rng.range(a, b))
}

/// The records of a mesh of type `kind` (4–7) with the colours `colors`.
pub(crate) fn records(rng: &mut Rng, kind: u8, colors: &Colors) -> Vec<Record> {
    let wide = rng.chance(0.15);
    let mut out = Vec::new();
    match kind {
        4 => {
            let count = 1 + rng.pick(5);
            for t in 0..count {
                if t == 0 || rng.chance(0.5) {
                    for _ in 0..3 {
                        out.push(Record {
                            flag: Some(0),
                            points: vec![point(rng, wide)],
                            colors: vec![colors.sample(rng)],
                        });
                    }
                } else {
                    out.push(Record {
                        flag: Some(1 + rng.pick(2) as u64),
                        points: vec![point(rng, wide)],
                        colors: vec![colors.sample(rng)],
                    });
                }
            }
        }
        5 => {
            let (cols, rows) = (2 + rng.pick(3), 2 + rng.pick(3));
            let jitter = if rng.chance(0.3) { 40.0 } else { 8.0 };
            for j in 0..rows {
                let mut points = Vec::new();
                let mut cs = Vec::new();
                for i in 0..cols {
                    let x = 10.0 + 80.0 * i as f64 / (cols - 1) as f64;
                    let y = 10.0 + 80.0 * j as f64 / (rows - 1) as f64;
                    points.push((
                        x + rng.range(-jitter, jitter),
                        y + rng.range(-jitter, jitter),
                    ));
                    cs.push(colors.sample(rng));
                }
                out.push(Record {
                    flag: None,
                    points,
                    colors: cs,
                });
            }
        }
        _ => {
            let count = 1 + rng.pick(3);
            for p in 0..count {
                // A folded patch: a large spread of the control points (§6.6 item 6, §12.2).
                let jitter = if rng.chance(0.35) { 45.0 } else { 6.0 };
                let (x0, y0) = (rng.range(5.0, 45.0), rng.range(5.0, 45.0));
                let (x1, y1) = (rng.range(55.0, 95.0), rng.range(55.0, 95.0));
                let mut pts = rect_points(x0, y0, x1, y1);
                if kind == 7 {
                    pts.extend(rect_inner(x0, y0, x1, y1));
                }
                for (k, q) in pts.iter_mut().enumerate() {
                    // The corners (0, 3, 6, 9) have a small spread, the others their own.
                    let d = if k < 12 && k % 3 == 0 { 4.0 } else { jitter };
                    q.0 += rng.range(-d, d);
                    q.1 += rng.range(-d, d);
                }
                let flag = if p == 0 { 0 } else { rng.pick(4) as u64 };
                let (points, ncol) = if flag == 0 {
                    (pts, 4)
                } else {
                    // Continuation: 4 points of the shared edge are from the previous patch.
                    (pts.into_iter().skip(4).collect(), 2)
                };
                out.push(Record {
                    flag: Some(flag),
                    points,
                    colors: (0..ncol).map(|_| colors.sample(rng)).collect(),
                });
            }
        }
    }
    out
}

const BPC: [u32; 8] = [1, 2, 4, 8, 12, 16, 24, 32];
const BPCM: [u32; 6] = [1, 2, 4, 8, 12, 16];
const BPF: [u32; 3] = [2, 4, 8];

/// The functions of one argument of the meshes (object 6): t → CMYK.
fn function1(rng: &mut Rng) -> Vec<u8> {
    if rng.chance(0.5) {
        let c0: Vec<String> = (0..4).map(|_| n(rng.range(0.0, 1.0))).collect();
        let c1: Vec<String> = (0..4).map(|_| n(rng.range(0.0, 1.0))).collect();
        let e = [0.5, 1.0, 2.0][rng.pick(3)];
        format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {} >>",
            c0.join(" "),
            c1.join(" "),
            n(e)
        )
        .into_bytes()
    } else {
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ dup 360 mul sin 1 add 2 div exch dup mul 0 exch 0 }",
        )
    }
}

/// S: meshes 4–7 (60, 15 per type): random vertices, direct colours, a function, Indexed, folded
/// and overlapped patches, bits 1…32.
fn s() -> Vec<Case> {
    let mut rng = Rng(SEED_S);
    let mut out = Vec::new();
    for i in 0..60 {
        let kind = 4 + (i % 4) as u8;
        let bpc = BPC[rng.pick(BPC.len())];
        let bpf = BPF[rng.pick(BPF.len())];
        let mode = rng.pick(4);
        let mut objects = Vec::new();
        let (mesh, colors) = match mode {
            0 | 1 => {
                let bpcm = BPCM[rng.pick(BPCM.len())];
                (
                    Mesh {
                        bpcm,
                        ..Mesh::cmyk(kind)
                    },
                    Colors::Direct(4),
                )
            }
            2 => {
                objects.push(function1(&mut rng));
                // `t` outside the domain of the function is clamped (§11.2).
                let d1 = if rng.chance(0.2) { 1.5 } else { 1.0 };
                let bpcm = BPCM[2 + rng.pick(BPCM.len() - 2)];
                let mut m = Mesh::with_function(kind, "6 0 R");
                m.bpcm = bpcm;
                m.cdec = vec![(0.0, d1)];
                (m, Colors::Function(0.0, d1))
            }
            _ => {
                let bpcm = [2u32, 4, 8][rng.pick(3)];
                let hival = 1 + rng.pick(((1usize << bpcm) - 1).min(5)) as u32;
                let table: String = (0..=hival)
                    .map(|_| {
                        (0..4)
                            .map(|_| format!("{:02X}", rng.next() % 256))
                            .collect::<String>()
                    })
                    .collect();
                let top = ((1u64 << bpcm) - 1) as f64;
                (
                    Mesh {
                        space: format!("[/Indexed /DeviceCMYK {hival} <{table}>]"),
                        bpcm,
                        cdec: vec![(0.0, top)],
                        ..Mesh::cmyk(kind)
                    },
                    Colors::Indexed(hival),
                )
            }
        };
        let records = records(&mut rng, kind, &colors);
        let per_row = records.first().map_or(2, |r| r.points.len());
        let mesh = Mesh {
            bpc,
            bpf,
            xy: XY,
            extra: if kind == 5 {
                format!(" /VerticesPerRow {per_row}")
            } else {
                String::new()
            },
            ..mesh
        };
        let env = if rng.chance(0.25) {
            clip(&mut rng)
        } else {
            String::new()
        };
        let shading = mesh.stream(&records);
        let twin = twin(&mesh, &records);
        out.push(smooth(
            format!("с-{i:03}"),
            (&env, ""),
            (&shading, &objects),
            (&twin, &[]),
        ));
    }
    out
}

/// Ts: colour spaces on types 4 and 6 (12): Separation, DeviceN 2–5, Gray, RGB, ICCBased RGB and
/// CMYK, Lab (the R11 branch (a)); every third has `OP`/`OPM 1`.
fn c() -> Vec<Case> {
    let mut rng = Rng(SEED_C);
    let mut out = Vec::new();
    for i in 0..12 {
        let kind = if i % 2 == 0 { 4 } else { 6 };
        let variant = i % 9;
        let mut objects: Vec<Vec<u8>> = Vec::new();
        let mut expect_lab = false;
        let (space, k) = match variant {
            0 => (
                format!(
                    "[/Separation /Spot{i} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 .5 1 0] /N 1 >>]"
                ),
                1,
            ),
            1..=4 => {
                let k = variant + 1;
                let names: Vec<String> = (0..k).map(|j| format!("/Ink{i}x{j}")).collect();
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
                (
                    format!("[/DeviceN [{}] /DeviceCMYK 6 0 R]", names.join(" ")),
                    k,
                )
            }
            5 => ("/DeviceGray".into(), 1),
            6 => ("/DeviceRGB".into(), 3),
            7 => {
                objects.push(stream("/N 3", SRGB));
                ("[/ICCBased 6 0 R]".into(), 3)
            }
            _ => {
                if i % 2 == 0 {
                    objects.push(stream("/N 4", ISOCOATED));
                    ("[/ICCBased 6 0 R]".into(), 4)
                } else {
                    expect_lab = true;
                    ("[/Lab << /WhitePoint [0.9505 1 1.089] >>]".into(), 3)
                }
            }
        };
        let mesh = Mesh {
            space,
            cdec: if expect_lab {
                vec![(0.0, 100.0), (-100.0, 100.0), (-100.0, 100.0)]
            } else {
                vec![(0.0, 1.0); k]
            },
            xy: XY,
            ..Mesh::cmyk(kind)
        };
        let mut recs = records(&mut rng, kind, &Colors::Direct(k));
        if expect_lab {
            for r in &mut recs {
                for c in &mut r.colors {
                    *c = vec![c[0] * 100.0, c[1] * 200.0 - 100.0, c[2] * 200.0 - 100.0];
                }
            }
        }
        let (env, res) = if i % 3 == 0 {
            (
                "/GS0 gs 0 0 0 0.3 k 0 0 100 100 re f",
                " /ExtGState << /GS0 << /op true /OP true /OPM 1 >> >>",
            )
        } else {
            ("", "")
        };
        let shading = mesh.stream(&recs);
        let name = format!("цс-{i:03}");
        let twin = twin(&mesh, &recs);
        out.push(smooth(name, (env, res), (&shading, &objects), (&twin, &[])));
    }
    out
}

/// A type 4 CMYK triangle by C (flags 0).
fn tri_c(points: [(f64, f64); 3], c: [f64; 3]) -> Vec<Record> {
    points
        .iter()
        .zip(c)
        .map(|(&p, c)| Record {
            flag: Some(0),
            points: vec![p],
            colors: vec![vec![c, 0.0, 0.0, 0.0]],
        })
        .collect()
}

const TRI: [(f64, f64); 3] = [(10.0, 10.0), (90.0, 15.0), (50.0, 90.0)];

/// A type 6 CMYK patch of a rectangle.
fn patch(flag: u64, x0: f64, y0: f64, x1: f64, y1: f64) -> Record {
    let pts = rect_points(x0, y0, x1, y1);
    let (points, ncol) = if flag == 0 {
        (pts, 4)
    } else {
        (pts.into_iter().skip(4).collect(), 2)
    };
    Record {
        flag: Some(flag),
        points,
        colors: (0..ncol)
            .map(|k| vec![0.2 + 0.2 * k as f64, 0.5, 0.0, 0.0])
            .collect(),
    }
}

/// Type 4 with a function: the colour of a vertex is `t` (C of the triangle).
fn tri_t(c: [f64; 3]) -> Vec<Record> {
    tri_c(TRI, c)
        .into_iter()
        .map(|mut r| {
            let t = r
                .colors
                .first()
                .and_then(|c| c.first())
                .copied()
                .unwrap_or(0.0);
            r.colors = vec![vec![t]];
            r
        })
        .collect()
}

//
//
fn o() -> Vec<Case> {
    let refuse = || Expect::NotReady("gs-repair");
    let cmyk4 = Mesh {
        xy: XY,
        ..Mesh::cmyk(4)
    };
    let tri = tri_c(TRI, [0.2, 0.6, 0.9]);
    let one = |shading: Vec<u8>, objects: &[Vec<u8>]| page("", "", &shading, objects, true);
    // (pdf, expectation, 'draft' with gs).
    let mut list: Vec<(Vec<u8>, Expect, bool)> = Vec::new();
    // Parse errors give 'error executing PDF token', nothing (Zh1, Zh23–Zh26, Zh28): 'draft' = gs
    // (empty).
    for m in [
        Mesh {
            bpf: 1,
            ..cmyk4.clone()
        },
        Mesh {
            bpc: 3,
            ..cmyk4.clone()
        },
        Mesh {
            bpcm: 3,
            ..cmyk4.clone()
        },
        Mesh {
            bpcm: 32,
            ..cmyk4.clone()
        },
        Mesh {
            bpf: 16,
            ..cmyk4.clone()
        },
    ] {
        list.push((one(m.stream(&tri), &[]), refuse(), true));
    }
    let m5 = Mesh {
        xy: XY,
        extra: " /VerticesPerRow 1".into(),
        ..Mesh::cmyk(5)
    };
    let r5: Vec<Record> = TRI
        .iter()
        .map(|&p| Record {
            flag: None,
            points: vec![p],
            colors: vec![vec![0.5, 0.0, 0.0, 0.0]],
        })
        .collect();
    list.push((one(m5.stream(&r5), &[]), refuse(), true));
    let full = cmyk4.stream(&tri);
    let longer = replace(&full, "0 1 0 1 0 1 0 1]", "0 1 0 1 0 1 0 1 0 1]");
    list.push((one(longer, &[]), refuse(), true));
    // 'error in shading', what was drawn before the error stays (Zh16, Zh19, Zh21): the 'draft'
    // draws up to the break, there is no byte-for-byte comparison of the mesh, so none without it;
    // the type 4 ones by 'smooth colour'; the first type 6 patch with flag 1 (Zh20) is empty,
    // 'draft' = gs.
    let first = || Expect::Smooth {
        twin: one(twin(&cmyk4, &tri), &[]),
        blank: page("", "", &full, &[], false),
    };
    let mut r = tri.clone();
    r.extend(tri_c(TRI, [0.5, 0.5, 0.5]).into_iter().take(2));
    list.push((one(cmyk4.stream(&r), &[]), first(), false));
    let mut r = tri.clone();
    r.push(Record {
        flag: Some(3),
        points: vec![(20.0, 80.0)],
        colors: vec![vec![0.4, 0.0, 0.0, 0.0]],
    });
    list.push((one(cmyk4.stream(&r), &[]), first(), false));
    let m6 = Mesh {
        xy: XY,
        ..Mesh::cmyk(6)
    };
    list.push((
        one(m6.stream(&[patch(1, 10.0, 10.0, 90.0, 90.0)]), &[]),
        refuse(),
        true,
    ));
    let two = m6.stream(&[
        patch(0, 10.0, 10.0, 50.0, 90.0),
        patch(0, 50.0, 10.0, 90.0, 90.0),
    ]);
    // The whole first patch is drawn, the cut one is not: by 'smooth colour'.
    let whole = Expect::Smooth {
        twin: one(twin(&m6, &[patch(0, 10.0, 10.0, 50.0, 90.0)]), &[]),
        blank: page("", "", &two, &[], false),
    };
    list.push((one(cut_stream(&two, 0.75), &[]), whole, false));
    // Type 1: no `Function` (Zh11), the function's `Domain` is narrower than the shading's `Domain`
    // (Zh15), a function with one input; a function with 2 outputs on CMYK (Zh29–Zh32): parse
    // errors, 'draft' = gs (empty).
    let t1 = |extra: &str| {
        format!("<< /ShadingType 1 /ColorSpace /DeviceCMYK /Matrix [80 0 0 80 10 10]{extra} >>")
            .into_bytes()
    };
    list.push((one(t1(""), &[]), refuse(), true));
    list.push((
        one(t1(" /Domain [0 2 0 1] /Function 6 0 R"), &[ps2(PS2[0])]),
        refuse(),
        true,
    ));
    list.push((
        one(
            t1(" /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>"),
            &[],
        ),
        refuse(),
        true,
    ));
    // A mesh on `/ColorSpace /Pattern` (Zh22): Table 77 excludes it; gs paints nothing, the
    // operator takes only its object: matched with gs, blank.
    let pattern = Mesh {
        space: "/Pattern".into(),
        ..cmyk4.clone()
    };
    list.push((one(pattern.stream(&tri), &[]), Expect::Match, true));
    let two_out = Mesh {
        xy: XY,
        ..Mesh::with_function(
            4,
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [1 1] /N 1 >>",
        )
    };
    list.push((
        one(two_out.stream(&tri_t([0.1, 0.5, 0.9])), &[]),
        refuse(),
        true,
    ));
    // Silently (M18): an empty stream gives nothing. A mesh with a function and a `Decode` without
    // a `t` pair is drawn with `t` = 0 (`pdf.content`): C0 is not white, a blank page is no match.
    //
    list.push((one(cmyk4.stream(&[]), &[]), Expect::Match, false));
    let mf = Mesh {
        xy: XY,
        ..Mesh::with_function(4, "6 0 R")
    };
    let without_t = replace(&mf.stream(&tri_t([0.1, 0.5, 0.9])), "100 0 1]", "100]");
    list.push((
        one(
            without_t,
            &[b"<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0 0] /N 1 >>".to_vec()],
        ),
        Expect::Match,
        false,
    ));
    // Type 5: an incomplete last row gives 'error in shading', the full rows are drawn and the
    // vertices read, up to the first missing one, which is that of the row above (smooth colour:
    // gs itself draws the completed lattice up to 2 levels apart); data shorter than a row: the
    // same, empty; one row: silently empty.
    //
    let m5 = Mesh {
        xy: XY,
        extra: " /VerticesPerRow 3".into(),
        ..Mesh::cmyk(5)
    };
    let row = |y: f64, count: usize| Record {
        flag: None,
        points: (0..count).map(|i| (10.0 + 40.0 * i as f64, y)).collect(),
        colors: (0..count)
            .map(|i| vec![0.2 + 0.3 * i as f64, 0.4, 0.0, 0.0])
            .collect(),
    };
    let lattice = vec![row(10.0, 3), row(50.0, 3), row(90.0, 3), row(95.0, 2)];
    let cut = Expect::Smooth {
        twin: one(twin(&m5, &lattice), &[]),
        blank: page("", "", &m5.stream(&lattice), &[], false),
    };
    list.push((one(m5.stream(&lattice), &[]), cut, false));
    list.push((one(m5.stream(&[row(10.0, 2)]), &[]), refuse(), true));
    list.push((one(m5.stream(&[row(10.0, 3)]), &[]), Expect::Match, false));
    // Indexed: with a `Function`, a parse error, empty (ISO 32000-2 §8.7.4.4 'shall not': not
    // drawn); an index outside the table gives 'error in shading': in the first triangle empty,
    // in the second the first one is drawn.
    //
    let indexed = Mesh {
        space: "[/Indexed /DeviceCMYK 2 <00000000 FF000000 00FF0000>]".into(),
        bpcm: 8,
        cdec: vec![(0.0, 255.0)],
        xy: XY,
        ..Mesh::cmyk(4)
    };
    let with_fn = Mesh {
        function: "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>".into(),
        cdec: vec![(0.0, 1.0)],
        bpcm: 16,
        ..indexed.clone()
    };
    list.push((
        one(with_fn.stream(&tri_t([0.1, 0.5, 0.9])), &[]),
        Expect::Match,
        true,
    ));
    let idx = |points: [(f64, f64); 3], ids: [f64; 3]| -> Vec<Record> {
        points
            .iter()
            .zip(ids)
            .map(|(&p, i)| Record {
                flag: Some(0),
                points: vec![p],
                colors: vec![vec![i]],
            })
            .collect()
    };
    list.push((
        one(indexed.stream(&idx(TRI, [0.0, 5.0, 2.0])), &[]),
        refuse(),
        true,
    ));
    let mut second = idx(TRI, [0.0, 1.0, 2.0]);
    second.extend(idx(
        [(10.0, 90.0), (90.0, 90.0), (50.0, 50.0)],
        [0.0, 5.0, 1.0],
    ));
    list.push((one(indexed.stream(&second), &[]), refuse(), false));
    // A first flag of type 4 ≠ 0 is always a refusal (F1–F4: not reproducible in gs).
    let mut r = tri.clone();
    if let Some(first) = r.first_mut() {
        first.flag = Some(1);
    }
    list.push((one(cmyk4.stream(&r), &[]), refuse(), false));
    let mut out: Vec<Case> = list
        .into_iter()
        .enumerate()
        .map(|(i, (pdf, expect, draft))| plain(format!("ос-{i:03}"), pdf, expect, draft))
        .collect();
    // 'Smooth colour' with a twin: `BitsPerCoordinate 1` (M19); a `Decode` shorter by a pair: the
    // component without a pair is 0 (M35, Z2).
    let m1 = Mesh {
        bpc: 1,
        ..cmyk4.clone()
    };
    let r1 = tri_c([(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)], [0.3, 0.6, 0.9]);
    let k = out.len();
    out.push(smooth(
        format!("ос-{k:03}"),
        ("", ""),
        (&m1.stream(&r1), &[]),
        (&twin(&m1, &r1), &[]),
    ));
    let shorter = replace(&full, "0 1 0 1 0 1 0 1]", "0 1 0 1 0 1]");
    let k = out.len();
    out.push(smooth(
        format!("ос-{k:03}"),
        ("", ""),
        (&shorter, &[]),
        (&twin(&cmyk4, &tri), &[]),
    ));
    out
}

/// The stream `obj` (the `stream` kind from `common`) with the data cut to the fraction `keep`.
fn cut_stream(obj: &[u8], keep: f64) -> Vec<u8> {
    let start = find(obj, b"stream\n").map(|p| p + 7);
    let end = find(obj, b"\nendstream");
    let dict_end = find(obj, b" /Length");
    let (Some(start), Some(end), Some(dict_end)) = (start, end, dict_end) else {
        return obj.to_vec();
    };
    let data = obj.get(start..end).unwrap_or_default();
    let kept = data
        .get(..(data.len() as f64 * keep) as usize)
        .unwrap_or_default();
    let dict = String::from_utf8_lossy(obj.get(3..dict_end).unwrap_or_default()).into_owned();
    stream(&dict, kept)
}

/// The first occurrence of `old` in the dictionary of the stream `obj` → `new` (the data byte for
/// byte).
fn replace(obj: &[u8], old: &str, new: &str) -> Vec<u8> {
    let Some(at) = find(obj, old.as_bytes()) else {
        return obj.to_vec();
    };
    let mut out = obj.get(..at).unwrap_or_default().to_vec();
    out.extend_from_slice(new.as_bytes());
    out.extend_from_slice(obj.get(at + old.len()..).unwrap_or_default());
    out
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// All families of part 3.
pub fn all() -> Vec<Case> {
    let mut out = f();
    out.extend(s());
    out.extend(o());
    out.extend(c());
    out
}
