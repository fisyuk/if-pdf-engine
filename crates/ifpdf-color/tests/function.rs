//
//
//

mod common;

use std::collections::BTreeMap;

use common::{alternate_c, calc, file, gs, open, parse, parse_in, sampled, stream, with_object};
use ifpdf_color::function::{Broken, Fault, Function, Quirks};
use ifpdf_color::{Error, Limits, Reading};

const CMYK: &str = "0 1 0 1 0 1 0 1";

/// The C samples at M = Y = K = 0.
fn c_only(c: &[u32]) -> Vec<u32> {
    c.iter().flat_map(|&c| [c, 0, 0, 0]).collect()
}

fn t0l(extra: &str) -> Vec<u8> {
    sampled(&[5], 8, &c_only(&[0, 64, 128, 192, 255]), 4, extra)
}

fn t0lz(extra: &str) -> Vec<u8> {
    sampled(&[7], 8, &c_only(&[0, 255, 0, 255, 0, 200, 30]), 4, extra)
}

fn t2(n: &str) -> Vec<u8> {
    format!("<</FunctionType 2 /Domain [0 1] /C0 [0.1 0 0 0] /C1 [0.9 0 0 0] {n}>>").into_bytes()
}

fn t3() -> Vec<u8> {
    b"<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
      <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.2 0 0 0] /N 1>> \
      <</FunctionType 2 /Domain [0 1] /C0 [0.8 0 0 0] /C1 [1 0 0 0] /N 1>>]>>"
        .to_vec()
}

fn t4(program: &str) -> Vec<u8> {
    calc(program, "-10 10 0 1 0 1 0 1")
}

/// The first output of the function at the tint `token` (the gs reading) under the reading
/// `reading`.
fn first(function: &Function, token: &str, reading: Reading) -> Result<f32, Fault> {
    let mut out = [0f32; 4];
    function.eval(&[gs(token)], &mut out, reading)?;
    Ok(out[0])
}

/// C 16 bit by a case of §10: the function, the tint, the expectation.
fn c16(body: Vec<u8>, token: &str) -> u16 {
    let function = parse(body, Reading::Gs).expect("function");
    alternate_c(first(&function, token, Reading::Gs).expect("evaluation"))
}

#[test]
fn cases_f01_f18() {
    assert_eq!(c16(t0l(""), "0.3"), 19736, "F01");
    assert_eq!(c16(t0l(""), "1"), 65535, "F02");
    assert_eq!(c16(t0lz("/Order 3"), "0.25"), 32767, "F03");
    assert_eq!(c16(t0lz("/Order 3"), "0.5"), 65535, "F04");
    assert_eq!(c16(t0lz(""), "0.25"), 32767, "F05");
    assert_eq!(c16(t0l("/Encode [4 0]"), "0.3"), 46055, "F06");
    // F07 (`/Order 3` with `/Encode`) — by the standard, `order3_encode_applies`.
    assert_eq!(c16(t0l("/Decode [1 0 0 1 0 1 0 1]"), "0.3"), 45797, "F08");
    // F09: 8 bytes of data out of 20 — a creation error (§2.3 item 5).
    let short = stream(
        &format!("/FunctionType 0 /Domain [0 1] /Range [{CMYK}] /Size [5] /BitsPerSample 8"),
        &[0; 8],
    );
    assert!(parse(short, Reading::Gs).is_err(), "F09");
    assert_eq!(c16(t2("/N 2.2"), "0.5"), 17962, "F10");
    assert_eq!(c16(t2(""), "0.5"), 58982, "F11");
    // F12 (the type 3 boundary) — by the standard, `stitching_boundary_goes_right`.
    assert_eq!(c16(t3(), "0.5001"), 52430, "F13");
    assert_eq!(
        c16(t4("{ 16777216 add 16777216 sub 0 0 0 }"), "0.3"),
        0,
        "F14"
    );
    assert_eq!(
        c16(t4("{ 10 mul round 10 div 0 0 0 }"), "0.35"),
        26214,
        "F15"
    );
    assert_eq!(
        c16(t4("{ 3 mul abcdefgh 3 div 0 0 0 }"), "0.5"),
        21845,
        "F16"
    );
    // F17: division by 0 — an evaluation error, the painting is cancelled.
    let zero = parse(t4("{ 0 div 0 0 0 }"), Reading::Gs).expect("function");
    assert_eq!(
        first(&zero, "0.5", Reading::Gs),
        Err(Fault::DivideByZero),
        "F17"
    );
    assert_eq!(
        c16(t4("{ 0.5 0.9 0.8 4 -1 roll 0 0 0 }"), "0.3"),
        19660,
        "F18"
    );
}

/// S2, ISO 32000-1 §7.10.4: the `/Bounds` intervals are half-open, 'closed on the left and open on
/// the right' — an input exactly on the boundary goes to the right subfunction under any reading.
/// The gs measurement (§10 F12): the left one, f₁(1) = 0.2 → C 51; by the standard f₂(0) = 0.8.
#[test]
fn stitching_boundary_goes_right() {
    let f12 = parse(t3(), Reading::Gs).expect("function");
    let mut out = [0f32; 4];
    for reading in [Reading::Gs, Reading::Standard] {
        let quirks = f12.eval(&[0.5], &mut out, reading).expect("evaluation");
        assert!(quirks.contains(Quirks::BOUNDARY), "{reading:?}");
        // The right subfunction at the start of its segment: f₂(0) = C0 = 0.8.
        assert_eq!(alternate_c(out[0]), alternate_c(0.8), "{reading:?}");
    }
    let quirks = f12.eval(&[0.4], &mut out, Reading::Gs).expect("evaluation");
    assert!(!quirks.contains(Quirks::BOUNDARY));
}

/// S1, ISO 32000-1 §7.10.2: eᵢ = Interpolate(xᵢ′, Domain₂ᵢ, Domain₂ᵢ₊₁, Encode₂ᵢ, Encode₂ᵢ₊₁) under
/// any `/Order` — `/Encode` applies with `/Order 3` too. The gs measurement (§10 F07): not taken
/// into account, F07 = F01. Identity: with `/Domain [0 1]`, `/Size [5]` and `/Encode [4 0]`, e = 4
/// − 4x = 4·(1 − x) — the same point as for a function without `/Encode` at the input 1 − x (the
/// multiplication by 4 is exact), f(x) = f₀(1 − x) bit for bit under any reading.
#[test]
fn order3_encode_applies() {
    let f07 = parse(t0l("/Encode [4 0] /Order 3"), Reading::Gs).expect("function");
    assert!(f07.quirks().contains(Quirks::ORDER3_ENCODE));
    let f0 = parse(t0l("/Order 3"), Reading::Gs).expect("function");
    for reading in [Reading::Gs, Reading::Standard] {
        for k in 0..=200 {
            let x = k as f32 / 200.0;
            let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
            f07.eval(&[x], &mut a, reading).expect("evaluation");
            f0.eval(&[1.0 - x], &mut b, reading).expect("evaluation");
            assert_eq!(
                a.map(f32::to_bits),
                b.map(f32::to_bits),
                "{reading:?}, x = {x}"
            );
        }
    }
    // The gs value (`/Encode` not taken into account) is f₀(x), not f₀(1 − x).
    let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
    f07.eval(&[0.3], &mut a, Reading::Gs).expect("evaluation");
    f0.eval(&[0.3], &mut b, Reading::Gs).expect("evaluation");
    assert_ne!(a, b);
    // An `/Encode` equal to the default is not an oddity.
    let plain = parse(t0l("/Encode [0 4] /Order 3"), Reading::Gs).expect("function");
    assert!(!plain.quirks().contains(Quirks::ORDER3_ENCODE));
}

