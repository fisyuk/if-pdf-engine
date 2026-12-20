//! The cases of the R11 branches (S1-28; `research/26` §22.1 item 15, §22.2 item 6): the
//! measurements Os-r1, F-r1, F-r2, L-r1…L-r4 and the probes of the type 1 rule
//! (`docs/tasks/S1-28/measurements.md`). The inputs are fixed by this file before the first
//! comparison with gs.

use crate::cases::{Case, Expect, sh_page, t2, t3};
use crate::common::{Pdf, stream};
use crate::families::{Rng, n};
use crate::mesh_families::{CONST2, ps2};
use crate::meshes::{Mesh, Record, rect_points, triangles};

const CMYK: &str = "/DeviceCMYK";

/// A cubic kind of types 2–7 (brief S1-263 P3-2: drawn by the engine's cubic function and its own
/// subdivision, Os3 in the former 'draft' ≠ gs on 3 jobs of 160, S1-28 `measurements.md` §3): the
/// 'smooth colour' class, `twin` the same page with a constant function ([`constant`]), `blank` the
/// page without the shading.
fn cubic_smooth(name: &str, pdf: Vec<u8>, twin: Vec<u8>, blank: Vec<u8>, ppis: &[u32]) -> Case {
    Case {
        expect: Expect::Smooth { twin, blank },
        ..exact(name, pdf, ppis)
    }
}

/// The solid twin's function of a cubic kind: type 4, one input on `[d0 d1]` (the case function's
/// domain), the outputs 0.6, 0, … (`outputs` of them).
fn constant_on(outputs: usize, (d0, d1): (f64, f64)) -> Vec<u8> {
    let range = vec!["0 1"; outputs].join(" ");
    let zeros = vec!["0"; outputs - 1].join(" ");
    stream(
        &format!(
            "/FunctionType 4 /Domain [{} {}] /Range [{range}]",
            n(d0),
            n(d1)
        ),
        format!("{{ pop 0.6 {zeros} }}").as_bytes(),
    )
}

/// [`constant_on`] the domain [0 1].
fn constant(outputs: usize) -> Vec<u8> {
    constant_on(outputs, (0.0, 1.0))
}

/// A ready kind: 'matched' byte for byte.
fn exact(name: &str, pdf: Vec<u8>, ppis: &[u32]) -> Case {
    Case {
        name: format!("р11-{name}"),
        pdf,
        ppis: ppis.to_vec(),
        expect: Expect::Match,
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    }
}

/// A CMYK table function: the C samples by nodes (the first input is the fastest), M = Y = K = 0.
fn table_c(size: &[u32], c: &[u8], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let size: Vec<String> = size.iter().map(u32::to_string).collect();
    let data: Vec<u8> = c.iter().flat_map(|&v| [v, 0, 0, 0]).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1] /Size [{}] \
             /BitsPerSample 8{extra}",
            size.join(" ")
        ),
        &data,
    )
}

/// Os-r1 (§22.1 item 15): `Order 3`, `Decode` wider than `Range`: clamping of the nodes before
/// interpolation (item 10) or after it (§21.7 item 1). By the standard (ISO 32000-2 7.10.2: the
/// interpolated output is decoded, then clipped to `Range`; ruling on the S1-263 P3 step 2 stop):
/// `pdf.by_standard`, own = gs on the twin whose function's `Range` covers `Decode` (gs clamps the
/// nodes, `ORDER3_DECODE`).
fn os_r1() -> Case {
    let f = table_c(
        &[5],
        &[0, 128, 255, 128, 0],
        " /Order 3 /Decode [-0.5 1.5 0 1 0 1 0 1]",
    );
    let shading = t2("/DeviceCMYK", "0 0 200 0", "false false", "6 0 R", "");
    let wide = ranged(&f, "-0.5 1.5 0 1 0 1 0 1");
    Case {
        expect: Expect::Standard {
            equivalent: sh_page("0 0 200 10", "", &shading, vec![wide], ""),
            window: crate::cases::WHOLE,
        },
        warning: Some("pdf.by_standard"),
        ..exact(
            "ос-р1",
            sh_page("0 0 200 10", "", &shading, vec![f], ""),
            &[72, 300],
        )
    }
}

/// Type 1 F-r1, F-r2: `Domain [0 1 0 1]`, `Matrix [200 0 0 200 0 0]`, `/SM 0.2`; a table function
/// `Size [21 2]` (both rows are identical) or PostScript.
fn type1(function: Vec<u8>) -> Vec<u8> {
    type1_sm(function, true, "0.2")
}

/// A type 1 page at the smoothness `sm`; without `sh` it is a page without shading (M in gs, R12).
fn type1_sm(function: Vec<u8>, sh: bool, sm: &str) -> Vec<u8> {
    let shading = "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
                   /Matrix [200 0 0 200 0 0] /Function 6 0 R >>";
    let mut pdf = Pdf::new("0 0 200 200", if sh { "/G0 gs /Sh0 sh" } else { "/G0 gs" });
    pdf.resources = format!("/Shading << /Sh0 5 0 R >> /ExtGState << /G0 << /SM {sm} >> >>");
    pdf.objects.push(shading.as_bytes().to_vec());
    pdf.objects.push(function);
    pdf.bytes()
}

