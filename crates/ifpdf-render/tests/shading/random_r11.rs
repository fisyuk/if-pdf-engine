//! F1, Lab within the encoding, Lab and ICC wider, ICC on Lab, types 4 and 5 with a function output
//! outside the space, Ts9 on meshes. The seeds, ranges and the number of cases are fixed by this
//! file before the first comparison with gs; pages of 100 × 100 pt, resolutions 72, 150, 300, 600
//! ppi. The numbers are in decimal notation.
//!
// The angle range is the literal 6.28, as in `mesh_families.rs`.
#![allow(clippy::approx_constant)]

use crate::cases::{Case, Expect, WHOLE, sh_page, t2, t3};
use crate::common::{ISOCOATED, SRGB, stream};
use crate::families::{Rng, n};
use crate::mesh_families::{CONST2, Colors, clip, fine, page, ps2, records, smooth};
use crate::meshes::{Mesh, Record, num, twin};

const SEED_F1: u64 = 0x5128_0011;
const SEED_LAB: u64 = 0x5128_0012;
const SEED_LAB_WIDE: u64 = 0x5128_0013;
const SEED_ICC_WIDE: u64 = 0x5128_0014;
const SEED_ICC_LAB: u64 = 0x5128_0015;
const SEED_T45: u64 = 0x5128_0016;
const SEED_C9_MESH: u64 = 0x5128_0017;

const MB: &str = "0 0 100 100";
const PPIS: [u32; 4] = [72, 150, 300, 600];
const EXTENDS: [&str; 4] = ["false false", "true false", "false true", "true true"];
/// The mesh coordinates: the whole page.
const XY: (f64, f64) = (0.0, 100.0);

fn case(name: String, pdf: Vec<u8>, expect: Expect, warning: Option<&'static str>) -> Case {
    Case {
        name: format!("р11-{name}"),
        pdf,
        ppis: PPIS.to_vec(),
        expect,
        warning,
        built: None,
        sixteen: None,
        draft: false,
    }
}

/// A 'smooth colour' case with the name `r11-…`.
fn smooth_case(
    name: String,
    env: &str,
    (shading, objects): (&[u8], &[Vec<u8>]),
    (twin, twin_objects): (&[u8], &[Vec<u8>]),
) -> Case {
    smooth(
        format!("р11-{name}"),
        (env, ""),
        (shading, objects),
        (twin, twin_objects),
    )
}

/// The environment of types 2, 3: sometimes `/SM` from `/ExtGState`, sometimes a clip.
fn env23(rng: &mut Rng) -> (String, String) {
    let mut env = String::new();
    let mut res = String::new();
    if rng.chance(0.3) {
        env.push_str("/S1 gs ");
        res = format!(
            " /ExtGState << /S1 << /SM {} >> >>",
            n(rng.range(0.005, 0.2))
        );
    }
    if rng.chance(0.25) {
        env.push_str(&clip(rng));
    }
    (env.trim_end().to_string(), res)
}

/// The geometry of an axial or radial: (type, coordinates).
fn geometry(rng: &mut Rng, radial: bool) -> String {
    if radial {
        let (x0, y0) = (rng.range(20.0, 80.0), rng.range(20.0, 80.0));
        let r0 = rng.range(0.0, 15.0);
        let (x1, y1) = (x0 + rng.range(-10.0, 10.0), y0 + rng.range(-10.0, 10.0));
        let r1 = r0 + rng.range(20.0, 60.0);
        format!(
            "{} {} {} {} {} {}",
            n(x0),
            n(y0),
            n(r0),
            n(x1),
            n(y1),
            n(r1)
        )
    } else {
        let c: Vec<String> = (0..4).map(|_| n(rng.range(-20.0, 120.0))).collect();
        c.join(" ")
    }
}

fn shading23(radial: bool, space: &str, coords: &str, ext: &str, function: &str) -> String {
    if radial {
        t3(space, coords, ext, function, "")
    } else {
        t2(space, coords, ext, function, "")
    }
}

/// A type 2 function `c0 → c1` (with `range`, with its own `/Range`).
fn f2(c0: &[f64], c1: &[f64], range: Option<&[(f64, f64)]>) -> String {
    let join = |v: &[f64]| v.iter().map(|x| n(*x)).collect::<Vec<_>>().join(" ");
    let range = range.map_or(String::new(), |r| {
        let r: Vec<String> = r.iter().flat_map(|&(a, b)| [num(a), num(b)]).collect();
        format!(" /Range [{}]", r.join(" "))
    });
    format!(
        "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1{range} >>",
        join(c0),
        join(c1)
    )
}