/// The code and text of the part 4 warnings: 'by the standard, gs differs' — `pdf.by_standard`
/// and the text 'by the standard (ISO 32000-1 §…), gs differs: …'; the oddities of invalid input
/// and of the gs reading have their own codes, neither `pdf.by_standard` nor `pdf.gs_limit`.
///
#[test]
fn by_standard_warnings() {
    assert_eq!(ifpdf_color::BY_STANDARD, "pdf.by_standard");
    let standard = [
        Quirks::ORDER3_ENCODE,
        Quirks::BOUNDARY,
        Quirks::DOMAIN4,
        Quirks::RANGE,
        Quirks::NOT_BOOL,
    ];
    for flag in standard {
        let (code, text) = flag.warning().expect("warning");
        assert_eq!(code, ifpdf_color::BY_STANDARD, "{flag:?}");
        assert!(
            text.starts_with("by the standard (ISO 32000-1 §") && text.contains("): "),
            "{flag:?}: {text}"
        );
    }
    for flag in [
        Quirks::NO_EXPONENT,
        Quirks::EIGHT_LETTERS,
        Quirks::BOOL_INT,
        Quirks::BARE_IF,
    ] {
        let (code, _) = flag.warning().expect("warning");
        assert!(
            !matches!(code, "pdf.by_standard" | "pdf.gs_limit"),
            "{flag:?}: {code}"
        );
    }
}

/// The 'std.' rollbacks (A2) on invalid input: a type 2 without `/N`, an operator of 8 letters.
#[test]
fn readings_and_standard_rollbacks() {
    let f11 = parse(t2(""), Reading::Gs).expect("function");
    assert!(f11.quirks().contains(Quirks::NO_EXPONENT));
    assert!(
        parse(t2(""), Reading::Standard).is_err(),
        "type 2 without /N (std.)"
    );

    let f16 = parse(t4("{ 3 mul abcdefgh 3 div 0 0 0 }"), Reading::Gs).expect("function");
    assert!(f16.quirks().contains(Quirks::EIGHT_LETTERS));
    assert!(
        parse(t4("{ 3 mul abcdefgh 3 div 0 0 0 }"), Reading::Standard).is_err(),
        "an operator of 8 letters (std.)"
    );
    // An operator of 7 letters is a creation error in gs too (§3.4).
    assert!(parse(t4("{ 3 mul abcdefg 3 div 0 0 0 }"), Reading::Gs).is_err());
}

/// §3.1 item 5: at φ = 0 the neighbouring sample is not read — `/Size [2]` with exactly two
/// samples, an input at the right edge of `/Domain` gives the last sample.
#[test]
fn zero_phase_reads_no_neighbour() {
    let function = parse(sampled(&[2], 8, &[10, 200], 1, ""), Reading::Gs).expect("function");
    let mut out = [0f32; 1];
    function
        .eval(&[1.0], &mut out, Reading::Gs)
        .expect("evaluation");
    let mut last = [0f32; 1];
    // The same sample directly: a function of one node.
    let single = parse(sampled(&[1], 8, &[200], 1, ""), Reading::Gs).expect("function");
    single
        .eval(&[0.0], &mut last, Reading::Gs)
        .expect("evaluation");
    assert_eq!(out, last);
}

/// `/Order 1` with 5 inputs, where the recursion runs, against its samples' own rule: a linear form
/// of the node is itself between the nodes. Every number is a quarter below 2^8, so the values are
/// exact.
#[test]
fn five_inputs_follow_a_linear_form() {
    let sizes = [2usize, 3, 4, 5, 6];
    let factors = [7usize, 11, 13, 17, 19];
    let nodes: usize = sizes.iter().product();
    // The first input changes fastest (ISO 32000-2, 7.10.2).
    let samples: Vec<u8> = (0..nodes)
        .map(|node| {
            let mut rest = node;
            let form = sizes.iter().zip(factors).map(|(size, factor)| {
                let at = rest % size;
                rest /= size;
                at * factor
            });
            u8::try_from(form.sum::<usize>()).expect("a sample of 8 bits")
        })
        .collect();
    let list = |f: &dyn Fn(usize) -> String| sizes.map(f).join(" ");
    let dict = format!(
        "/FunctionType 0 /Order 1 /Domain [{}] /Size [{}] /BitsPerSample 8 /Range [0 255] \
         /Decode [0 255]",
        list(&|size| format!("0 {}", size - 1)),
        list(&|size| size.to_string()),
    );
    let function = parse(stream(&dict, &samples), Reading::Gs).expect("function");
    // Points on quarters of a step: 5 × 9 × 13 × 17 × 21 of them, every 101st.
    let quarters: usize = sizes.iter().map(|size| 4 * (size - 1) + 1).product();
    for point in (0..quarters).step_by(101) {
        let mut rest = point;
        let input = sizes.map(|size| {
            let steps = 4 * (size - 1) + 1;
            let at = rest % steps;
            rest /= steps;
            at as f32 / 4.0
        });
        let form: f32 = input.iter().zip(factors).map(|(x, f)| x * f as f32).sum();
        let mut out = [0f32; 1];
        function
            .eval(&input, &mut out, Reading::Gs)
            .expect("evaluation");
        assert_eq!(out[0], form, "{input:?}");
    }
}

/// An input whose position is not a number (0 / 0 of a `/Domain` of one point) makes the evaluation
/// a fault of the same kind for 2 and for 40 inputs, and at once: its two branches are not walked,
/// for an input of size 1 they are not in the cost. An `/Encode` whose width overflows gives a
/// position, on the one node of its input, at that cost.
#[test]
fn position_that_is_no_number_walks_no_nodes() {
    let wide = format!("3{0}.0 -3{0}.0", "0".repeat(38));
    let sample = 7.0 / 255.0;
    for (domain, encode, want) in [
        ("0 0", None, Err(Fault::NotFinite)),
        ("0 1", Some(wide), Ok(sample)),
    ] {
        // The size of the first input: with 1 for all, `/Order 3` is taken as `/Order 1`.
        for (order, first) in [(1, 1u32), (3, 4)] {
            let costs = [2usize, 4, 40].map(|m| {
                let ones = m - 1;
                let encode = encode.as_ref().map_or(String::new(), |wide| {
                    format!(
                        "/Encode [0 {}{}]",
                        first - 1,
                        format!(" {wide}").repeat(ones)
                    )
                });
                let dict = format!(
                    "/FunctionType 0 /Order {order} /Domain [0 1{}] /Size [{first}{}] \
                     /BitsPerSample 8 /Range [0 1] {encode}",
                    format!(" {domain}").repeat(ones),
                    " 1".repeat(ones),
                );
                let samples = vec![7u8; first as usize];
                let function = parse(stream(&dict, &samples), Reading::Gs).expect("function");
                let mut out = [0f32; 1];
                let answer = function.eval(&vec![0.0; m], &mut out, Reading::Gs);
                assert_eq!(answer.map(|_| out[0]), want, "{dict}");
                function.cost()
            });
            assert_eq!(costs, [costs[0]; 3], "order {order}");
        }
    }
}

/// F5: `/Order 3` with Size 2 — a straight line, like `/Order 1`.
#[test]
fn cubic_of_two_nodes_is_linear() {
    let samples = c_only(&[13, 241]);
    let linear = parse(sampled(&[2], 8, &samples, 4, ""), Reading::Gs).expect("function");
    let cubic = parse(sampled(&[2], 8, &samples, 4, "/Order 3"), Reading::Gs).expect("function");
    for k in 0..=1000 {
        let x = k as f32 / 1000.0;
        let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
        linear.eval(&[x], &mut a, Reading::Gs).expect("evaluation");
        cubic.eval(&[x], &mut b, Reading::Gs).expect("evaluation");
        assert!(
            (a[0] - b[0]).abs() <= 1e-6,
            "x = {x}: {} and {}",
            a[0],
            b[0]
        );
    }
}

/// §3.4: in float `t + 2²⁴ − 2²⁴` = 0 at t ∈ (0, 1), in double it would be t.
#[test]
fn calculator_is_float() {
    let function = parse(t4("{ 16777216 add 16777216 sub 0 0 0 }"), Reading::Gs).expect("function");
    for k in 1..100 {
        let mut out = [1f32; 4];
        function
            .eval(&[k as f32 / 100.0], &mut out, Reading::Gs)
            .expect("evaluation");
        assert_eq!(out[0], 0.0);
    }
}