/// Kind F1 (S1-28, R3): type 1 as the 'smooth colour' class (R12 of S1-19), the twin is a constant
/// type 4 function. The page sets `/SM 0.2`: by the standard (brief S1-197, D4, D8) the reference
/// is gs on the same page at `/SM 0`, where gs is nearest to the value of the function at each
/// pixel (ISO 32000-2 8.7.4.5.2, 10.7.3; measure `s197_sm`). The twin and the blank are at `/SM 0`
/// too, and the own side is compared on the equivalent (`tests/shading.rs`, `compared_page`): the
/// strip count of `/SM` moves single edge pixels in gs and in the engine alike (S1-197, measure
/// `s197_f1`, coordinator ruling of 2026-12-14).
fn smooth1(name: &str, function: Vec<u8>, ppis: &[u32]) -> Case {
    Case {
        name: format!("р11-{name}"),
        pdf: type1(function.clone()),
        ppis: ppis.to_vec(),
        expect: Expect::SmoothStandard {
            equivalent: type1_sm(function.clone(), true, "0"),
            twin: type1_sm(ps2(CONST2), true, "0"),
            blank: type1_sm(function, false, "0"),
        },
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    }
}

fn f_rows() -> Vec<Case> {
    let up: Vec<u8> = (0..21).map(|i| 12 * i).collect();
    let down: Vec<u8> = (0..21).map(|i| 240 - 12 * i).collect();
    let with = |row: &[u8], at: usize, v: u8| {
        let mut r = row.to_vec();
        r[at] = v;
        [r.clone(), r].concat()
    };
    let mut out = vec![
        smooth1(
            "ф-р1",
            table_c(&[21, 2], &with(&up, 5, 140), ""),
            &[72, 300],
        ),
        smooth1(
            "ф-р2",
            table_c(&[21, 2], &with(&down, 5, 40), ""),
            &[72, 300],
        ),
    ];
    // Visible variants: for type 1, a non-monotonic function along x divides along y (curve 0 of
    // the patch goes along x, the mask is not permuted), so an outlier of C along x is not visible
    // through the division. It is visible through M that grows smoothly along y (255·(y/2 + y²/2)):
    // with the division along y, M is more exact than a straight line.
    let m_curve = |j: usize| {
        let y = j as f64 / 20.0;
        (255.0 * (0.5 * y + 0.5 * y * y)).round() as u8
    };
    let cm = |row: &[u8]| -> Vec<u8> {
        let data: Vec<u8> = (0..21)
            .flat_map(|j| (0..21).flat_map(move |i| [row[i], m_curve(j), 0, 0]))
            .collect();
        stream(
            "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Size [21 21] \
             /BitsPerSample 8",
            &data,
        )
    };
    let one = |row: &[u8], at: usize, v: u8| {
        let mut r = row.to_vec();
        r[at] = v;
        r
    };
    for (name, row) in [
        ("ф-р1м", one(&up, 5, 140)),
        ("ф-р1м-без", up.clone()),
        ("ф-р2м", one(&down, 5, 40)),
        ("ф-р2м-без", down.clone()),
    ] {
        out.push(smooth1(name, cm(&row), &[72, 300]));
    }
    // A dip at x ∈ (0.2; 0.3): a probe of the §6.8 monotonicity once; by the standard since S1-197.
    let ps = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop dup 0.2 gt 1 index 0.3 lt and { pop 0.1 } { 1 exch sub 0.94118 mul } ifelse \
          0 0 0 }",
    );
    out.push(smooth1("ф-ps-яма", ps, &[72]));
    out
}

const LAB: &str = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]";

fn lab_f(c0: &str, c1: &str) -> String {
    format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
}

/// L-r1…L-r3 (§22.2 item 6).
fn lab() -> Vec<Case> {
    let ff = "false false";
    let axis = |space: &str, f: &str, env: &str, ext: &str, media: &str| {
        sh_page(
            media,
            env,
            &t2(space, "0 0 200 0", ff, f, ""),
            Vec::new(),
            ext,
        )
    };
    let mb = "0 0 200 200";
    let sm = " /ExtGState << /S1 << /SM 0.2 >> >>";
    let f132 = lab_f("90 -60 40", "30 60 -40");
    let same_sign = lab_f("90 10 20", "30 60 70");
    let wide = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-200 200 -200 200] >>]";
    // The R11 branch (a) is lifted (S1-28 R4): L-r1, L-r2 are byte for byte with gs; L-r3 (`Range`
    // wider than ±128) is by the standard: own = the gs of the twin, where the function is limited
    // by `/Range`.
    let r3 = |range: &str| {
        let f = format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [50 -150 0] /C1 [50 150 0] /N 1{range} >>"
        );
        axis(wide, &f, "", "", "0 0 200 10")
    };
    vec![
        exact("л-132", axis(LAB, &f132, "", "", mb), &[72]),
        exact("л-150", axis(LAB, &f132, "/S1 gs", sm, mb), &[72]),
        exact("л-р2", axis(LAB, &same_sign, "", "", mb), &[72, 300]),
        Case {
            expect: Expect::Standard {
                equivalent: r3(" /Range [0 100 -128 127 -128 127]"),
                window: crate::cases::WHOLE,
            },
            warning: Some("pdf.gs_limit"),
            ..exact("л-р3", r3(""), &[72, 300])
        },
    ]
}