/// Stitched from two type 2 functions through the middle `mid`; `range` is on each subfunction.
fn f3(c0: &[f64], mid: &[f64], c1: &[f64], bound: f64, range: Option<&[(f64, f64)]>) -> String {
    format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions [{} {}] /Bounds [{}] /Encode [0 1 0 1] >>",
        f2(c0, mid, range),
        f2(mid, c1, range),
        n(bound)
    )
}

/// The function of the original and of the twin: type 2 or stitched (30 %) by the values `pick`.
fn function_pair(
    rng: &mut Rng,
    k: usize,
    pick: &mut dyn FnMut(&mut Rng, usize) -> f64,
    range: &[(f64, f64)],
) -> (String, String) {
    let c0: Vec<f64> = (0..k).map(|j| pick(rng, j)).collect();
    let c1: Vec<f64> = (0..k).map(|j| pick(rng, j)).collect();
    if rng.chance(0.3) {
        let mid: Vec<f64> = (0..k).map(|j| pick(rng, j)).collect();
        let bound = rng.range(0.2, 0.8);
        (
            f3(&c0, &mid, &c1, bound, None),
            f3(&c0, &mid, &c1, bound, Some(range)),
        )
    } else {
        (f2(&c0, &c1, None), f2(&c0, &c1, Some(range)))
    }
}

// ---------- F1 ----------