/// `bitshift`: to the right — a logical shift (252 right by 1 = 126, C 32381).
#[test]
fn bitshift() {
    let shifted = c16(t4("{ pop 252 -1 bitshift 255 div 0 0 0 }"), "0.5");
    let direct = c16(t4("{ pop 126 255 div 0 0 0 }"), "0.5");
    assert_eq!((shifted, direct), (32381, 32381));
    let left = parse(t4("{ pop 1 3 bitshift 0 0 0 }"), Reading::Gs).expect("function");
    let mut out = [0f32; 4];
    left.eval(&[0.0], &mut out, Reading::Gs)
        .expect("evaluation");
    assert_eq!(out[0], 8.0);
    // 15 — beyond `/Range` [−10, 10] of `t4`: its own `/Range` is wider (S3 would clamp).
    let logical = parse(
        calc("{ pop -1 -28 bitshift 0 0 0 }", "-100 100 0 1 0 1 0 1"),
        Reading::Gs,
    )
    .expect("function");
    logical
        .eval(&[0.0], &mut out, Reading::Gs)
        .expect("evaluation");
    assert_eq!(out[0], 15.0);
    let far = parse(t4("{ pop 1 32 bitshift 0 0 0 }"), Reading::Gs).expect("function");
    far.eval(&[0.0], &mut out, Reading::Gs).expect("evaluation");
    assert_eq!(out[0], 0.0);
}

/// Each evaluation error of §2.3 item 5 and §3.4 — its own kind.
#[test]
fn faults_are_distinct() {
    let cases = [
        ("{ 0 div 0 0 0 }", Fault::DivideByZero),
        ("{ pop 1 0 idiv 0 0 0 }", Fault::DivideByZero),
        ("{ neg sqrt 0 0 0 }", Fault::Undefined),
        ("{ pop 0 0 0 }", Fault::FewResults),
        ("{ pop true 0 0 0 }", Fault::BoolResult),
        ("{ true add 0 0 0 }", Fault::Type),
        ("{ pop pop 0 0 0 0 }", Fault::StackUnderflow),
        ("{ 10 copy 0 0 0 }", Fault::Range),
    ];
    for (program, fault) in cases {
        let function = parse(t4(program), Reading::Gs).expect(program);
        let mut out = [0f32; 4];
        assert_eq!(
            function.eval(&[0.5], &mut out, Reading::Gs),
            Err(fault),
            "{program}"
        );
    }
    // The stack larger than 256.
    let deep = format!("{{ {} }}", "dup ".repeat(256));
    let function = parse(t4(&deep), Reading::Gs).expect("function");
    let mut out = [0f32; 4];
    assert_eq!(
        function.eval(&[0.5], &mut out, Reading::Gs),
        Err(Fault::StackOverflow)
    );
    // `ln 0` — −∞ without an error, as in gs (§3.4; the standard §7.10.5.2 — an error: broken
    // input, case 2, `pdf.content`); `/Range` [−10, 10] does not clamp it, the clamp is in the
    // alternate.
    let ln = parse(t4("{ pop 0 ln 0 0 0 }"), Reading::Gs).expect("function");
    let quirks = ln.eval(&[0.5], &mut out, Reading::Gs).expect("ln 0");
    assert_eq!(out[0], f32::NEG_INFINITY);
    assert!(quirks.contains(Quirks::INFINITE));
    assert!(!quirks.contains(Quirks::RANGE));
}

/// Creation errors (§2.3 item 5, §3.1, F1, F2).
#[test]
fn creation_errors() {
    let bad_bits = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 3",
        &[0, 0],
    );
    assert!(parse(bad_bits, Reading::Gs).is_err(), "bps 3");
    let order = sampled(&[2], 8, &[0, 255], 1, "/Order 2");
    assert!(parse(order, Reading::Gs).is_err(), "/Order 2");
    let sub = |c0: &str, c1: &str| {
        format!("<</FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1>>")
    };
    let (g1, g2, g3) = (
        sub("0 0 0 0", "0.2 0 0 0"),
        sub("0.8 0 0 0", "1 0 0 0"),
        sub("0.4 0 0 0", "0.6 0 0 0"),
    );
    // F1: the lengths of /Bounds, /Encode, /Functions do not agree.
    let stitch = |functions: &str, bounds: &str, encode: &str| {
        format!("<</FunctionType 3 /Domain [0 1] /Functions [{functions}] /Bounds [{bounds}] /Encode [{encode}]>>")
            .into_bytes()
    };
    let pair = format!("{g1} {g2}");
    let broken = [
        stitch(&pair, "", "0 1 0 1"),
        stitch(&pair, "0.3 0.6", "0 1 0 1"),
        stitch(&pair, "0.5", "0 1 0"),
        stitch(&pair, "0.5", "0 1 0 1 0 1"),
        stitch(&g1, "0.5", "0 1 0 1"),
        stitch(&format!("{g1} {g2} {g3}"), "0.5", "0 1 0 1"),
    ];
    for (index, body) in broken.into_iter().enumerate() {
        assert!(parse(body, Reading::Gs).is_err(), "F1 No. {index}");
    }
    // F2: the lengths of /C0 and /C1 differ, including one key missing at n > 1.
    let exponential =
        |keys: &str| format!("<</FunctionType 2 /Domain [0 1] {keys} /N 1>>").into_bytes();
    for keys in [
        "/C0 [0.1] /C1 [0.9 0 0 0]",
        "/C0 [0.1 0 0 0] /C1 [0.9]",
        "/C1 [0.9 0.5 0 0]",
        "/C0 [0.1 0.5 0 0]",
        "/C0 [0.1 0 0] /C1 [0.9 0 0 0]",
    ] {
        assert!(parse(exponential(keys), Reading::Gs).is_err(), "F2 {keys}");
    }
    assert!(
        parse(exponential(""), Reading::Gs).is_ok(),
        "defaults /C0 [0] /C1 [1]"
    );
}

/// S3, ISO 32000-1 §7.10.1, Table 38: 'Output values outside the declared range shall be clipped' —
/// its own `/Range` of type 3 and type 4 clamps the output under any reading. The gs measurement
/// F1: does not clamp (a type 3 with `/Range [0 0.5 …]` at 0.7 gives f₂ > 0.5).
#[test]
fn own_range_clips() {
    let t3_range = String::from_utf8(t3()).expect("text").replace(
        "/Domain [0 1] /Bounds",
        "/Domain [0 1] /Range [0 0.5 0 1 0 1 0 1] /Bounds",
    );
    // A type 4 with a narrow `/Range` at the first output: the same program that yields 0.7.
    let t4_range = calc("{ pop 0.7 0 0 0 }", "0 0.5 0 1 0 1 0 1");
    for (name, body) in [("тип 3", t3_range.into_bytes()), ("тип 4", t4_range)] {
        let function = parse(body, Reading::Gs).expect("function");
        for reading in [Reading::Gs, Reading::Standard] {
            let mut out = [0f32; 4];
            let quirks = function
                .eval(&[gs("0.7")], &mut out, reading)
                .expect("evaluation");
            assert_eq!(out[0], 0.5, "{name} {reading:?}");
            assert!(quirks.contains(Quirks::RANGE), "{name} {reading:?}");
        }
    }
    // The lower bound: −0.5 with `/Range [0 1 …]` — 0.
    let low = parse(calc("{ pop -0.5 0 0 0 }", "0 1 0 1 0 1 0 1"), Reading::Gs).expect("function");
    let mut out = [0f32; 4];
    let quirks = low.eval(&[0.5], &mut out, Reading::Gs).expect("evaluation");
    assert_eq!(out[0], 0.0);
    assert!(quirks.contains(Quirks::RANGE));
    // An inverted `/Range` (Table 38 requires min ≤ max) — broken input; gs complains and does not
    // build the space: rule (3) — a function creation error, as with an inverted `/Domain`.
    //
    let reversed3 = String::from_utf8(t3())
        .expect("text")
        .replace(
            "/Domain [0 1] /Bounds",
            "/Domain [0 1] /Range [0.5 0 0 1 0 1 0 1] /Bounds",
        )
        .into_bytes();
    let sampled = t0l("");
    let key: &[u8] = b"/Range [0 1 0 1 0 1 0 1]";
    let at = sampled
        .windows(key.len())
        .position(|window| window == key)
        .expect("/Range of type 0");
    let mut reversed0 = sampled[..at].to_vec();
    reversed0.extend_from_slice(b"/Range [0.6 0.2 0 1 0 1 0 1]");
    reversed0.extend_from_slice(&sampled[at + key.len()..]);
    for (name, body) in [
        ("тип 0", reversed0),
        ("тип 2", t2("/N 1 /Range [0.6 0.2 0 1 0 1 0 1]")),
        ("тип 3", reversed3),
        ("тип 4", calc("{ pop 0.7 0 0 0 }", "0.5 0 0 1 0 1 0 1")),
    ] {
        assert!(parse(body, Reading::Gs).is_err(), "{name}");
    }
    // Within `/Range` — no clamp and no oddity.
    let function =
        parse(calc("{ pop 0.3 0 0 0 }", "0 0.5 0 1 0 1 0 1"), Reading::Gs).expect("function");
    let mut out = [0f32; 4];
    let quirks = function
        .eval(&[0.5], &mut out, Reading::Gs)
        .expect("evaluation");
    assert_eq!(out[0], 0.3);
    assert!(!quirks.contains(Quirks::RANGE));
}