/// A7 S1-28 (R4, `icc.rs::lab_input`): a solid Lab fill, 308 triples × 2 `Range` (616 cells of 4 ×
/// 4 pt). For half of the triples a or b are such that the sum a + 128 in float and in double gives
/// a different 16-bit input of the link (`research/26` §22.2 item 2 against `research/23` §4.3);
/// for random values this is rare (6 in 10,000).
fn lab_solid() -> Case {
    let differs = |v: f64| {
        let a = v as f32;
        let float = (f64::from(a + 128.0) / 255.0 * 65535.0).floor();
        let double = ((f64::from(a) + 128.0) / 255.0 * 65535.0).floor();
        float != double
    };
    let value = |rng: &mut Rng| {
        let u = (rng.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((u * 200.0 - 100.0) * 10_000.0).round() / 10_000.0
    };
    let text = |v: f64| {
        let s = format!("{v:.4}");
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        if s == "-0" { "0".to_string() } else { s }
    };
    let mut rng = Rng(0x5128_0021);
    let (mut sensitive, mut plain) = (Vec::new(), Vec::new());
    while sensitive.len() < 154 || plain.len() < 154 {
        let l = rng.range(0.0, 100.0);
        let (a, b) = (value(&mut rng), value(&mut rng));
        let list = if differs(a) || differs(b) {
            &mut sensitive
        } else {
            &mut plain
        };
        if list.len() < 154 {
            list.push((l, a, b));
        }
    }
    let mut content = String::new();
    let mut k = 0usize;
    for space in ["/L0", "/L1"] {
        for (l, a, b) in sensitive.iter().chain(&plain) {
            let (x, y) = ((k % 25) * 4, (k / 25) * 4);
            content.push_str(&format!(
                "{space} cs {} {} {} sc {x} {y} 4 4 re f\n",
                n(*l),
                text(*a),
                text(*b)
            ));
            k += 1;
        }
    }
    let mut pdf = Pdf::new("0 0 100 100", &content);
    pdf.resources = "/ColorSpace << /L0 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 \
                     -100 100] >>] /L1 [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-128 127 \
                     -128 127] >>] >>"
        .into();
    exact("л-сплошь", pdf.bytes(), &[72])
}

/// R5 (`/ExtGState` of a pattern): the allowed keys are 'matched' (`/TR /Default` with
/// `pdf.content`); the pattern's `/SM` takes effect, the state's `/SM` does not, neither before
/// `scn` (S12) nor after it (S14) (Z5 of S1-19); a key outside the list is `NotReady` 'R9 ExtGState
/// of a pattern'.
fn pattern_ext() -> Vec<Case> {
    let page = |ext: &str, before: &str, after: &str| {
        let mut pdf = Pdf::new(
            "0 0 200 200",
            &format!("{before} /Pattern cs /P0 scn {after} 0 0 200 200 re f"),
        );
        pdf.resources = "/Pattern << /P0 5 0 R >> /ExtGState << /S1 << /SM 0.2 >> >>".into();
        let ext = if ext.is_empty() {
            String::new()
        } else {
            format!(" /ExtGState << {ext} >>")
        };
        pdf.objects
            .push(format!("<< /PatternType 2 /Shading 6 0 R{ext} >>").into_bytes());
        pdf.objects.push(
            t2(
                CMYK,
                "20 0 180 0",
                "false false",
                "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 3 >>",
                "",
            )
            .into_bytes(),
        );
        pdf.bytes()
    };
    let ppis = [72, 300];
    let mut out = vec![
        exact("пэ-нет", page("", "", ""), &ppis),
        exact("пэ-tr-identity", page("/TR /Identity", "", ""), &ppis),
        Case {
            warning: Some("pdf.content"),
            ..exact("пэ-tr-default", page("/TR /Default", "", ""), &ppis)
        },
        exact("пэ-tr2-identity", page("/TR2 /Identity", "", ""), &ppis),
        exact("пэ-tr2-default", page("/TR2 /Default", "", ""), &ppis),
        exact("пэ-sm", page("/SM 0.2", "", ""), &ppis),
        exact("пэ-с12", page("", "/S1 gs", ""), &ppis),
        exact("пэ-с14", page("", "", "/S1 gs"), &ppis),
    ];
    // S1-263 P3-1 (§11.6.7): `/TR`, `/TR2` are read as the page reads them (gs applies a function
    // on png16m, not on the plates: `pe_tr`); the overprint keys of the pattern are not used.
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    for (name, ext) in [
        ("пэ-tr-x2", format!("/TR {f}")),
        ("пэ-tr2-x2", format!("/TR2 {f}")),
    ] {
        out.push(Case {
            expect: Expect::MatchOrStandard,
            ..exact(name, page(&ext, "", ""), &ppis)
        });
    }
    out.push(exact(
        "пэ-op",
        page("/OP true /op true /OPM 1", "", ""),
        &ppis,
    ));
    out
}

/// L-r4 (§22.2 item 6): type 4 and type 6, `Function` type 2 without `Range`, `C1 [1.5 0 0 0]`.
fn l_r4() -> Vec<Case> {
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1.5 0 0 0] /N 1 >>";
    let tri = triangles(&[[
        ((20.0, 20.0), vec![0.0]),
        ((180.0, 20.0), vec![0.0]),
        ((100.0, 180.0), vec![1.0]),
    ]]);
    let t4 = Mesh::with_function(4, f).stream(&tri);
    let patch = [Record {
        flag: Some(0),
        points: rect_points(20.0, 20.0, 180.0, 180.0),
        colors: vec![vec![0.0], vec![0.0], vec![1.0], vec![1.0]],
    }];
    let t6 = Mesh::with_function(6, f).stream(&patch);
    let page = |s: Vec<u8>| {
        let mut pdf = crate::common::Pdf::new("0 0 200 200", "/Sh0 sh");
        pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
        pdf.objects.push(s);
        pdf.bytes()
    };
    vec![
        exact("л-р4-тип4", page(t4), &[72]),
        exact("л-р4-тип6", page(t6), &[72]),
    ]
}