/// The samples of one output on a grid `w × h`: a random walk along x (mostly monotonic) with rare
/// outliers, a shift along y.
fn walk(rng: &mut Rng, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    let step = rng.range(-40.0, 40.0);
    let shift = rng.range(-60.0, 60.0);
    let start = rng.range(0.0, 255.0);
    for y in 0..h {
        for x in 0..w {
            let mut v = start + step * x as f64 + shift * y as f64;
            if rng.chance(0.15) {
                v += rng.range(-120.0, 120.0);
            }
            out[y * w + x] = v.clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// F1: type 1, a table function with two inputs `Order 1` (one for 4 outputs or an array of 4 with
/// one output each), `Size` 2…8 per input, `Matrix` with rotation, `Domain`, `/SM`, a clip. The
/// 'smooth colour' class.
fn f1() -> Vec<Case> {
    let mut rng = Rng(SEED_F1);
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
        let mut env = String::new();
        let mut res = String::new();
        // The page `/SM` above 0.02: the gs reference at `/SM 0`, with the twin and the blank at
        // `/SM 0` too.
        let mut exact = None;
        if rng.chance(0.5) {
            env.push_str("/S1 gs ");
            let sm = n(rng.range(0.005, 0.1));
            res = format!(" /ExtGState << /S1 << /SM {sm} >> >>");
            if sm.parse::<f64>().is_ok_and(|v| v > 0.02) {
                exact = Some(" /ExtGState << /S1 << /SM 0 >> >>".to_string());
            }
        }
        if rng.chance(0.25) {
            env.push_str(&clip(&mut rng));
        }
        let env = env.trim_end().to_string();
        let many = i % 3 == 2;
        let mut objects = Vec::new();
        let function = if many {
            for _ in 0..4 {
                let (w, h) = (2 + rng.pick(7), 2 + rng.pick(7));
                let data = walk(&mut rng, w, h);
                objects.push(stream(
                    &format!(
                        "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [{w} {h}] \
                         /BitsPerSample 8"
                    ),
                    &data,
                ));
            }
            "[6 0 R 7 0 R 8 0 R 9 0 R]".to_string()
        } else {
            let (w, h) = (2 + rng.pick(7), 2 + rng.pick(7));
            let outs: Vec<Vec<u8>> = (0..4)
                .map(|j| {
                    if j < 2 {
                        walk(&mut rng, w, h)
                    } else {
                        vec![0; w * h]
                    }
                })
                .collect();
            let data: Vec<u8> = (0..w * h)
                .flat_map(|p| [outs[0][p], outs[1][p], outs[2][p], outs[3][p]])
                .collect();
            objects.push(stream(
                &format!(
                    "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] \
                     /Size [{w} {h}] /BitsPerSample 8"
                ),
                &data,
            ));
            "6 0 R".to_string()
        };
        let shading = format!(
            "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [{domain}] /Matrix [{}] \
             /Function {function} >>",
            matrix.join(" ")
        )
        .into_bytes();
        let twin = format!(
            "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [{domain}] /Matrix [{}] \
             /Function 6 0 R >>",
            matrix.join(" ")
        )
        .into_bytes();
        let expect = match exact {
            Some(exact) => Expect::SmoothStandard {
                equivalent: page(&env, &exact, &shading, &objects, true),
                twin: page(&env, &exact, &twin, &[ps2(CONST2)], true),
                blank: page(&env, &exact, &shading, &objects, false),
            },
            None => Expect::Smooth {
                twin: page(&env, &res, &twin, &[ps2(CONST2)], true),
                blank: page(&env, &res, &shading, &objects, false),
            },
        };
        out.push(Case {
            name: format!("р11-ф1-{i:03}"),
            pdf: page(&env, &res, &shading, &objects, true),
            ppis: PPIS.to_vec(),
            expect,
            warning: None,
            built: None,
            sixteen: None,
            draft: false,
        });
    }
    out
}

// ---------- Lab ----------

/// The Lab space: a D65 or D50 white point, `Range` of a and b.
fn lab_space(rng: &mut Rng, ab: Option<(f64, f64, f64, f64)>) -> String {
    let white = if rng.chance(0.5) {
        "0.9505 1 1.089"
    } else {
        "0.9642 1 0.8249"
    };
    match ab {
        None => format!("[/Lab << /WhitePoint [{white}] >>]"),
        Some((a0, a1, b0, b1)) => format!(
            "[/Lab << /WhitePoint [{white}] /Range [{} {} {} {}] >>]",
            num(a0),
            num(a1),
            num(b0),
            num(b1)
        ),
    }
}

/// A mesh 4 or 6 with direct colours of three components by `Decode` `cdec` on integer codes of
/// `bpcm` bits.
fn lab_mesh(
    rng: &mut Rng,
    kind: u8,
    space: &str,
    cdec: Vec<(f64, f64)>,
    bpcm: u32,
) -> (Mesh, Vec<Record>) {
    let mesh = Mesh {
        kind,
        space: space.into(),
        bpc: 16,
        bpcm,
        bpf: 8,
        cdec,
        function: String::new(),
        extra: String::new(),
        xy: XY,
    };
    let mut recs = records(rng, kind, &Colors::Direct(3));
    to_codes(&mut recs, &mesh.cdec, bpcm);
    (mesh, recs)
}

/// The colours of the records `records` from [0, 1] → the values by the mesh `Decode`, on integer
/// codes.
fn to_codes(records: &mut [Record], cdec: &[(f64, f64)], bits: u32) {
    let top = ((1u64 << bits) - 1) as f64;
    for r in records {
        for color in &mut r.colors {
            for (c, &(d0, d1)) in color.iter_mut().zip(cdec) {
                let k = (*c * top).round();
                *c = d0 + k * (d1 - d0) / top;
            }
        }
    }
}

/// Lab within the encoding (R4, row 1): `Range` of a, b default or inside [−128, 127]; types 2, 3
/// are 'matched', meshes 4 and 6 are 'smooth colour'.
fn lab() -> Vec<Case> {
    let mut rng = Rng(SEED_LAB);
    let mut out = Vec::new();
    for i in 0..20 {
        let ab = if rng.chance(0.4) {
            None
        } else {
            Some((
                rng.range(-128.0, -20.0),
                rng.range(20.0, 127.0),
                rng.range(-128.0, -20.0),
                rng.range(20.0, 127.0),
            ))
        };
        let space = lab_space(&mut rng, ab);
        let (a0, a1, b0, b1) = ab.unwrap_or((-100.0, 100.0, -100.0, 100.0));
        if i % 4 == 3 {
            let kind = if i % 8 == 3 { 4 } else { 6 };
            let cdec = vec![(0.0, 100.0), (a0, a1), (b0, b1)];
            let (mesh, recs) = lab_mesh(&mut rng, kind, &space, cdec, 16);
            let shading = mesh.stream(&recs);
            let tw = twin(&mesh, &recs);
            out.push(smooth_case(
                format!("lab-{i:03}"),
                "",
                (&shading, &[]),
                (&tw, &[]),
            ));
            continue;
        }
        let range = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
        let (function, _) = function_pair(
            &mut rng,
            3,
            &mut |rng, j| {
                if j == 0 {
                    rng.range(0.0, 100.0)
                } else {
                    rng.range(-128.0, 127.0)
                }
            },
            &range,
        );
        let radial = i % 4 == 2;
        let coords = geometry(&mut rng, radial);
        let ext = EXTENDS[rng.pick(4)];
        let (env, res) = env23(&mut rng);
        let shading = shading23(radial, &space, &coords, ext, &function);
        out.push(case(
            format!("lab-{i:03}"),
            sh_page(MB, &env, &shading, vec![], &res),
            Expect::Match,
            None,
        ));
    }
    out
}

/// A value beyond the limit with probability ½: within `[lo, hi]` of the space, otherwise inside
/// the encoding `[c0, c1]`.
fn wide_value(rng: &mut Rng, (lo, hi): (f64, f64), (c0, c1): (f64, f64)) -> f64 {
    if rng.chance(0.5) {
        rng.range(lo, hi)
    } else {
        rng.range(c0, c1)
    }
}

/// Lab wider (R4, row 3): `Range` of a or b beyond [−128, 127]; type 2 functions and ones stitched
/// from them; the twin has `/Range` on the functions (a, b within [−128, 127]). Types 2, 3; plus 2
/// meshes with `Decode` of a, b [−383 382] (8 bits, step 3: −128 and 127 are the codes 85 and 170).
fn lab_wide() -> Vec<Case> {
    let mut rng = Rng(SEED_LAB_WIDE);
    let mut out = Vec::new();
    let clamp = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
    for i in 0..20 {
        let (a0, a1) = (rng.range(-300.0, -130.0), rng.range(130.0, 300.0));
        let (b0, b1) = if rng.chance(0.5) {
            (rng.range(-300.0, -130.0), rng.range(130.0, 300.0))
        } else {
            (-100.0, 100.0)
        };
        let space = lab_space(&mut rng, Some((a0, a1, b0, b1)));
        let ranges = [(0.0, 100.0), (a0, a1), (b0, b1)];
        // In every colour, a is beyond the encoding.
        let mut first = true;
        let (function, equivalent) = function_pair(
            &mut rng,
            3,
            &mut |rng, j| {
                let v = match j {
                    0 => rng.range(0.0, 100.0),
                    1 if first => {
                        first = false;
                        if rng.chance(0.5) {
                            rng.range(a0, -130.0)
                        } else {
                            rng.range(130.0, a1)
                        }
                    }
                    _ => wide_value(rng, ranges[j], (-128.0, 127.0)),
                };
                if j == 2 {
                    first = true;
                }
                v
            },
            &clamp,
        );
        let radial = i % 3 == 2;
        let coords = geometry(&mut rng, radial);
        let ext = EXTENDS[rng.pick(4)];
        let (env, res) = env23(&mut rng);
        out.push(case(
            format!("lab-шире-{i:03}"),
            sh_page(
                MB,
                &env,
                &shading23(radial, &space, &coords, ext, &function),
                vec![],
                &res,
            ),
            Expect::Standard {
                equivalent: sh_page(
                    MB,
                    &env,
                    &shading23(radial, &space, &coords, ext, &equivalent),
                    vec![],
                    &res,
                ),
                window: WHOLE,
            },
            Some("pdf.gs_limit"),
        ));
    }
    for kind in [4u8, 6] {
        let space = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-383 382 -383 382] >>]";
        let cdec = vec![(0.0, 100.0), (-383.0, 382.0), (-383.0, 382.0)];
        let (mesh, recs) = lab_mesh(&mut rng, kind, space, cdec, 8);
        let mut clamped = recs.clone();
        for r in &mut clamped {
            for color in &mut r.colors {
                for c in color.iter_mut().skip(1) {
                    *c = c.clamp(-128.0, 127.0);
                }
            }
        }
        let shading = mesh.stream(&recs);
        let equivalent = mesh.stream(&clamped);
        let tw = twin(&mesh, &recs);
        out.push(mesh_standard(
            format!("lab-шире-сетка-{kind}"),
            &shading,
            &equivalent,
            &tw,
        ));
    }
    out
}