/// ISO 32000-2 7.10.5.2, 7.3.3: a number of a program is read whole, with its sign, in both
/// readings; an integer beyond 32 bits is a real of its value. The numbers are those of the measure
/// `s458_calc`, where gs differs in each: the note. Catches a valid number cut, refused, wrapped or
/// read as 0.
#[test]
fn long_number_tokens() {
    for (text, expected, noted) in [
        ("0000000000000001", 1.0, false),
        ("-1 neg", 1.0, false),
        ("2147483647 2147483647.0 div", 1.0, false),
        ("0.25000000000000000000", 0.25, true),
        ("000000000000000.5", 0.5, true),
        ("00000000000000000.5", 0.5, true),
        ("+0.5", 0.5, true),
        ("00000000000000001", 1.0, true),
        ("+1", 1.0, true),
        ("0.000000000000005 100000000000000.0 mul", 0.5, true),
        ("99999999999 200000000000.0 div", 0.5, true),
        (
            "100000000000000000000 200000000000000000000.0 div",
            0.5,
            true,
        ),
    ] {
        for reading in [Reading::Gs, Reading::Standard] {
            let function = parse(t4(&format!("{{ pop {text} 0 0 0 }}")), reading)
                .unwrap_or_else(|e| panic!("{text}, {reading:?}: {e:?}"));
            let mut out = [0f32; 4];
            function
                .eval(&[0.5], &mut out, reading)
                .expect("evaluation");
            assert!((out[0] - expected).abs() < 1e-6, "{text}: {}", out[0]);
            assert_eq!(
                function.quirks().contains(Quirks::LONG_NUMBER),
                noted,
                "{text}"
            );
        }
    }
    for text in ["1+", "+", "+-1", "++1"] {
        assert!(
            parse(t4(&format!("{{ pop {text} 0 0 0 }}")), Reading::Gs).is_err(),
            "{text}"
        );
    }
    let (code, _) = Quirks::LONG_NUMBER.warning().expect("warning");
    assert_eq!(code, ifpdf_color::BY_STANDARD);
}

/// S4, ISO 32000-1 §7.10.1, Table 38: 'Input values outside the declared domain shall be clipped' —
/// a type 4 input beyond `/Domain` is clamped under any reading, as with type 2 (the same input and
/// the same mapping x → C). The gs measurement F4: type 4 does not clamp (C 52428 at 0.8).
#[test]
fn calculator_domain_clamped() {
    let body = stream(
        &format!("/FunctionType 4 /Domain [0 0.5] /Range [{CMYK}]"),
        b"{ 0 0 0 }",
    );
    let exponential =
        b"<</FunctionType 2 /Domain [0 0.5] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>".to_vec();
    let exponential = parse(exponential, Reading::Gs).expect("function");
    let mut out = [0f32; 4];
    exponential
        .eval(&[gs("0.8")], &mut out, Reading::Gs)
        .expect("evaluation");
    let clamped = out[0];
    let function = parse(body, Reading::Gs).expect("function");
    for reading in [Reading::Gs, Reading::Standard] {
        let quirks = function
            .eval(&[gs("0.8")], &mut out, reading)
            .expect("evaluation");
        assert_eq!(out[0], clamped, "{reading:?}");
        assert!(quirks.contains(Quirks::DOMAIN4), "{reading:?}");
    }
    let quirks = function
        .eval(&[gs("0.3")], &mut out, Reading::Gs)
        .expect("evaluation");
    assert_eq!(out[0], gs("0.3"));
    assert!(!quirks.contains(Quirks::DOMAIN4));
}

/// The work estimate as relations: an input adds its nodes, 2 times at `/Order 1` and 4 times at
/// `/Order 3`, and one of size 1 none; type 2 pays its power once whatever the number of outputs;
/// type 3 adds a call to its largest subfunction; the operators of type 4 count in every branch, a
/// dear one more than a cheap one. A call of any type is the same amount, that of an empty
/// program.
#[test]
fn costs() {
    let cost = |body: Vec<u8>| parse(body, Reading::Gs).expect("function").cost();
    let call = cost(calc("{ }", "0 1"));
    let table = |size: &[u32], extra: &str| {
        let nodes = size.iter().product::<u32>() as usize;
        cost(sampled(size, 8, &vec![0; nodes], 1, extra)) - call
    };
    let one = table(&[4], "");
    assert_eq!(table(&[4, 4, 4], ""), 4 * one);
    assert_eq!(table(&[1, 4, 1, 1], ""), one);
    let cubic = table(&[4], "/Order 3");
    assert_eq!(cubic, 2 * one);
    assert_eq!(table(&[4, 4, 4], "/Order 3"), 16 * cubic);

    let power = |n: &str, outputs: usize| {
        let list = |value: &str| vec![value; outputs].join(" ");
        format!(
            "<</FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {n}>>",
            list("0"),
            list("1")
        )
    };
    let two = |n: &str, outputs: usize| cost(power(n, outputs).into_bytes());
    assert!(two("2.2", 1) > two("1", 1));
    assert_eq!(two("2.2", 1) - two("1", 1), two("2.2", 8) - two("1", 8));
    assert_eq!(two("1", 8) - two("1", 4), 4 * (two("1", 2) - two("1", 1)));

    let parts = [power("1", 4), power("2.2", 4), power("1", 4)].join(" ");
    let stitched = format!(
        "<</FunctionType 3 /Domain [0 1] /Bounds [0.3 0.6] /Encode [0 1 0 1 0 1] \
         /Functions [{parts}]>>"
    );
    assert_eq!(cost(stitched.into_bytes()), two("2.2", 4) + call);

    let program = |text: &str| cost(calc(&format!("{{ {text} }}"), "0 1")) - call;
    assert_eq!(
        program("dup 0.5 gt { pop 1 } { pop 0 } ifelse"),
        program("dup dup dup pop pop pop dup pop")
    );
    let times = |operator: &str, n: usize| program(&operator.repeat(n));
    assert_eq!(times("abs ", 100), 100 * times("abs ", 1));
    assert!(times("sin ", 100) > times("add ", 100));
    assert!(times("exp ", 100) > times("add ", 100));
}

/// `if`, `ifelse`, comparisons and stack operators.
#[test]
fn calculator_control() {
    let function = parse(
        t4("{ dup 0.5 gt { pop 1 } { pop 0 } ifelse dup 1 eq { 0.25 } { 0.75 } ifelse 0 0 }"),
        Reading::Gs,
    )
    .expect("function");
    let mut out = [0f32; 4];
    function
        .eval(&[0.7], &mut out, Reading::Gs)
        .expect("evaluation");
    assert_eq!(&out[..2], &[1.0, 0.25]);
    function
        .eval(&[0.3], &mut out, Reading::Gs)
        .expect("evaluation");
    assert_eq!(&out[..2], &[0.0, 0.75]);
    // A procedure not before `if` — a creation error.
    assert!(parse(t4("{ { 1 } 0 0 0 0 }"), Reading::Gs).is_err());
}