/// The `Order 3` path on a fill (S1-15, the tint transform): Separation or DeviceN through the
/// alternate DeviceCMYK (`/Non…` are not device colourants), a grid of `re f` cells with tints at
/// `n` levels per input.
fn tint_page(names: &[&str], function: Vec<u8>, n: u32) -> Vec<u8> {
    let m = names.len();
    let space = if m == 1 {
        format!("[/Separation /{} /DeviceCMYK 5 0 R]", names[0])
    } else {
        let list: Vec<String> = names.iter().map(|n| format!("/{n}")).collect();
        format!("[/DeviceN [{}] /DeviceCMYK 5 0 R]", list.join(" "))
    };
    let cells = n.pow(m as u32);
    let side = (cells as f64).sqrt().ceil() as u32;
    let step = 200.0 / f64::from(side);
    let mut content = String::from("/CS0 cs ");
    for k in 0..cells {
        let mut rest = k;
        let tints: Vec<String> = (0..m)
            .map(|_| {
                let v = rest % n;
                rest /= n;
                format!("{}", f64::from(v) / f64::from(n - 1))
            })
            .collect();
        let (x, y) = (f64::from(k % side) * step, f64::from(k / side) * step);
        content.push_str(&format!(
            "{} scn {x:.3} {y:.3} {step:.3} {step:.3} re f ",
            tints.join(" ")
        ));
    }
    let mut pdf = crate::common::Pdf::new("0 0 200 200", content.trim_end());
    pdf.resources = format!("/ColorSpace << /CS0 {space} >>");
    pdf.objects.push(function);
    pdf.bytes()
}

/// A CMYK table function with `m` inputs (`Size` per input), `Order 3`, `extra`; the samples are by
/// the formula (outputs C and M vary over all inputs, Y and K are 0).
fn table_cubic(size: &[u32], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let nodes: u32 = size.iter().product();
    let data: Vec<u8> = (0..nodes)
        .flat_map(|k| {
            let c = (k * 97 + 13) % 256;
            let m = (k * 61 + 200) % 256;
            [c as u8, m as u8, 0, 0]
        })
        .collect();
    let sizes: Vec<String> = size.iter().map(u32::to_string).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1] /Size [{}] \
             /BitsPerSample 8 /Order 3{extra}",
            sizes.join(" ")
        ),
        &data,
    )
}

fn tints() -> Vec<Case> {
    let wide = " /Decode [-0.5 1.5 -0.5 1.5 0 1 0 1]";
    let os_r1 = table_c(
        &[5],
        &[0, 128, 255, 128, 0],
        " /Order 3 /Decode [-0.5 1.5 0 1 0 1 0 1]",
    );
    // `/Non`, `/No`, `/N` are colourants not on the device (`unavailable` of the set, S1-50 Ts5a):
    // Separation goes through the alternate, as in gs (`research/23` §1.3, §2.3). `Decode` wider
    // than `Range` (R1): by the standard, `pdf.by_standard`; own = the gs of the twin whose
    // function's `Range` covers `Decode` (the expectation was changed after the comparison of step
    // 5).
    let standard = |name: &str, names: &[&str], f: Vec<u8>, range: &str| Case {
        expect: Expect::Standard {
            equivalent: tint_page(names, ranged(&f, range), 101),
            window: crate::cases::WHOLE,
        },
        warning: Some("pdf.by_standard"),
        ..exact(name, tint_page(names, f, 101), &[72])
    };
    vec![
        standard("оттенок-ос-р1", &["Non"], os_r1, "-0.5 1.5 0 1 0 1 0 1"),
        exact(
            "оттенок-1",
            tint_page(&["No"], table_cubic(&[7], ""), 101),
            &[72],
        ),
        standard(
            "оттенок-1-шире",
            &["N"],
            table_cubic(&[7], wide),
            "-0.5 1.5 -0.5 1.5 0 1 0 1",
        ),
        standard(
            "оттенок-1-размер-4",
            &["Non"],
            table_cubic(&[4], wide),
            "-0.5 1.5 -0.5 1.5 0 1 0 1",
        ),
    ]
}

/// A function stream with `/Range [0 1 0 1 0 1 0 1]` replaced by `range` (the data length is the
/// same).
fn ranged(f: &[u8], range: &str) -> Vec<u8> {
    let from = b"/Range [0 1 0 1 0 1 0 1]";
    let at = f
        .windows(from.len())
        .position(|w| w == from)
        .expect("Range [0 1 0 1 0 1 0 1]");
    let mut out = f[..at].to_vec();
    out.extend_from_slice(format!("/Range [{range}]").as_bytes());
    out.extend_from_slice(&f[at + from.len()..]);
    out
}

/// A table function `Order 3` with one input on a Separation fill `/Non` (122 tones, like
/// `research/23` §3.1): `Size`, bit depth, `Decode` and `Range` (4 outputs); the C samples with
/// sharp drops (cubic overshoots), M smooth.
fn tone(name: &str, size: u32, bits: u32, decode: &str, range: &str) -> Case {
    let top = (1u64 << bits) - 1;
    let sharp = [0.0, 1.0, 0.0, 1.0, 0.0, 0.78, 0.12];
    let mut data = Vec::new();
    for k in 0..size as usize {
        let c = (sharp[k % sharp.len()] * top as f64).round() as u64;
        let m = ((k as f64 / f64::from(size - 1)).powi(2) * top as f64).round() as u64;
        for v in [c, m, top / 3, 0] {
            if bits == 16 {
                data.extend((v as u16).to_be_bytes());
            } else {
                data.push(v as u8);
            }
        }
    }
    let decode = if decode.is_empty() {
        String::new()
    } else {
        format!(" /Decode [{decode}]")
    };
    let f = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [{size}] \
             /BitsPerSample {bits} /Order 3{decode}"
        ),
        &data,
    );
    exact(&format!("тон-{name}"), tint_page(&["Non"], f, 122), &[72])
}