/// A mesh 'by the standard': the own render by 'smooth colour' against the gs of the twin
/// `equivalent`, for type 4 at `/SM 0` (`FINE` of `mesh_families.rs`).
fn mesh_standard(name: String, shading: &[u8], equivalent: &[u8], tw: &[u8]) -> Case {
    let (env, res) = if name == "lab-шире-сетка-4" {
        fine("", "")
    } else {
        Default::default()
    };
    case(
        name,
        page("", "", shading, &[], true),
        Expect::SmoothStandard {
            equivalent: page(&env, &res, equivalent, &[], true),
            twin: page("", "", tw, &[], true),
            blank: page("", "", shading, &[], false),
        },
        Some("pdf.gs_limit"),
    )
}

/// ICC wider (R4, row 4): ICCBased sRGB or CMYK with `Range` wider than [0, 1]; the twin has
/// `/Range [0 1 …]` on the functions. Types 2, 3; plus 2 sRGB meshes with `Decode [0 1.9921875]` (8
/// bits, step 1/128: 1 is the code 128).
fn icc_wide() -> Vec<Case> {
    let mut rng = Rng(SEED_ICC_WIDE);
    let mut out = Vec::new();
    for i in 0..20 {
        let cmyk = i % 4 == 3;
        let k = if cmyk { 4 } else { 3 };
        let ranges: Vec<(f64, f64)> = (0..k)
            .map(|_| match rng.pick(3) {
                0 => (0.0, 2.0),
                1 => (-0.5, 1.5),
                _ => (0.0, rng.range(1.2, 3.0)),
            })
            .collect();
        let range_text: Vec<String> = ranges.iter().flat_map(|&(a, b)| [num(a), num(b)]).collect();
        let profile = stream(
            &format!("/N {k} /Range [{}]", range_text.join(" ")),
            if cmyk { ISOCOATED } else { SRGB },
        );
        let unit = vec![(0.0, 1.0); k];
        // In every colour the first component is beyond [0, 1].
        let mut first = true;
        let (function, equivalent) = function_pair(
            &mut rng,
            k,
            &mut |rng, j| {
                let (lo, hi) = ranges[j];
                let v = if j == 0 && first {
                    first = false;
                    if lo < 0.0 && rng.chance(0.5) {
                        rng.range(lo, -0.05)
                    } else {
                        rng.range(1.05, hi)
                    }
                } else {
                    wide_value(rng, (lo, hi), (0.0, 1.0))
                };
                if j == k - 1 {
                    first = true;
                }
                v
            },
            &unit,
        );
        let radial = i % 3 == 2;
        let coords = geometry(&mut rng, radial);
        let ext = EXTENDS[rng.pick(4)];
        let (env, res) = env23(&mut rng);
        let space = "[/ICCBased 6 0 R]";
        out.push(case(
            format!("icc-шире-{i:03}"),
            sh_page(
                MB,
                &env,
                &shading23(radial, space, &coords, ext, &function),
                vec![profile.clone()],
                &res,
            ),
            Expect::Standard {
                equivalent: sh_page(
                    MB,
                    &env,
                    &shading23(radial, space, &coords, ext, &equivalent),
                    vec![profile],
                    &res,
                ),
                window: WHOLE,
            },
            Some("pdf.gs_limit"),
        ));
    }
    for kind in [4u8, 6] {
        let top = 1.9921875;
        let cdec = vec![(0.0, top); 3];
        let mesh = Mesh {
            kind,
            space: "[/ICCBased 6 0 R]".into(),
            bpc: 16,
            bpcm: 8,
            bpf: 8,
            cdec: cdec.clone(),
            function: String::new(),
            extra: String::new(),
            xy: XY,
        };
        let mut recs = records(&mut rng, kind, &Colors::Direct(3));
        to_codes(&mut recs, &cdec, 8);
        let mut clamped = recs.clone();
        for r in &mut clamped {
            for color in &mut r.colors {
                for c in color.iter_mut() {
                    *c = c.min(1.0);
                }
            }
        }
        let profile = stream(&format!("/N 3 /Range [0 {top} 0 {top} 0 {top}]"), SRGB);
        let shading = mesh.stream(&recs);
        let equivalent = mesh.stream(&clamped);
        let tw = twin(&mesh, &recs);
        // At `/SM 0`, as in [`mesh_standard`].
        let (env, res) = if kind == 4 {
            fine("", "")
        } else {
            Default::default()
        };
        out.push(case(
            format!("icc-шире-сетка-{kind}"),
            page("", "", &shading, std::slice::from_ref(&profile), true),
            Expect::SmoothStandard {
                equivalent: page(
                    &env,
                    &res,
                    &equivalent,
                    std::slice::from_ref(&profile),
                    true,
                ),
                twin: page("", "", &tw, &[], true),
                blank: page("", "", &shading, &[profile], false),
            },
            Some("pdf.gs_limit"),
        ));
    }
    out
}