/// S5, ISO 32000-1 §7.10.5.1: the type 4 operators — as in PostScript, `not` of a boolean — logical
/// negation; so under any reading. The gs measurement V2: a boolean is the integer 0/1, `not` is
/// bitwise, the condition is 'not 0'; `true not` — true. Where gs would decide otherwise — the
/// oddity `NOT_BOOL`. The gs column is the output of the measurement, the standard column is the
/// logic.
#[test]
fn calculator_not_of_bool() {
    for (program, gs, standard) in [
        ("true not", 1.0, 0.0),
        ("false not", 1.0, 1.0),
        ("true not not", 1.0, 1.0),
        ("false not not", 0.0, 0.0),
        ("true not false eq", 0.0, 1.0),
        ("false not true eq", 0.0, 1.0),
        ("true not true ne", 1.0, 1.0),
        ("true not true and", 0.0, 0.0),
        ("true not false or", 1.0, 0.0),
        ("false not true xor", 1.0, 0.0),
        ("1 2 lt not", 1.0, 0.0),
        ("0.9 0.7 gt not", 1.0, 0.0),
        ("0.5 0.7 gt not", 1.0, 1.0),
    ] {
        let body = t4(&format!("{{ pop {program} {{ 1 }} {{ 0 }} ifelse 0 0 0 }}"));
        for reading in [Reading::Gs, Reading::Standard] {
            let function = parse(body.clone(), reading).expect("function");
            let mut out = [0f32; 4];
            let quirks = function
                .eval(&[0.5], &mut out, reading)
                .expect("evaluation");
            assert_eq!(out[0], standard, "{program} {reading:?}");
            // The oddity — only where gs differs from the negation.
            let odd = program.contains("not") && gs != standard;
            assert_eq!(
                quirks.contains(Quirks::NOT_BOOL),
                odd,
                "{program} {reading:?}"
            );
        }
    }
}

/// `eq`, `ne` of a boolean with a number — the evaluation error `Fault::Type` (gs: 'error executing
/// PDF token', the painting is cancelled).
#[test]
fn calculator_bool_with_number_is_type_error() {
    for program in ["true 1 eq", "1 true eq", "true 0 ne"] {
        let body = t4(&format!("{{ pop {program} {{ 1 }} {{ 0 }} ifelse 0 0 0 }}"));
        for reading in [Reading::Gs, Reading::Standard] {
            let function = parse(body.clone(), reading).expect("function");
            let mut out = [0f32; 4];
            assert_eq!(
                function.eval(&[0.5], &mut out, reading),
                Err(Fault::Type),
                "{program} {reading:?}"
            );
        }
    }
}

/// The outcome of the program `{ pop … }` at the tint 0.5 under both readings: the first output or
/// an evaluation error, and the oddities.
fn outcome(program: &str, reading: Reading) -> (Result<f32, Fault>, Quirks) {
    let function = parse(t4(&format!("{{ pop {program} }}")), reading).expect("function");
    let mut out = [0f32; 4];
    match function.eval(&[0.5], &mut out, reading) {
        Ok(quirks) => (Ok(out[0]), quirks | function.quirks()),
        Err(fault) => (Err(fault), function.quirks()),
    }
}

/// `and`, `or`, `xor` of a boolean with an integer: with a boolean below and an integer above gs
/// silently computes over integers — true is 1, `true not` is −2, — the result is a boolean (as an
/// output — an error, in `eq` with a number — an error, with a boolean — a comparison); an integer
/// below and a boolean above, a real with a boolean — an evaluation error (gs: 'error executing PDF
/// token'). The expectation is the output of the measurement; the oddity `BOOL_INT` (`pdf.content`)
/// — only for the accepted ones.
///
#[test]
fn calculator_bool_with_int_on_top() {
    let branch = |b: &str| format!("{b} {{ 1 }} {{ 0 }} ifelse 0 0 0");
    let silent: Vec<(String, f32)> = [
        ("true 1 and", 1.0),
        ("true 0 and", 0.0),
        ("true 2 and", 0.0),
        ("true 3 and", 1.0),
        ("false 1 or", 1.0),
        ("false 0 or", 0.0),
        ("false 2 or", 1.0),
        ("true 0 xor", 1.0),
        ("true 1 xor", 0.0),
        ("true 3 xor", 1.0),
        ("true not 1 and", 0.0),
        ("true not 2 and", 1.0),
        ("false not 1 xor", 1.0),
        ("true 1 and true eq", 1.0),
        ("true 1 and true and", 1.0),
        ("true 0 and 1 or", 1.0),
    ]
    .into_iter()
    .map(|(b, gs)| (branch(b), gs))
    .collect();
    let faults: Vec<(String, Fault)> = [
        ("1 true and", Fault::Type),
        ("1 true or", Fault::Type),
        ("0 true xor", Fault::Type),
        ("2 false or", Fault::Type),
        ("true 1.0 and", Fault::Type),
        ("1.0 true and", Fault::Type),
        ("1.0 1 and", Fault::Type),
        ("true 1 and 1 eq", Fault::Type),
    ]
    .into_iter()
    .map(|(b, fault)| (branch(b), fault))
    .chain(
        [
            ("true 1 and 0 0 0", Fault::BoolResult),
            ("true 3 and 0 0 0", Fault::BoolResult),
            ("true not 3 and 0 0 0", Fault::BoolResult),
            ("true 1 and 0.5 mul 0 0 0", Fault::Type),
            ("true 1 and not 2 add 0 0 0", Fault::Type),
            ("true 1 and 1 bitshift 0.25 mul 0 0 0", Fault::Type),
        ]
        .into_iter()
        .map(|(p, fault)| (p.to_string(), fault)),
    )
    .collect();
    for reading in [Reading::Gs, Reading::Standard] {
        for (program, gs) in &silent {
            let (value, quirks) = outcome(program, reading);
            assert_eq!(value, Ok(*gs), "{program} {reading:?}");
            assert!(quirks.contains(Quirks::BOOL_INT), "{program} {reading:?}");
        }
        for (program, fault) in &faults {
            assert_eq!(outcome(program, reading).0, Err(*fault), "{program}");
        }
    }
}

/// `if`, `ifelse` without procedures (measurement V4): gs silently skips the operator, the stack
/// does not change — the result is the top n values (`… 0.25 0.75 ifelse 0 0 0` — C 0.75); a
/// boolean left on top by the skip — a boolean result error. The oddity `BARE_IF` (`pdf.content`).
/// The wrong forms with procedures (one at `ifelse`, two at `if`, a number between the procedure
/// and `if`) gs paints too, but the engine does not accept them — a creation error.
///
#[test]
fn calculator_bare_if_is_skipped() {
    let skipped = [
        ("1 2 lt not 0.25 0.75 ifelse 0 0 0", 0.75),
        ("0.1 0.2 0.3 0.4 0.5 0.6 0.7 ifelse", 0.4),
        ("0.1 0.2 0.3 0.4 0.5 0.6 0.7 if", 0.4),
        ("ifelse 0.1 0.2 0.3 0.4", 0.1),
        ("if 0.1 0.2 0.3 0.4", 0.1),
        ("0.1 0.2 0.3 0.4 ifelse ifelse", 0.1),
        ("0.1 0.2 0.3 0.4 true { 0.5 0.6 ifelse } if", 0.3),
        ("0.1 0.2 0.3 0.4 true { 0.5 if } { 0.6 } ifelse", 0.2),
        ("true { 0.9 } if if 0 0 0", 0.9),
        ("true { 0.9 } { 0.8 } ifelse ifelse 0 0 0", 0.9),
        ("0.6 ifelse true { 0.9 } if 0 0 0", 0.9),
    ];
    for reading in [Reading::Gs, Reading::Standard] {
        for (program, gs) in skipped {
            let (value, quirks) = outcome(program, reading);
            assert_eq!(value, Ok(gs), "{program} {reading:?}");
            assert!(quirks.contains(Quirks::BARE_IF), "{program} {reading:?}");
        }
        for program in [
            "0.1 0.2 0.3 0.4 true ifelse",
            "0.1 0.2 0.3 0.4 true if",
            "0.1 0.2 0.3 0.4 true ifelse true { 0.9 } if",
        ] {
            assert_eq!(
                outcome(program, reading).0,
                Err(Fault::BoolResult),
                "{program}"
            );
        }
        for program in [
            "true { 0.9 } ifelse 0 0 0",
            "true { 0.9 } { 0.8 } if 0 0 0",
            "0.1 0.2 0.3 0.4 true { 0.9 } 0.5 if",
            "0.1 0.2 0.3 0.4 true { 0.9 } { 0.8 } { 0.7 } ifelse",
            "0.1 0.2 0.3 { 0.9 } 0.4",
        ] {
            let body = t4(&format!("{{ pop {program} }}"));
            assert!(parse(body, reading).is_err(), "{program}");
        }
    }
}

// Repeats of subfunctions ----------