fn tones() -> Vec<Case> {
    let unit = "0 1 0 1 0 1 0 1";
    vec![
        tone("5-8", 5, 8, "", unit),
        tone("7-8", 7, 8, "", unit),
        tone("5-16", 5, 16, "", unit),
        tone("7-16", 7, 16, "", unit),
        tone("7-8-внутри", 7, 8, "0.1 0.9 0.2 0.7 0 1 0 1", unit),
        tone("7-16-внутри", 7, 16, "0.1 0.9 0.2 0.7 0 1 0 1", unit),
        tone("7-8-обратный", 7, 8, "1 0 1 0 0 1 0 1", unit),
        tone("5-16-обратный", 5, 16, "0.9 0.05 1 0 0 1 0 1", unit),
        tone_standard("7-8-шире", 7, 8, "-0.5 1.5 -0.2 1.2 0 1 0 1"),
        tone_standard("5-16-шире", 5, 16, "-0.5 1.5 -0.2 1.2 0 1 0 1"),
        tone("7-8-узкий", 7, 8, "", "0.2 0.8 0.1 0.6 0 1 0 1"),
        // A narrow `Range`: there is no twin (decision 2): the own hash with `pdf.by_standard`.
        Case {
            expect: Expect::MatchOrStandard,
            warning: Some("pdf.by_standard"),
            ..tone("7-8-узкий-шире", 7, 8, unit, "0.2 0.8 0.1 0.6 0 1 0 1")
        },
    ]
}

/// A tone with `Decode` wider than `Range [0 1 …]` (R1): by the standard, `pdf.by_standard`; own =
/// the gs of the twin with `Range` equal to `Decode` (the expectation was changed after the
/// comparison of step 5).
fn tone_standard(name: &str, size: u32, bits: u32, decode: &str) -> Case {
    Case {
        expect: Expect::Standard {
            equivalent: tone("-", size, bits, decode, decode).pdf,
            window: crate::cases::WHOLE,
        },
        warning: Some("pdf.by_standard"),
        ..tone(name, size, bits, decode, "0 1 0 1 0 1 0 1")
    }
}

/// Seeds of the grid kinds (coordinator's decisions, item 2): fixed before the first comparison.
const SEED_OS3: u64 = 0x5128_0003;
const SEED_C9: u64 = 0x5128_0009;
const PPIS: [u32; 4] = [72, 150, 300, 600];

/// Os3: a table function with one input `Order 3` (`Decode` = `Range`), axial and radial with
/// random geometry, `Extend`, `Domain`; 4 outputs (C, M random, Y, K are 0); `Size` 4…10. The
/// 'smooth colour' class (brief S1-263 P3-2).
fn os3() -> Vec<Case> {
    let mut rng = Rng(SEED_OS3);
    let mut out = Vec::new();
    for i in 0..20 {
        let size = 4 + rng.pick(7) as u32;
        let samples: Vec<u8> = (0..size)
            .flat_map(|_| [(rng.next() % 256) as u8, (rng.next() % 256) as u8])
            .collect();
        let data: Vec<u8> = samples
            .chunks(2)
            .flat_map(|cm| [cm[0], cm[1], 0, 0])
            .collect();
        let (d0, d1) = if rng.chance(0.3) {
            let a = rng.range(0.0, 1.0);
            (a, a + rng.range(0.5, 2.0))
        } else {
            (0.0, 1.0)
        };
        let f = stream(
            &format!(
                "/FunctionType 0 /Domain [{} {}] /Range [0 1 0 1 0 1 0 1] /Size [{size}] \
                 /BitsPerSample 8 /Order 3",
                n(d0),
                n(d1)
            ),
            &data,
        );
        let ext = ["false false", "true false", "false true", "true true"][rng.pick(4)];
        let domain = if (d0, d1) == (0.0, 1.0) {
            String::new()
        } else {
            format!(" /Domain [{} {}]", n(d0), n(d1))
        };
        let shading = if i % 4 == 3 {
            let (x0, y0) = (rng.range(20.0, 80.0), rng.range(20.0, 80.0));
            let r0 = rng.range(0.0, 15.0);
            let (x1, y1) = (x0 + rng.range(-10.0, 10.0), y0 + rng.range(-10.0, 10.0));
            let r1 = r0 + rng.range(20.0, 60.0);
            t3(
                CMYK,
                &format!(
                    "{} {} {} {} {} {}",
                    n(x0),
                    n(y0),
                    n(r0),
                    n(x1),
                    n(y1),
                    n(r1)
                ),
                ext,
                "6 0 R",
                &domain,
            )
        } else {
            let c: Vec<String> = (0..4).map(|_| n(rng.range(-20.0, 120.0))).collect();
            t2(CMYK, &c.join(" "), ext, "6 0 R", &domain)
        };
        let env = if rng.chance(0.4) { "/S1 gs" } else { "" };
        let ext_gs = if env.is_empty() {
            String::new()
        } else {
            format!(
                " /ExtGState << /S1 << /SM {} >> >>",
                n(rng.range(0.005, 0.2))
            )
        };
        out.push(cubic_smooth(
            &format!("ос3-{i:03}"),
            sh_page("0 0 100 100", env, &shading, vec![f], &ext_gs),
            sh_page(
                "0 0 100 100",
                env,
                &shading,
                vec![constant_on(4, (d0, d1))],
                &ext_gs,
            ),
            Pdf::new("0 0 100 100", "").bytes(),
            &PPIS,
        ));
    }
    out
}