// ---------- ICC on Lab ----------

/// An own ICC v2 profile (by the ICC.1:2001-04 specification, not from the gs distribution):
/// class `spac`, data space and PCS `Lab `, `A2B0` and `B2A0` are identity `lut16Type` (a grid
/// of 2 nodes), `wtpt` D50.
pub fn lab_profile() -> Vec<u8> {
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let d50: Vec<u8> = [0.9642, 1.0, 0.8249].iter().flat_map(|&v| s15(v)).collect();
    let mut lut = b"mft2".to_vec();
    lut.extend([0u8; 4]);
    lut.extend([3u8, 3, 2, 0]);
    for r in 0..3 {
        for c in 0..3 {
            lut.extend(s15(if r == c { 1.0 } else { 0.0 }));
        }
    }
    lut.extend(2u16.to_be_bytes());
    lut.extend(2u16.to_be_bytes());
    let ends = |lut: &mut Vec<u8>| {
        for _ in 0..3 {
            lut.extend(0u16.to_be_bytes());
            lut.extend(65535u16.to_be_bytes());
        }
    };
    ends(&mut lut);
    for i in 0..8u32 {
        for k in [2u32, 1, 0] {
            lut.extend((65535 * ((i >> k) & 1) as u16).to_be_bytes());
        }
    }
    ends(&mut lut);
    let text = b"PDF-E Lab identity";
    let mut desc = b"desc".to_vec();
    desc.extend([0u8; 4]);
    desc.extend((text.len() as u32 + 1).to_be_bytes());
    desc.extend(text);
    desc.push(0);
    desc.extend([0u8; 4 + 4 + 2 + 1 + 67]);
    let mut cprt = b"text".to_vec();
    cprt.extend([0u8; 4]);
    cprt.extend(b"CC0\0");
    let mut wtpt = b"XYZ ".to_vec();
    wtpt.extend([0u8; 4]);
    wtpt.extend(&d50);
    let tags: [(&[u8; 4], &Vec<u8>); 5] = [
        (b"desc", &desc),
        (b"cprt", &cprt),
        (b"wtpt", &wtpt),
        (b"A2B0", &lut),
        (b"B2A0", &lut),
    ];
    let offset = 128 + 4 + 12 * tags.len();
    let mut table = Vec::new();
    let mut body = Vec::new();
    for (sig, data) in tags {
        table.extend(sig);
        table.extend(((offset + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data.iter());
        body.resize(body.len().div_ceil(4) * 4, 0);
    }
    let size = offset + body.len();
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend([0u8; 4]);
    out.extend(0x0210_0000u32.to_be_bytes());
    out.extend(b"spacLab Lab ");
    out.extend([0u8; 12]);
    out.extend(b"acsp");
    out.extend([0u8; 16 + 8 + 4]);
    out.extend(&d50);
    out.extend([0u8; 4 + 44]);
    assert_eq!(out.len(), 128);
    out.extend((tags.len() as u32).to_be_bytes());
    out.extend(table);
    out.extend(body);
    out
}

/// The `Range` of an ICC dictionary on Lab: none, as the profile, narrower, wider, [0 1 …].
const ICC_LAB_RANGES: [&str; 5] = [
    "",
    " /Range [0 100 -128 127 -128 127]",
    " /Range [0 100 -100 100 -100 100]",
    " /Range [0 100 -200 200 -200 200]",
    " /Range [0 1 0 1 0 1]",
];

/// ICC on Lab (R4, row 5): the dictionary's `Range` does not apply, clamping to [0, 100], [−128,
/// 127]. Types 2, 3 are 'matched'; type 1 and meshes 4, 6 are 'smooth colour'.
fn icc_lab() -> Vec<Case> {
    let mut rng = Rng(SEED_ICC_LAB);
    let mut out = Vec::new();
    let profile = lab_profile();
    for i in 0..20 {
        let icc = stream(
            &format!("/N 3{}", ICC_LAB_RANGES[(i + i / 5) % ICC_LAB_RANGES.len()]),
            &profile,
        );
        let space = "[/ICCBased 6 0 R]";
        let name = format!("icc-lab-{i:03}");
        match i % 5 {
            3 => {
                let kind = if i % 10 == 3 { 4 } else { 6 };
                let cdec = vec![(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
                let (mesh, recs) = lab_mesh(&mut rng, kind, space, cdec, 16);
                let shading = mesh.stream(&recs);
                let tw = twin(&mesh, &recs);
                out.push(smooth_case(name, "", (&shading, &[icc]), (&tw, &[])));
            }
            4 => {
                // Type 1: (x, y) → (L, a, b), a and b beyond ±128 at the edges.
                let program = "{ 2 copy add 50 mul 3 1 roll 320 mul 160 sub exch 320 mul 160 sub }";
                let function = stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 100 -160 160 -160 160]",
                    program.as_bytes(),
                );
                let s = rng.range(50.0, 90.0);
                let (x, y) = (rng.range(5.0, 45.0), rng.range(5.0, 45.0));
                let matrix = format!("{} 0 0 {} {} {}", n(s), n(s), n(x), n(y));
                let shading = format!(
                    "<< /ShadingType 1 /ColorSpace {space} /Matrix [{matrix}] /Function 7 0 R >>"
                )
                .into_bytes();
                let tw = format!(
                    "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Matrix [{matrix}] \
                     /Function 6 0 R >>"
                )
                .into_bytes();
                out.push(smooth_case(
                    name,
                    "",
                    (&shading, &[icc, function]),
                    (&tw, &[ps2(CONST2)]),
                ));
            }
            _ => {
                let (function, _) = function_pair(
                    &mut rng,
                    3,
                    &mut |rng, j| {
                        if j == 0 {
                            rng.range(0.0, 100.0)
                        } else {
                            rng.range(-160.0, 160.0)
                        }
                    },
                    &[(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)],
                );
                let radial = i % 5 == 2;
                let coords = geometry(&mut rng, radial);
                let ext = EXTENDS[rng.pick(4)];
                let (env, res) = env23(&mut rng);
                out.push(case(
                    name,
                    sh_page(
                        MB,
                        &env,
                        &shading23(radial, space, &coords, ext, &function),
                        vec![icc],
                        &res,
                    ),
                    Expect::Match,
                    None,
                ));
            }
        }
    }
    out
}

// ---------- types 4, 5 ----------

/// Types 4 and 5 with a function whose output is beyond the space (R4, row 6; L-r4): a type 2
/// function (sometimes an array of functions with one output each), values in [−0.5; 1.5].
fn t45() -> Vec<Case> {
    let mut rng = Rng(SEED_T45);
    let mut out = Vec::new();
    for i in 0..20 {
        let kind = if i % 2 == 0 { 4 } else { 5 };
        let (space, k) = match rng.pick(4) {
            0 => ("/DeviceGray", 1),
            1 => ("/DeviceRGB", 3),
            _ => ("/DeviceCMYK", 4),
        };
        let pick = |rng: &mut Rng| {
            if rng.chance(0.5) {
                rng.range(-0.5, 1.5)
            } else {
                rng.range(0.0, 1.0)
            }
        };
        let c0: Vec<f64> = (0..k).map(|_| pick(&mut rng)).collect();
        let mut c1: Vec<f64> = (0..k).map(|_| pick(&mut rng)).collect();
        c1[0] = if rng.chance(0.5) {
            rng.range(1.05, 1.5)
        } else {
            rng.range(-0.5, -0.05)
        };
        let many = k > 1 && rng.chance(0.3);
        // Functions; with `limit`, with `/Range [0 1 …]` (the 'by the standard' twin).
        let functions = |limit: bool| -> Vec<Vec<u8>> {
            if many {
                (0..k)
                    .map(|j| f2(&[c0[j]], &[c1[j]], limit.then_some(&[(0.0, 1.0)][..])))
                    .map(String::into_bytes)
                    .collect()
            } else {
                let unit = vec![(0.0, 1.0); k];
                vec![f2(&c0, &c1, limit.then_some(&unit[..])).into_bytes()]
            }
        };
        let objects = functions(false);
        let function = if many {
            let refs: Vec<String> = (0..k).map(|j| format!("{} 0 R", 6 + j)).collect();
            format!("[{}]", refs.join(" "))
        } else {
            "6 0 R".to_string()
        };
        let mut mesh = Mesh::with_function(kind, &function);
        mesh.space = space.into();
        mesh.xy = XY;
        let recs = records(&mut rng, kind, &Colors::Function(0.0, 1.0));
        if kind == 5 {
            let per_row = recs.first().map_or(2, |r| r.points.len());
            mesh.extra = format!(" /VerticesPerRow {per_row}");
        }
        let shading = mesh.stream(&recs);
        let tw = twin(&mesh, &recs);
        // gs limits the value of the function at a vertex only for type 4 with one function (L-r4;
        // the first comparison t45: 011, 014, 015 ≠ gs); for type 5 and for an array, by the
        // standard: own = the gs of the twin where the functions are limited by `/Range`, and
        // `pdf.by_standard` if the vertex is outside [0, 1] (the expectation was changed after the
        // first comparison).
        let outside = recs.iter().flat_map(|r| &r.colors).any(|c| {
            let t = c.first().copied().unwrap_or(0.0);
            c0.iter()
                .zip(&c1)
                .any(|(a, b)| !(0.0..=1.0).contains(&(a + (b - a) * t)))
        });
        // For DeviceGray and DeviceRGB there is no difference from gs: the conversion clamps
        // itself; 'smooth colour' against the gs of the case itself, without `pdf.by_standard`.
        //
        if (kind == 5 || many) && outside && k == 4 {
            out.push(case(
                format!("т45-{i:03}"),
                page("", "", &shading, &objects, true),
                Expect::SmoothStandard {
                    equivalent: page("", "", &shading, &functions(true), true),
                    twin: page("", "", &tw, &[], true),
                    blank: page("", "", &shading, &objects, false),
                },
                Some("pdf.by_standard"),
            ));
            continue;
        }
        out.push(smooth_case(
            format!("т45-{i:03}"),
            "",
            (&shading, &objects),
            (&tw, &[]),
        ));
    }
    out
}

// ---------- Ts9 on meshes ----------

/// Ts9 on meshes 4 and 6: DeviceN with 9 and 10 colourants by one table function `Order 1`.
fn c9_mesh() -> Vec<Case> {
    let mut rng = Rng(SEED_C9_MESH);
    let mut out = Vec::new();
    for (kind, inks) in [(4u8, 9usize), (6, 10)] {
        let size = 3 + rng.pick(10);
        let names: Vec<String> = (0..inks).map(|j| format!("/C9m{kind}x{j}")).collect();
        let data: Vec<u8> = (0..size * inks).map(|_| (rng.next() % 256) as u8).collect();
        let f = stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{}] /Size [{size}] /BitsPerSample 8",
                vec!["0 1"; inks].join(" ")
            ),
            &data,
        );
        let mut prog = String::from("{ ");
        for _ in 0..inks {
            prog.push_str("pop ");
        }
        prog.push_str("0 0 0 0 }");
        let alt = stream(
            &format!(
                "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                vec!["0 1"; inks].join(" ")
            ),
            prog.as_bytes(),
        );
        let mut mesh = Mesh::with_function(kind, "6 0 R");
        mesh.space = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" "));
        mesh.xy = XY;
        let recs = records(&mut rng, kind, &Colors::Function(0.0, 1.0));
        let shading = mesh.stream(&recs);
        let tw = twin(&mesh, &recs);
        out.push(smooth_case(
            format!("ц9-сетка-{kind}"),
            "",
            (&shading, &[f, alt]),
            (&tw, &[]),
        ));
    }
    out
}