/// A type 3 with one input: `/Functions` — `refs`, the segments j/k and `/Encode` [j/k, (j+1)/k]
/// (the identity on [0, 1]).
fn stitch(refs: &[String]) -> Vec<u8> {
    let k = refs.len();
    let bounds: Vec<String> = (1..k)
        .map(|j| format!("{:.4}", j as f64 / k as f64))
        .collect();
    let encode: Vec<String> = (0..k)
        .flat_map(|j| {
            [
                format!("{:.4}", j as f64 / k as f64),
                format!("{:.4}", (j + 1) as f64 / k as f64),
            ]
        })
        .collect();
    format!(
        "<</FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}]>>",
        refs.join(" "),
        bounds.join(" "),
        encode.join(" ")
    )
    .into_bytes()
}

const LEAF: &[u8] = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>";

/// A tree of `depth` levels with `k` references each; `shared` — all references of a level to one
/// object (object 10 is the root), otherwise each node has its own object.
fn tree(k: usize, depth: usize, shared: bool) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = BTreeMap::new();
    if shared {
        for level in 0..depth {
            let child = 11 + level as u32;
            let refs = vec![format!("{child} 0 R"); k];
            objects.insert(10 + level as u32, stitch(&refs));
        }
        objects.insert(10 + depth as u32, LEAF.to_vec());
        return objects;
    }
    // Own objects: level by level, numbers in a row.
    let mut next = 11u32;
    let mut level = vec![10u32];
    for _ in 0..depth {
        let mut below = Vec::new();
        for &number in &level {
            let children: Vec<u32> = (0..k as u32).map(|j| next + j).collect();
            next += k as u32;
            let refs: Vec<String> = children.iter().map(|c| format!("{c} 0 R")).collect();
            objects.insert(number, stitch(&refs));
            below.extend(children);
        }
        level = below;
    }
    for number in level {
        objects.insert(number, LEAF.to_vec());
    }
    objects
}

fn parse_tree(
    objects: &BTreeMap<u32, Vec<u8>>,
    limits: &Limits,
) -> Result<Result<Function, Broken>, Error> {
    let doc = open(file(b"", "<<>>", objects));
    parse_in(&doc, limits, Reading::Gs)
}

/// C outputs on a grid of inputs.
fn outputs(function: &Function) -> Vec<u32> {
    (0..=64)
        .map(|i| {
            let mut out = [0f32; 4];
            function
                .eval(&[i as f32 / 64.0], &mut out, Reading::Gs)
                .expect("evaluation");
            out[0].to_bits()
        })
        .collect()
}

/// A repeated reference to a subfunction takes the parsed object: a tree of 10 references × 8
/// levels (10⁸ leaves from ten objects) is parsed within the `cache` limit of 1 MiB, and the same
/// tree with its own object at each node (3 × 3) is evaluated the same as the shared one. Without
/// the memory of the parsed, parsing 10⁸ nodes hits `cache` (the rollback fails the test).
#[test]
fn shared_subfunctions_parse_once() {
    let limits = Limits {
        cache: 1 << 20,
        ..Limits::default()
    };
    let big = parse_tree(&tree(10, 8, true), &limits)
        .expect("within the limit")
        .expect("function");
    assert!(big.memory() < 1 << 16, "parse memory {}", big.memory());
    let mut out = [0f32; 4];
    big.eval(&[0.5], &mut out, Reading::Gs).expect("evaluation");
    assert_eq!(alternate_c(out[0]), 32767);
    let shared = parse_tree(&tree(3, 3, true), &limits)
        .expect("within the limit")
        .expect("function");
    let own = parse_tree(&tree(3, 3, false), &limits)
        .expect("within the limit")
        .expect("function");
    assert_eq!(outputs(&shared), outputs(&own));
    assert_eq!(shared.cost(), own.cost());
    assert!(shared.memory() < own.memory());
}

/// A repeat of a subfunction deeper than the first time — the same depth limit as for a new parse:
/// X of height 2 first at depth 1, then at depth 3 with `function_depth` 4.
#[test]
fn shared_subfunction_keeps_depth_limit() {
    let limits = Limits {
        function_depth: 4,
        ..Limits::default()
    };
    // 10 — the root [X, B]; B → C → X; X (20) → 21 → leaf 22.
    let with_x = |x_number: u32| {
        let mut objects = BTreeMap::new();
        objects.insert(10, stitch(&["20 0 R".into(), "11 0 R".into()]));
        objects.insert(11, stitch(&["12 0 R".into()]));
        objects.insert(12, stitch(&[format!("{x_number} 0 R")]));
        objects.insert(20, stitch(&["21 0 R".into()]));
        objects.insert(21, stitch(&["22 0 R".into()]));
        objects.insert(22, LEAF.to_vec());
        objects
    };
    // A shared X and X with its own object (30 → 31 → 32 — a copy of 20 → 21 → 22).
    let shared = with_x(20);
    let mut own = with_x(30);
    own.insert(30, stitch(&["31 0 R".into()]));
    own.insert(31, stitch(&["32 0 R".into()]));
    own.insert(32, LEAF.to_vec());
    for objects in [&shared, &own] {
        match parse_tree(objects, &limits) {
            Err(Error::Limit {
                what: "function_depth",
                need,
                limit: 4,
            }) => assert_eq!(need, 5),
            other => panic!("depth limit expected, got {other:?}"),
        }
    }
}

/// The parse memory estimate is checked before each new node: a type 3 of 10,000 own (embedded)
/// subfunctions with `cache` 64 KiB — `Limit` `cache` at parsing (without the check the parse
/// reaches the end).
#[test]
fn parse_budget_counts_inline_nodes() {
    let limits = Limits {
        cache: 64 << 10,
        ..Limits::default()
    };
    let leaves = vec![String::from_utf8(LEAF.to_vec()).expect("text"); 10_000];
    let mut objects = BTreeMap::new();
    objects.insert(10, stitch(&leaves));
    match parse_tree(&objects, &limits) {
        Err(Error::Limit { what: "cache", .. }) => {}
        other => panic!("cache limit expected, got {other:?}"),
    }
}

// The work of type 0 ----------

/// The work of type 0 beside its call grows with the number of outputs, and by the same step with
/// each step of reading a sample (a bitwise read with a width that is not a multiple of a byte — a
/// step per bit, otherwise a step per byte): the evaluation has its own walk of the nodes for each output (the rollback '2^m
/// without outputs and reading' fails the test).
#[test]
fn sampled_cost_counts_outputs_and_reads() {
    let call = parse(calc("{ }", "0 1"), Reading::Gs)
        .expect("function")
        .cost();
    let cost = |bits: u8, outputs: usize| {
        let samples = vec![0u32; 8 * outputs];
        parse(
            sampled(&[2, 2, 2], bits, &samples, outputs, ""),
            Reading::Gs,
        )
        .expect("function")
        .cost()
            - call
    };
    let one = cost(8, 1);
    assert_eq!(cost(8, 4), 4 * one);
    assert_eq!(cost(8, 64), 64 * one);
    let step = cost(16, 1) - one;
    // A step at each of the 2^3 nodes.
    assert_eq!(step, 8);
    // Read steps: 1, 2, 4, 12 bit — per bit; 8, 16, 24, 32 — per byte.
    for (bits, steps) in [(1, 1), (2, 2), (4, 4), (12, 12), (16, 2), (24, 3), (32, 4)] {
        assert_eq!(cost(bits, 1), one + (steps - 1) * step, "{bits} bit");
    }
    // `/Order 3`: 4^m nodes per output.
    let cubic = parse(
        sampled(&[3, 3, 3], 8, &vec![0; 27 * 4], 4, "/Order 3"),
        Reading::Gs,
    )
    .expect("function")
    .cost();
    assert_eq!(cubic - call, 4 * 8 * one);
}