/// Ts9: DeviceN with 9 or 10 colourants by one table function `Order 1` with one input (n > 8),
/// random samples (non-monotonic outputs), `Size` 3…12; axial and radial.
fn c9() -> Vec<Case> {
    let mut rng = Rng(SEED_C9);
    let mut out = Vec::new();
    for i in 0..20 {
        // 9 or 10 colourants: at 11 and more, for `psdcmyk16` the plates differ from gs even
        // without the table function (measurement, `measurements.md` §3; a queue line). The
        // generator was changed after the first comparison (it was 9…12).
        let inks = 9 + rng.pick(2);
        let size = 3 + rng.pick(10) as u32;
        let names: Vec<String> = (0..inks).map(|j| format!("/C9i{i}x{j}")).collect();
        let data: Vec<u8> = (0..size as usize * inks)
            .map(|_| (rng.next() % 256) as u8)
            .collect();
        let range = vec!["0 1"; inks].join(" ");
        let f = stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [{size}] \
                 /BitsPerSample 8"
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
        let space = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" "));
        let ext = ["false false", "true false", "false true", "true true"][rng.pick(4)];
        let shading = if i % 3 == 2 {
            t3(&space, "50 50 5 55 52 45", ext, "6 0 R", "")
        } else {
            let c: Vec<String> = (0..4).map(|_| n(rng.range(-20.0, 120.0))).collect();
            t2(&space, &c.join(" "), ext, "6 0 R", "")
        };
        out.push(exact(
            &format!("ц9-{i:03}"),
            sh_page("0 0 100 100", "", &shading, vec![f, alt], ""),
            &PPIS,
        ));
    }
    out
}

/// The other cubic kinds of R2 (brief S1-28, A3: '2 per other kind'): S3 (meshes 4 and 6), Ts9-3
/// (axial and radial), `Order 3` with a non-default `Encode`, a pattern with `Order 3`. Drawn
/// (brief S1-263 P3-2): the 'smooth colour' class; `Order 3` with `Encode` 'matched' or by the
/// standard (its `pdf.by_standard`: 7.10.2, `/Encode` in effect). The two type 1 cases with a cubic table (`Size [4 4]` and `[5 2]`, the cubic
/// by one input of two) are ready (brief S1-199, D1) and compared as the 'smooth colour' class
/// (D4); `[5 2]` carries the `pdf.gs_reading` warning of a cubic with `Size` below 4 on one input.
fn kinds() -> Vec<Case> {
    let cubic = |size: &[u32], extra: &str| {
        let count = size.iter().product::<u32>() as usize;
        let c: Vec<u8> = (0..count).map(|k| [0u8, 200, 90, 255, 30][k % 5]).collect();
        table_c(size, &c, &format!(" /Order 3{extra}"))
    };
    let ppis = [72, 300];
    let page =
        |shading: &str, function: Vec<u8>| sh_page("0 0 100 100", "", shading, vec![function], "");
    let axial = t2(CMYK, "10 0 90 0", "false false", "6 0 R", "");
    let radial = t3(CMYK, "50 50 5 55 52 45", "true true", "6 0 R", "");
    let mut out = vec![
        smooth1("вид-ф3-4x4", cubic(&[4, 4], ""), &[72]),
        Case {
            warning: Some("pdf.gs_reading"),
            ..smooth1("вид-ф3-5x2", cubic(&[5, 2], ""), &[72])
        },
    ];
    let tri = triangles(&[[
        ((20.0, 20.0), vec![0.0]),
        ((180.0, 20.0), vec![0.3]),
        ((100.0, 180.0), vec![1.0]),
    ]]);
    let patch = [Record {
        flag: Some(0),
        points: rect_points(20.0, 20.0, 180.0, 180.0),
        colors: vec![vec![0.0], vec![0.4], vec![1.0], vec![0.7]],
    }];
    let mesh_page = |kind: u8, records: &[Record], function: Vec<u8>| {
        crate::meshes::sh_page(
            Mesh::with_function(kind, "6 0 R").stream(records),
            vec![function],
        )
    };
    for (name, kind, records, size) in [
        ("вид-с3-тип4", 4, &tri[..], 5),
        ("вид-с3-тип6", 6, &patch[..], 6),
    ] {
        out.push(cubic_smooth(
            name,
            mesh_page(kind, records, cubic(&[size], "")),
            mesh_page(kind, records, constant(4)),
            crate::meshes::blank(),
            &ppis,
        ));
    }
    let names: Vec<String> = (0..9).map(|j| format!("/K93x{j}")).collect();
    let samples: Vec<u8> = (0..5 * 9).map(|k| [0u8, 200, 90, 255, 30][k % 5]).collect();
    let range = ["0 1"; 9].join(" ");
    let c93 = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [5] /BitsPerSample 8 \
             /Order 3"
        ),
        &samples,
    );
    let alt = stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
            ["0 1"; 9].join(" ")
        ),
        b"{ pop pop pop pop pop pop pop pop pop 0 0 0 0 }",
    );
    let space = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" "));
    for (name, shading) in [
        (
            "вид-ц9-3-ос",
            t2(&space, "10 0 90 0", "false false", "6 0 R", ""),
        ),
        (
            "вид-ц9-3-рад",
            t3(&space, "50 50 5 55 52 45", "true true", "6 0 R", ""),
        ),
    ] {
        let pdf = |function: Vec<u8>| {
            sh_page("0 0 100 100", "", &shading, vec![function, alt.clone()], "")
        };
        out.push(cubic_smooth(
            name,
            pdf(c93.clone()),
            pdf(constant(9)),
            Pdf::new("0 0 100 100", "").bytes(),
            &ppis,
        ));
    }
    for (name, shading, encode) in [
        ("вид-encode-ос", &axial, cubic(&[5], " /Encode [0 3]")),
        ("вид-encode-рад", &radial, cubic(&[6], " /Encode [5 0]")),
    ] {
        out.push(Case {
            expect: Expect::MatchOrStandard,
            ..exact(name, page(shading, encode), &ppis)
        });
    }
    for (name, coords, size) in [("вид-пат-о3-ос", &axial, 5), ("вид-пат-о3-рад", &radial, 6)]
    {
        let shading = coords.replace("6 0 R", "7 0 R");
        let pdf = |function: Vec<u8>| {
            let mut pdf = Pdf::new("0 0 100 100", "/Pattern cs /P0 scn 0 0 100 100 re f");
            pdf.resources = "/Pattern << /P0 5 0 R >>".into();
            pdf.objects
                .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
            pdf.objects.push(shading.clone().into_bytes());
            pdf.objects.push(function);
            pdf.bytes()
        };
        out.push(cubic_smooth(
            name,
            pdf(cubic(&[size], "")),
            pdf(constant(4)),
            Pdf::new("0 0 100 100", "").bytes(),
            &ppis,
        ));
    }
    out
}