/// Cases where 1–2 pixels differ are a gs colour error at the ends of the lists (§20.4 item 4): a
/// trial repeat of the error gives 'matched'. The expectation was changed after the first
/// comparison to [`Expect::SmoothOrStandard`]; a difference is allowed only in the jobs (device,
/// ppi) where it was measured.
///
///
///
///
///
///
pub const LIST_COLORS: [(&str, &[(&str, u32)]); 3] = [
    ("р11-ф1-002", &[("tiffsep", 72), ("psdcmyk16", 72)]),
    ("р11-lab-015", &[("tiffsep", 72), ("psdcmyk16", 72)]),
    (
        "р11-icc-lab-018",
        &[
            ("tiffsep", 150),
            ("psdcmyk16", 150),
            ("tiffsep", 300),
            ("psdcmyk16", 300),
        ],
    ),
];

//
pub fn all() -> Vec<Case> {
    let mut out = f1();
    out.extend(lab());
    out.extend(lab_wide());
    out.extend(icc_wide());
    out.extend(icc_lab());
    out.extend(t45());
    out.extend(c9_mesh());
    for c in &mut out {
        if let Some((_, allowed)) = LIST_COLORS.iter().find(|(name, _)| *name == c.name)
            && let Expect::Smooth { twin, blank } = &c.expect
        {
            c.expect = Expect::SmoothOrStandard {
                twin: twin.clone(),
                blank: blank.clone(),
                allowed: allowed.to_vec(),
            };
        }
    }
    out
}