/// The work of type 0 in colour conversion: a DeviceCMYK alternate from a function with 4 outputs,
/// 1 bit — one evaluation costs 2 nodes × 4 outputs and a call; with `function_ops` one less, the very first
/// painting gives `Limit` before the evaluation.
#[test]
fn sampled_outputs_reach_function_ops() {
    let mut objects = BTreeMap::new();
    objects.insert(10, sampled(&[2], 1, &[1, 0, 1, 0, 0, 1, 0, 1], 4, ""));
    let bytes = file(
        b"/X cs 0.5 scn 0 0 1 1 re f",
        "<</ColorSpace <</X [/Separation /Non /DeviceCMYK 10 0 R]>>>>",
        &objects,
    );
    let mut options = ifpdf_color::Options::default();
    let one = parse(sampled(&[2], 1, &[0; 8], 4, ""), Reading::Gs)
        .expect("function")
        .cost();
    assert_eq!(one, 16 + 2 * 4 * 5);
    options.limits.function_ops = one;
    let cell = common::cells::cell_of(bytes.clone(), &options).expect("within the limit");
    assert_eq!(cell.painted, [ifpdf_color::Painted::Ink]);
    options.limits.function_ops = one - 1;
    match common::cells::cell_of(bytes, &options) {
        Err(Error::Limit {
            what: "function_ops",
            need,
            limit,
        }) => assert_eq!((need, limit), (one, one - 1)),
        other => panic!("function_ops limit expected, got {other:?}"),
    }
}

/// A copy of the function stream without a filter chain (no `/Filter`, `null`, `[]`, `null` by
/// reference — `ifpdf-cos` returns the data as is and does not charge) counts into `decoded`. A
/// type 3 of two subfunctions with 100 bytes of data (type 0) and 60 bytes of program (type 4)
/// each: with a remainder equal to the sum, both are parsed, with a remainder one byte less the
/// second gives `Limit decoded`.
#[test]
fn raw_function_streams_are_charged() {
    let kinds = [
        (
            "тип 0",
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [100] /BitsPerSample 8",
            vec![7u8; 100],
        ),
        (
            "тип 4",
            "/FunctionType 4 /Domain [0 1] /Range [0 1]",
            format!("{{ {} }}", "dup pop ".repeat(7)).into_bytes(),
        ),
    ];
    for (kind, dict, data) in kinds {
        let total = 2 * data.len();
        for filter in ["", "/Filter null", "/Filter []", "/Filter 30 0 R"] {
            let mut objects = BTreeMap::new();
            objects.insert(
                10,
                b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R] /Bounds [0.5] \
                  /Encode [0 1 0 1]>>"
                    .to_vec(),
            );
            for id in [11, 12] {
                objects.insert(id, stream(&format!("{dict} {filter}"), &data));
            }
            objects.insert(30, b"null".to_vec());
            let doc = open(file(b"", "<<>>", &objects));
            let limits = |decoded| Limits {
                decoded,
                ..Limits::default()
            };
            assert!(
                matches!(parse_in(&doc, &limits(total), Reading::Gs), Ok(Ok(_))),
                "{kind}, '{filter}': remainder {total}"
            );
            match parse_in(&doc, &limits(total - 1), Reading::Gs) {
                Err(Error::Limit { what, .. }) => {
                    assert_eq!(what, "decoded", "{kind}, «{filter}»")
                }
                other => panic!("{kind}, '{filter}': remainder {} — {other:?}", total - 1),
            }
        }
    }
}

/// A type 4 program is read with a budget min(`function_bytes` + 1, the remainder of `decoded`) — a
/// short program does not hit a remainder smaller than `function_bytes`, and a program longer than
/// the remainder gives `Limit decoded`, not a truncated text. A stream without a filter and Flate.
///
#[test]
fn calculator_budget_is_left_decoded() {
    let program = format!("{{ {} }}", "dup pop ".repeat(7)).into_bytes();
    assert_eq!(program.len(), 60);
    for filter in ["", "/Filter /FlateDecode"] {
        let data = if filter.is_empty() {
            program.clone()
        } else {
            zlib_stored(&program)
        };
        let doc = with_object(stream(
            &format!("/FunctionType 4 /Domain [0 1] /Range [0 1] {filter}"),
            &data,
        ));
        let limits = |decoded| Limits {
            decoded,
            ..Limits::default()
        };
        assert!(
            matches!(parse_in(&doc, &limits(1000), Reading::Gs), Ok(Ok(_))),
            "'{filter}': remainder 1000"
        );
        match parse_in(&doc, &limits(50), Reading::Gs) {
            Err(Error::Limit {
                what: "decoded", ..
            }) => {}
            other => panic!("'{filter}': remainder 50 — {other:?}"),
        }
    }
}

/// A zlib stream of one stored block (RFC 1950, RFC 1951 §3.2.4).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01, 0x01];
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// A table of 70,000 PNG rows of one sample each is read whole: the filter byte of each row (ISO
/// 32000-2, 7.4.4.4) is no sample and does not count as an excess over the table.
#[test]
fn predictor_rows_of_one_sample() {
    const ROWS: usize = 70_000;
    let sample = |row: usize| (row % 251) as u8;
    // PNG None for each row: a zero, then the sample. Stored Flate blocks hold 65,535 bytes.
    let rows: Vec<u8> = (0..ROWS).flat_map(|row| [0, sample(row)]).collect();
    let mut data = vec![0x78, 0x01];
    let blocks = rows.chunks(65_535).count();
    for (index, block) in rows.chunks(65_535).enumerate() {
        let stored = zlib_stored(block);
        data.push(u8::from(index + 1 == blocks));
        data.extend_from_slice(&stored[3..stored.len() - 4]);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &rows {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    data.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let parms = "<< /Predictor 15 /Colors 1 /BitsPerComponent 8 /Columns 1 >>";
    for (filter, parms) in [
        ("/FlateDecode", parms.to_string()),
        ("[/FlateDecode]", format!("[{parms}]")),
    ] {
        let doc = with_object(stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [{ROWS}] /BitsPerSample 8 \
                 /Filter {filter} /DecodeParms {parms}"
            ),
            &data,
        ));
        let function = parse_in(&doc, &Limits::default(), Reading::Gs)
            .expect("no limit")
            .expect("function");
        for row in [0, 1, 34_567, 65_535, 65_600, ROWS - 1] {
            let mut out = [0f32];
            let x = row as f32 / (ROWS - 1) as f32;
            function.eval(&[x], &mut out, Reading::Gs).expect("value");
            // The place of a row of 70,000 in f32 is off by up to 0.01 of a row.
            let want = f32::from(sample(row)) / 255.0;
            assert!((out[0] - want).abs() < 0.02, "{row}: {} {want}", out[0]);
        }
    }
}