/// Diff review of S1-28, item 1 (`measurements.md` §14): an Indexed mesh (type 4, two solid
/// triangles, the reviewer's table). gs takes the byte as the value of a base component (b/255). A
/// Lab base is by the standard, `pdf.by_standard`, own = the gs of the twin with direct colours in
/// the base's `/Range`; ICCBased with `/Range` wider or narrower than [0, 1] is as in gs (b/255,
/// not clamped: brief S1-172, D7), `pdf.content`; ICCBased on Lab is `NotReady`; ICCBased
/// without `/Range` is the control. The inputs and expectations are before the comparison with gs.
fn indexed() -> Vec<Case> {
    use crate::common::SRGB;
    use crate::meshes::{indexed_pair, sh_page as mesh_page};
    let ppis = [72, 300];
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
    let mut out = Vec::new();
    for (name, range, a) in [
        ("инд-lab", "", (-100.0, 100.0)),
        (
            "инд-lab-128",
            " /Range [-128 127 -128 127]",
            (-128.0, 127.0),
        ),
    ] {
        let (shading, twin) = indexed_pair(&lab(range), &lab(range), &[(0.0, 100.0), a, a]);
        out.push(Case {
            expect: Expect::Standard {
                equivalent: mesh_page(twin, Vec::new()),
                window: crate::cases::WHOLE,
            },
            warning: Some("pdf.by_standard"),
            ..exact(name, mesh_page(shading, Vec::new()), &ppis)
        });
    }
    let unit = [(0.0, 1.0); 3];
    let icc = |range: &str| {
        let (shading, _) = indexed_pair("[/ICCBased 6 0 R]", "/DeviceRGB", &unit);
        let profile = if range.is_empty() {
            stream("/N 3", SRGB)
        } else {
            stream(&format!("/N 3 /Range [{range}]"), SRGB)
        };
        mesh_page(shading, vec![profile])
    };
    out.push(Case {
        warning: Some("pdf.content"),
        ..exact("инд-icc-шире", icc("0 2 0 2 0 2"), &ppis)
    });
    out.push(exact("инд-icc", icc(""), &ppis));
    out.push(Case {
        warning: Some("pdf.content"),
        ..exact("инд-icc-узкий", icc("0.2 0.8 0.2 0.8 0.2 0.8"), &ppis)
    });
    // An ICCBased Lab base is drawn (brief S1-252, R3, D3): a table byte goes into the Lab range of
    // the profile. gs reads it otherwise (`docs/tasks/S1-252-P3b/measurements.md`): by the
    // standard, the reference is gs on the twin of the base colours in the same space, its
    // `/Range` the profile's.
    let lab_range = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
    let (shading, twin) = indexed_pair("[/ICCBased 6 0 R]", "[/ICCBased 6 0 R]", &lab_range);
    let profile = crate::random_r11::lab_profile();
    out.push(Case {
        expect: Expect::Standard {
            equivalent: mesh_page(
                twin,
                vec![stream("/N 3 /Range [0 100 -128 127 -128 127]", &profile)],
            ),
            window: crate::cases::WHOLE,
        },
        ..exact(
            "инд-icc-lab",
            mesh_page(shading, vec![stream("/N 3", &profile)]),
            &ppis,
        )
    });
    out
}

/// Diff review of S1-28, item 2 (`measurements.md` §14): Lab with a `/Range` that is not 4 numbers:
/// the input is broken, gs complains and does not draw; the space does not parse and `sh` draws
/// nothing, 'matched' (brief S1-172, D6). The axial of case 132, 72 ppi.
fn lab_broken() -> Vec<Case> {
    let f132 = lab_f("90 -60 40", "30 60 -40");
    [
        ("lab-range-2", "-50 50"),
        ("lab-range-5", "-50 50 -50 50 0"),
    ]
    .into_iter()
    .map(|(name, range)| {
        let space = format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
        let shading = t2(&space, "0 0 200 0", "false false", &f132, "");
        exact(
            name,
            sh_page("0 0 200 200", "", &shading, Vec::new(), ""),
            &[72],
        )
    })
    .collect()
}

/// ICCBased sRGB with `/Range [0 2 0 2 0 2]` (object 6) and an axial one with an output outside [0,
/// 1] (R4, ICC wider); `range` is the `/Range` of the twin's function.
fn icc_wide_axial(range: &str) -> (String, Vec<u8>) {
    let f =
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0.2 1.6] /C1 [1.8 0.9 0] /N 1{range} >>");
    (
        t2("[/ICCBased 6 0 R]", "0 0 200 0", "false false", &f, ""),
        stream("/N 3 /Range [0 2 0 2 0 2]", crate::common::SRGB),
    )
}

/// Diff review of S1-28, items 3, 6: Lab (case 132 and 'one sign') and ICC wider, in a soft mask
/// `/S /Luminosity` with a group `/CS /DeviceGray` and under a compositor (`/ca 0.5`, `/BM
/// /Multiply`, both), 72 and 300 ppi. Lab is 'matched', ICC wider is own = the gs of the twin
/// (`/Range [0 1 …]` of the function), `pdf.gs_limit`, in the mask the same restriction in the
/// 'smooth colour' class (brief S1-263 P3-3); at 16 bits the same
/// expectations (the 16-bit label of the compositor of S1-20 was removed by S1-30, R8). The inputs
/// and expectations are before the comparison with gs (except ICC wider in the mask).
fn composed() -> Vec<Case> {
    let ppis = [72, 300];
    let mb = "0 0 200 200";
    let f132 = lab_f("90 -60 40", "30 60 -40");
    let same_sign = lab_f("90 10 20", "30 60 70");
    let lab_axial = |f: &str| t2(LAB, "0 0 200 0", "false false", f, "");
    // Mask: form 5 with a DeviceGray group draws shading 6; the page is K 100 % under the mask.
    let masked = |shading: &str, extra: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new(mb, "/M0 gs 0 0 0 1 k 0 0 200 200 re f");
        pdf.resources =
            "/ExtGState << /M0 << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources << /Shading << /Sh0 6 0 R >> >>",
            b"/Sh0 sh",
        ));
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.objects.extend(extra);
        pdf.bytes()
    };
    let mut out = vec![
        exact("маска-л-132", masked(&lab_axial(&f132), Vec::new()), &ppis),
        exact(
            "маска-л-р2",
            masked(&lab_axial(&same_sign), Vec::new()),
            &ppis,
        ),
    ];
    // ICC wider in a mask (the profile is object 7): read as gs, restricted into [0, 1] as outside
    // a mask (brief S1-263 P3-3; S1-28 `measurements.md` §14: own ≠ the gs of the twin by a few
    // pixels of at most 3 levels, so the 'smooth colour' class); the reference is gs on the twin
    // with the function's `/Range [0 1 …]`, the solid twin a constant function.
    let icc_masked = |range: &str| {
        let (shading, profile) = icc_wide_axial(range);
        masked(&shading.replace("6 0 R", "7 0 R"), vec![profile])
    };
    let (_, profile) = icc_wide_axial("");
    let solid = t2(
        "[/ICCBased 7 0 R]",
        "0 0 200 0",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0.6 0.6 0.6] /C1 [0.6 0.6 0.6] /N 1 >>",
        "",
    );
    out.push(Case {
        expect: Expect::SmoothStandard {
            equivalent: icc_masked(" /Range [0 1 0 1 0 1]"),
            twin: masked(&solid, vec![profile]),
            blank: Pdf::new(mb, "").bytes(),
        },
        warning: Some("pdf.gs_limit"),
        ..exact("маска-icc-шире", icc_masked(""), &ppis)
    });
    for (name, ext) in [
        ("ca", "/ca 0.5"),
        ("bm", "/BM /Multiply"),
        ("ca-bm", "/ca 0.5 /BM /Multiply"),
    ] {
        let res = format!(" /ExtGState << /S1 << {ext} >> >>");
        out.push(exact(
            &format!("комп-{name}-л-132"),
            sh_page(mb, "/S1 gs", &lab_axial(&f132), Vec::new(), &res),
            &ppis,
        ));
        let icc_page = |range: &str| {
            let (shading, profile) = icc_wide_axial(range);
            sh_page(mb, "/S1 gs", &shading, vec![profile], &res)
        };
        out.push(Case {
            expect: Expect::Standard {
                equivalent: icc_page(" /Range [0 1 0 1 0 1]"),
                window: crate::cases::WHOLE,
            },
            warning: Some("pdf.gs_limit"),
            ..exact(&format!("комп-{name}-icc-шире"), icc_page(""), &ppis)
        });
    }
    out
}

/// All cases of the R11 branches.
pub fn all() -> Vec<Case> {
    let mut out = vec![os_r1()];
    out.extend(f_rows());
    out.extend(lab());
    out.extend(l_r4());
    out.push(lab_solid());
    out.extend(pattern_ext());
    out.extend(tints());
    out.extend(tones());
    out.extend(os3());
    out.extend(c9());
    out.extend(kinds());
    out.extend(indexed());
    out.extend(lab_broken());
    out.extend(composed());
    out.extend(crate::random_r11::all());
    out
}