/// Whether page 1 of `bytes`, opened with the stop variant of the gs reading and run with the
/// tint check of `target`, stops on the tint of its fill: `Some(true)` a stop, `Some(false)`
/// no note of the kind, `None` anything else.
fn tint_stops(bytes: Vec<u8>, target: ifpdf_color::function::TintTarget) -> Option<bool> {
    let doc = ifpdf_model::Document::open_gs_reading_stop(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("document");
    let mut interpreter = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    interpreter.set_tint_check(ifpdf_color::function::tint_check(Limits::default(), target));
    let page = doc.page(1).expect("page 1").expect("page");
    let outcome = interpreter
        .run(&page, &mut ifpdf_content::NoSink)
        .expect("a run");
    let notes: Vec<_> = outcome
        .repairs
        .iter()
        .filter(|note| note.text.contains("leaves fewer results than outputs"))
        .collect();
    let refused = outcome.features.contains(&ifpdf_content::Feature::GsRepair);
    match notes.as_slice() {
        [] if !refused => Some(false),
        [note] if refused && note.text.ends_with(ifpdf_model::GS_STOP) => Some(true),
        _ => None,
    }
}

/// The tint check stops on a type 4 tint function that leaves fewer results than outputs at the
/// components painted, by the value, not by `/Range`; on a list target only for a colourant of the
/// list; never for the special name `All`, always for a name cut to it. Each row: the space
/// (`/CS0`, function 10), the operands, the target, whether it stops. Catches the evaluation by
/// `/Range` instead of the value, every colourant painted on a list target, the special-name rule
/// by bytes without `cut`.
#[test]
fn tint_check_by_value_and_target() {
    use ifpdf_color::function::TintTarget;
    use ifpdf_model::Name;
    let spot_b = || TintTarget::These([Name::new(b"SpotB".to_vec())].into_iter().collect());
    let short = calc("{ dup dup }", CMYK);
    let by_value = calc("{ dup 0.5 gt { } { dup dup dup } ifelse }", CMYK);
    let two = stream(
        &format!("/FunctionType 4 /Domain [0 1 0 1] /Range [{CMYK}]"),
        b"{ dup }",
    );
    let rows: Vec<(&str, &str, &[u8], TintTarget, bool)> = vec![
        (
            "[/Separation /Spot /DeviceCMYK 10 0 R]",
            "0.7",
            &by_value,
            TintTarget::Every,
            true,
        ),
        (
            "[/Separation /Spot /DeviceCMYK 10 0 R]",
            "0.3",
            &by_value,
            TintTarget::Every,
            false,
        ),
        (
            "[/Separation /Cyan /DeviceCMYK 10 0 R]",
            "0.7",
            &short,
            spot_b(),
            false,
        ),
        (
            "[/Separation /Cyan /DeviceCMYK 10 0 R]",
            "0.7",
            &short,
            TintTarget::Every,
            true,
        ),
        (
            "[/DeviceN [/Cyan /SpotB] /DeviceCMYK 10 0 R]",
            "0.7 0.3",
            &two,
            spot_b(),
            true,
        ),
        (
            "[/Separation /All /DeviceCMYK 10 0 R]",
            "0.7",
            &short,
            TintTarget::Every,
            false,
        ),
        (
            "[/Separation /All#00X /DeviceCMYK 10 0 R]",
            "0.7",
            &short,
            TintTarget::Every,
            true,
        ),
    ];
    let mut wrong = Vec::new();
    for (space, operands, function, target, stops) in rows {
        let content = format!("/CS0 cs {operands} scn 0 0 1 1 re f");
        let objects = [(10, function.to_vec())].into_iter().collect();
        let bytes = file(
            content.as_bytes(),
            &format!("<</ColorSpace <</CS0 {space}>>>>"),
            &objects,
        );
        let got = tint_stops(bytes, target.clone());
        if got != Some(stops) {
            wrong.push(format!("{space} {operands} {target:?}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A tree of type 3 functions, each level ten references to the next, 32 levels deep
/// (`shared_subfunctions` of the bombs, with a cubic table as the leaf): its [`Function::tables`]
/// are those of the leaf, and the answer does not walk the 10³² paths.
#[test]
fn tables_of_shared_subfunctions() {
    let (send, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let tenths = |shift: u32| -> String {
            (0..10)
                .map(|j| format!(" {:.1}", f64::from(j + shift) / 10.0))
                .collect()
        };
        let encode: String = (0..10)
            .map(|j| format!(" {:.1} {:.1}", f64::from(j) / 10.0, f64::from(j + 1) / 10.0))
            .collect();
        let bounds = &tenths(1)[..9 * 4];
        let mut objects = BTreeMap::new();
        for num in 10..42 {
            let refs = format!(" {} 0 R", num + 1).repeat(10);
            let body = format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{refs}] /Bounds [{bounds}] /Encode \
                 [{encode}]>>"
            );
            objects.insert(num, body.into_bytes());
        }
        let leaf = "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [4] /BitsPerSample 8 /Order 3";
        objects.insert(42, stream(leaf, &[0, 85, 170, 255]));
        let doc = open(file(b"", "<<>>", &objects));
        let function = parse_in(&doc, &Limits::default(), Reading::Gs)
            .expect("within the limit")
            .expect("function");
        send.send((function.tables(), function.lattice()))
    });
    let (tables, lattice) = done
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("tables() ends");
    assert_eq!(
        (tables.cubic, tables.cubic_encode, tables.wide, lattice),
        (true, false, false, true)
    );
}

/// The run of a page that sets each of `holders` Separation spaces and paints in it. The tint
/// function of each is `function`; `objects` are the further objects. `stop`: the paint asks for the
/// function, as under the stop variant of the gs reading; otherwise `cs` does.
fn spaces_run(
    holders: usize,
    function: &str,
    objects: &BTreeMap<u32, Vec<u8>>,
    stop: bool,
    items: usize,
) -> Result<usize, ifpdf_model::Error> {
    use ifpdf_color::function::{TintTarget, tint_check, tint_check_faults};
    let listed: String = (0..holders)
        .map(|at| format!("/R{at} [/Separation /S{at} /DeviceGray {function}] "))
        .collect();
    let content: String = (0..holders)
        .map(|at| format!("/R{at} cs 0 0 9 9 re f "))
        .collect();
    let resources = format!("<</ColorSpace <<{listed}>>>>");
    let bytes = file(content.as_bytes(), &resources, objects);
    let doc = match stop {
        true => ifpdf_model::Document::open_gs_reading_stop(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
            ifpdf_model::Repair::off(),
        )
        .expect("document"),
        false => open(bytes),
    };
    let mut options = ifpdf_content::Options::default();
    options.limits.items = items;
    let mut interpreter = ifpdf_content::Interpreter::new(&doc, options)
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(stop);
    let check = if stop { tint_check } else { tint_check_faults };
    interpreter.set_tint_check(check(Limits::default(), TintTarget::Every));
    let page = doc.page(1).expect("page 1").expect("page");
    let outcome = interpreter.run(&page, &mut ifpdf_content::NoSink)?;
    Ok(outcome.spent.items)
}

/// A long array of a tint function counts whole in `Limits::items` at each colour space after the
/// first that goes through it, and a function that the spaces share is gone through once. A page
/// with short arrays is the same but for what the long ones count.
#[test]
fn a_shared_array_of_tint_functions_is_charged() {
    let list = |item: &str, count: usize| format!("[{}]", format!("{item} ").repeat(count));
    let two = "/FunctionType 2 /Domain [0 1] /N 1";
    let three = "/FunctionType 3 /Domain [0 1]";
    // The function and how often it goes through `count` elements.
    let rows = [
        ("/C0", format!("<<{two} /C0 20 0 R>>"), 1),
        ("/C1", format!("<<{two} /C1 20 0 R>>"), 1),
        ("/C0 and /C1", format!("<<{two} /C0 20 0 R /C1 21 0 R>>"), 2),
        ("/Domain", "<</FunctionType 2 /Domain 20 0 R>>".into(), 1),
        ("/Range", format!("<<{two} /Range 20 0 R>>"), 1),
        (
            "/Bounds",
            format!("<<{three} /Functions [] /Bounds 20 0 R>>"),
            1,
        ),
        (
            "/Encode",
            format!("<<{three} /Functions [] /Bounds [] /Encode 20 0 R>>"),
            1,
        ),
        (
            "/Functions",
            format!("<<{three} /Functions 22 0 R /Bounds 23 0 R /Encode 24 0 R>>"),
            4,
        ),
        (
            "a function of a function",
            format!("<<{three} /Functions [<<{two} /C0 20 0 R>>] /Bounds [] /Encode [0 1]>>"),
            1,
        ),
        (
            "a function object of functions",
            format!("<<{three} /Functions [25 0 R] /Bounds [] /Encode [0 1]>>"),
            1,
        ),
        ("one function", "25 0 R".into(), 0),
    ];
    let run = |function: &str, holders, count: usize, stop, items| {
        let mut objects = BTreeMap::new();
        for num in [20, 21] {
            objects.insert(num, list("0", count).into_bytes());
        }
        objects.insert(22, list("26 0 R", count).into_bytes());
        // One number less: the count below takes it for a whole one.
        objects.insert(23, list("0", count - 1).into_bytes());
        objects.insert(24, list("0 1", count).into_bytes());
        let inner = format!("<<{two} /C0 {}>>", list("0", count));
        objects.insert(25, inner.into_bytes());
        objects.insert(26, format!("<<{two}>>").into_bytes());
        spaces_run(holders, function, &objects, stop, items)
    };
    for (name, function, lists) in &rows {
        for stop in [false, true] {
            let more = |holders| {
                let of = |count| run(function, holders, count, stop, 4_000_000).expect("a run");
                of(1_000) - of(32)
            };
            let less = usize::from(*name == "/Functions");
            let each = lists * 1_000 - less;
            // The run reads the object that the spaces name as their function, once.
            let object = if *name == "one function" { 968 } else { 0 };
            let counts = [1, 2, 3, 5].map(more).map(|count| count - object);
            assert_eq!(counts, [0, each, 2 * each, 4 * each], "{name}, {stop}");
        }
    }
    let (_, first, _) = &rows[0];
    for stop in [false, true] {
        run(first, 10, 1_000, stop, 20_000).expect("within the limit");
        let error = run(first, 100, 1_000, stop, 20_000).expect_err("past the limit");
        assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit, "{error:?}");
    }
}
