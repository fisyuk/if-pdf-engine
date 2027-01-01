//! Unit tests of functions: a single rounding of `f32::mul_add`.

/// Hard `mul_add` inputs: the remainder of the product a·b − fl(a·b) is exactly representable in
/// float, so a single rounding gives it, and two (the product, then the addition) give 0. Compared
/// with the computation in f64, where a·b and the sum are exact.
#[test]
fn mul_add_rounds_once() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut differing = 0;
    for _ in 0..100_000 {
        let a = 1.0 + (next() >> 41) as f32 / (1u64 << 23) as f32;
        let b = 1.0 + (next() >> 41) as f32 / (1u64 << 23) as f32;
        let product = a * b;
        let c = -product;
        let once = a.mul_add(b, c);
        let exact = (f64::from(a) * f64::from(b) + f64::from(c)) as f32;
        assert_eq!(once.to_bits(), exact.to_bits(), "a = {a:e}, b = {b:e}");
        if once != a * b + c {
            differing += 1;
        }
    }
    assert!(differing > 90_000, "differing pairs {differing}");
    // A manual case: (1 + 2⁻¹²)² − 1 = 2⁻¹¹ + 2⁻²⁴ with one rounding, 2⁻¹¹ with two.
    let a = 1.0 + 2f32.powi(-12);
    assert_eq!(a.mul_add(a, -1.0), 2f32.powi(-11) + 2f32.powi(-24));
    assert_eq!(a * a - 1.0, 2f32.powi(-11));
}

/// The segment of type 3 by the search over the running maximum is that of a search from the first
/// bound, for bounds in order, out of order and equal, and inputs on and between them.
#[test]
fn segment_equals_the_linear_search() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 32) % below
    };
    let mut unordered = 0;
    for round in 0..4_000 {
        let count = next(12);
        let mut bounds: Vec<f32> = (0..count).map(|_| next(9) as f32).collect();
        if round % 2 == 0 {
            bounds.sort_by(f32::total_cmp);
        }
        let rising = super::rising(&bounds);
        unordered += usize::from(rising.is_some());
        for x in (0..20).map(|k| k as f32 / 2.0 - 0.5) {
            let linear = (
                bounds.iter().position(|&b| x <= b).unwrap_or(bounds.len()),
                bounds.iter().position(|&b| x < b).unwrap_or(bounds.len()),
            );
            let found = super::segment(rising.as_deref().unwrap_or(&bounds), x);
            assert_eq!(found, linear, "{x} in {bounds:?}");
        }
    }
    assert!(unordered > 1_000, "bounds out of order: {unordered}");
}

/// [`super::Function::eval_run`] gives at every input the outputs, by their bits, the quirks and
/// the faults of [`super::Function::eval`]: inputs in segments, on bounds, outside the domain and
/// none; type 2 of the powers with a way of their own and of four, three and one outputs, with a
/// `/Range` and past the finite; type 3 in type 3, with a `/Range` and with bounds out of order;
/// type 3 over types 0 and 4, with quirks of its parts, and over a type 4 whose infinity is a
/// fault of the type 3 alone. After a fault the quirks told are those before it.
#[test]
fn run_equals_eval() {
    use std::collections::BTreeMap;

    use crate::Reading;
    let two = |ends: &str, n: &str| format!("<</FunctionType 2 /Domain [0 1] {ends} /N {n}>>");
    let four = "/C0 [0 1 0.2 0] /C1 [1 0 0.7 0.1]";
    let stitched = |more: &str, bounds: &str, encode: &str, parts: &[String]| {
        format!(
            "<</FunctionType 3 /Domain [0 1] {more} /Bounds [{bounds}] /Encode [{encode}] \
             /Functions [{}]>>",
            parts.concat()
        )
    };
    let huge = format!("3{}.0", "0".repeat(38));
    let powers = ["1", "3", "0.5"].map(|n| two(four, n));
    let inner = stitched("", "0.5", "0 1 1 0", &powers[..2]);
    let bodies = [
        powers[1].clone(),
        two("/C0 [-0.0 0.1 1] /C1 [0 0.9 0]", "1"),
        two("", "2.2"),
        two("", "2"),
        two("/C0 [0 1] /C1 [2 -1] /Range [0 1 0.25 0.5]", "1"),
        // The difference of the ends is infinite.
        two(&format!("/C0 [{huge} 0 0 0] /C1 [-{huge} 0 0 0]"), "1"),
        stitched("", "0.25 0.625", "0 1 0 1 1 0", &powers),
        stitched("", "0.625 0.25", "0 1 0 1 1 0", &powers),
        stitched("", "0.25 0.25", "0 1 0.5 1 1 0", &powers),
        stitched("/Range [0 0.5 0 1 0 1 0 1]", "0.5", "0 1 0 1", &powers[1..]),
        stitched("", "0.25", "0 1 0.75 0", &[powers[0].clone(), inner]),
        // Objects 11 to 15: a table, and type 4 that leaves its range, with an infinity at one
        // input, from one input on, and with one that is not the first output.
        stitched("", "0.5", "0 1 1 0", &["11 0 R ".into(), powers[1].clone()]),
        stitched("", "0.5", "0 1 1 0", &["12 0 R ".into(), powers[1].clone()]),
        stitched("", "0.5", "0 1 1 0", &["12 0 R ".into(), "13 0 R ".into()]),
        stitched("", "0.5", "0 1 0 1", &["12 0 R ".into(), "14 0 R ".into()]),
        stitched("", "0.5", "0 0 0 1", &["15 0 R ".into(), "15 0 R ".into()]),
    ];
    let part = |more: &str, data: &[u8]| fault_free::stream(&format!("/Domain [0 1] {more}"), data);
    let four = "/FunctionType 4 /Range [0 1 0 1 0 1 0 1]";
    let parts = [
        part(
            "/FunctionType 0 /Range [0 1 0 1 0 1 0 1] /Size [3] /BitsPerSample 8",
            &[0, 90, 255, 7, 255, 80, 3, 90, 40, 200, 100, 0],
        ),
        part(four, b"{ 1.5 mul dup 0.5 sub 0 1 }"),
        part(four, b"{ 0.5 sub abs ln 0 0 0 }"),
        part(
            four,
            b"{ dup 0.5 gt { pop 0 ln } if dup 0 lt { 0 exch 2 0 } { 0 2 0 } ifelse }",
        ),
        part("/FunctionType 4 /Range [0 1 0 1]", b"{ dup ln exch }"),
    ];
    let mut inputs: Vec<f32> = (0..=640).map(|k| k as f32 / 640.0).collect();
    inputs.extend([
        -0.5,
        -0.0,
        0.25,
        0.25,
        0.25f32.next_up(),
        0.625,
        1.0,
        1.5,
        0.5,
        1e-40,
    ]);
    let (mut faults, mut met) = (0, 0);
    for body in bodies {
        let mut objects: BTreeMap<u32, Vec<u8>> = (11..).zip(parts.clone()).collect();
        objects.insert(10, body.clone().into_bytes());
        let function = fault_free::parse_objects(objects);
        // Room for more outputs than there are, and an input that is no number at the end.
        for (stride, last) in [(4, 0.5), (5, 0.5), (4, f32::NAN)] {
            let inputs: Vec<f32> = inputs.iter().copied().chain([last]).collect();
            let (mut wanted, mut quirks, mut fault) = (Vec::new(), Vec::new(), None);
            for &x in &inputs {
                let mut out = vec![9.0; stride];
                match function.eval(&[x], &mut out, Reading::Gs) {
                    Ok(met) => quirks.extend(Some(met).filter(|met| !met.is_empty())),
                    Err(met) => {
                        fault = Some(met);
                        break;
                    }
                }
                wanted.extend(out.iter().map(|v| v.to_bits()));
            }
            let (mut own, mut told) = (vec![9.0; inputs.len() * stride], Vec::new());
            let out = (&mut own[..], stride);
            let result = function.eval_run(&inputs, out, Reading::Gs, &mut |met| told.push(met));
            assert_eq!(result.err(), fault, "{body}, {last}");
            assert_eq!(told, quirks, "{body}, {last}");
            met += told.len();
            if fault.is_some() {
                faults += 1;
                continue;
            }
            let own: Vec<u32> = own.iter().map(|v| v.to_bits()).collect();
            assert!(own == wanted, "{body}");
        }
    }
    assert!(faults >= 10 && met > 20, "faults {faults}, quirks {met}");
}

mod fault_free {
    use std::collections::BTreeMap;

    use ifpdf_model::filter::Work;
    use ifpdf_model::{Bytes, Document, ObjId};

    use super::super::{Broken, Function, Node, Quirks, Reader};
    use crate::{Error, Limits, Reading};

    pub(super) fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    }

    pub(super) fn parse_objects(objects: BTreeMap<u32, Vec<u8>>) -> Function {
        parse_within(objects, &Limits::default())
            .expect("parse result")
            .expect("valid function")
    }

    fn parse_within(
        objects: BTreeMap<u32, Vec<u8>>,
        limits: &Limits,
    ) -> Result<Result<Function, Broken>, Error> {
        let mut all = objects;
        all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
        all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
        all.insert(
            3,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 1 1]>>".to_vec(),
        );
        let mut pdf = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let size = all.keys().max().map_or(1, |max| max + 1);
        let mut offsets = BTreeMap::new();
        for (number, body) in &all {
            offsets.insert(*number, pdf.len());
            pdf.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f\r\n");
        for number in 1..size {
            match offsets.get(&number) {
                Some(offset) => {
                    pdf.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes())
                }
                None => pdf.extend_from_slice(b"0000000000 65535 f\r\n"),
            }
        }
        pdf.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        let doc = Document::open(Bytes::from(pdf), &ifpdf_model::Limits::default()).expect("doc");
        let mut work = Work::new(limits.decoded);
        let value = doc.value(ObjId::new(10, 0)).expect("read").expect("obj 10");
        let mut reader = Reader {
            doc: &doc,
            limits,
            work: &mut work,
            reading: Reading::Gs,
        };
        Function::parse(&mut reader, Node::Value(value))
    }

    /// The type 4 function of the text `program` within `cache` bytes.
    fn program_within(program: &str, cache: usize) -> Result<Result<Function, Broken>, Error> {
        let dict = "/FunctionType 4 /Domain [0 1] /Range [0 1]";
        let objects = BTreeMap::from([(10, stream(dict, program.as_bytes()))]);
        let limits = Limits {
            cache,
            ..Limits::default()
        };
        parse_within(objects, &limits)
    }

    /// What one entry of a program takes.
    fn entry() -> usize {
        let of = |program| program_within(program, 1 << 20).unwrap().unwrap().memory;
        of("{ 1 1 }") - of("{ 1 }")
    }

    /// The parse of a program stops at the entry over the limit `cache`, operators and
    /// procedures counted alike.
    #[test]
    fn a_program_stops_at_the_limit() {
        for body in ["1 ", "{}"] {
            let program = format!("{{ {} }}", body.repeat(10_000));
            let result = program_within(&program, 4096);
            let Err(Error::Limit { what, need, limit }) = result else {
                panic!("{body}: {:?}", result.map(|_| ()));
            };
            assert_eq!((what, limit), ("cache", 4096), "{body}");
            assert!(
                need > limit && need <= limit + entry() as u64,
                "{body}: {need}"
            );
        }
    }

    /// T9, guard: a program whose function takes all of the limit parses.
    #[test]
    fn a_program_of_the_limit_parses() {
        let program = format!("{{ {} }}", "1 ".repeat(100));
        let memory = program_within(&program, 1 << 20).unwrap().unwrap().memory;
        assert!(program_within(&program, memory).unwrap().is_ok());
    }

    pub(super) fn parse_one(body: Vec<u8>) -> Function {
        let mut objects = BTreeMap::new();
        objects.insert(10, body);
        parse_objects(objects)
    }

    fn assert_safe(f: &Function) {
        assert!(f.fault_free_unit(), "expected fault-free function");
        // Soundness check: `fault_free_unit` must not touch `outside` `OnceLock`.
        assert!(f.outside.get().is_none());
        let mut out = vec![0.0f32; f.outputs().max(1)];
        let mut input = vec![0.0f32; f.inputs().max(1)];
        for step in 0..=8 {
            let x = step as f32 / 8.0;
            input.fill(x);
            for reading in [Reading::Gs, Reading::Standard] {
                let res = f.eval(&input, &mut out, reading);
                assert!(res.is_ok(), "safe function faulted at {x}: {res:?}");
                assert!(
                    out.iter().take(f.outputs()).all(|v| v.is_finite()),
                    "safe function gave non-finite output at {x}: {out:?}"
                );
            }
        }
    }

    #[test]
    fn type0_sampled() {
        let linear = parse_one(stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 /Order 1",
            &[0, 255],
        ));
        assert_safe(&linear);

        let cubic = parse_one(stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [4] /BitsPerSample 8 /Order 3 /Encode [0 3] /Decode [0.2 0.8]",
            &[0, 85, 170, 255],
        ));
        assert_safe(&cubic);

        let degenerate_domain = parse_one(stream(
            "/FunctionType 0 /Domain [0.5 0.5] /Range [0 1] /Size [2] /BitsPerSample 8",
            &[0, 255],
        ));
        assert!(!degenerate_domain.fault_free_unit());

        let overflow_decode = parse_one(stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 /Decode [-300000000000000000000000000000000000000.0 300000000000000000000000000000000000000.0]",
            &[0, 255],
        ));
        assert!(!overflow_decode.fault_free_unit());
    }

    #[test]
    fn type2_exponential() {
        for dict in [
            "<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1]>>",
            "<</FunctionType 2 /Domain [0 1] /N 2 /C0 [0 0] /C1 [1 0.5]>>",
            "<</FunctionType 2 /Domain [0 1] /N 0 /C0 [0] /C1 [1]>>",
            "<</FunctionType 2 /Domain [0.5 1] /N -1 /C0 [0] /C1 [1]>>",
            "<</FunctionType 2 /Domain [-1 1] /N 2 /C0 [0] /C1 [1]>>",
        ] {
            let f = parse_one(dict.as_bytes().to_vec());
            assert_safe(&f);
        }

        for dict in [
            "<</FunctionType 2 /Domain [0 1] /N -1 /C0 [0] /C1 [1]>>",
            "<</FunctionType 2 /Domain [-1 -0.5] /N 0.5 /C0 [0] /C1 [1]>>",
            "<</FunctionType 2 /Domain [0 1] /N 1 /C0 [-300000000000000000000000000000000000000.0] /C1 [300000000000000000000000000000000000000.0]>>",
        ] {
            let f = parse_one(dict.as_bytes().to_vec());
            assert!(!f.fault_free_unit(), "expected unsafe: {dict}");
        }
    }

    #[test]
    fn type3_stitching() {
        // Safe stitching over Type 0, Type 2, and Type 4 (including reversed Encode [1 0] into sqrt / N 0.5).
        let mut objects = BTreeMap::new();
        objects.insert(
            11,
            stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8",
                &[0, 255],
            ),
        );
        objects.insert(
            12,
            b"<</FunctionType 2 /Domain [0 1] /N 0.5 /C0 [0] /C1 [1]>>".to_vec(),
        );
        objects.insert(
            13,
            stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{ sqrt }"),
        );
        objects.insert(
            10,
            b"<</FunctionType 3 /Domain [0 1] /Range [0 1] /Functions [11 0 R 12 0 R 13 0 R] /Bounds [0.3 0.7] /Encode [0 1 1 0 1 0]>>".to_vec(),
        );
        let safe = parse_objects(objects);
        assert_safe(&safe);

        // Reachable faulting Type 2 subfunction.
        let mut objects = BTreeMap::new();
        objects.insert(
            11,
            b"<</FunctionType 2 /Domain [0 1] /N -1 /C0 [0] /C1 [1]>>".to_vec(),
        );
        objects.insert(
            12,
            b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1]>>".to_vec(),
        );
        objects.insert(
            10,
            b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R] /Bounds [0.5] /Encode [0 1 0 1]>>".to_vec(),
        );
        assert!(!parse_objects(objects).fault_free_unit());

        // Unsorted /Bounds.
        let mut objects = BTreeMap::new();
        objects.insert(
            11,
            b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1]>>".to_vec(),
        );
        objects.insert(
            10,
            b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R 11 0 R 11 0 R] /Bounds [0.7 0.3] /Encode [0 1 0 1 0 1]>>".to_vec(),
        );
        assert!(!parse_objects(objects).fault_free_unit());

        // Type 4 subfunction `{ 0 ln }` outputting -inf inside Type 3.
        let mut objects = BTreeMap::new();
        objects.insert(
            11,
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [-10 10]",
                b"{ pop 0 ln }",
            ),
        );
        objects.insert(
            10,
            b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R] /Bounds [] /Encode [0 1]>>"
                .to_vec(),
        );
        assert!(!parse_objects(objects).fault_free_unit());

        // Shared deep binary Type 3 DAG: hits step budget quickly and returns false.
        let mut objects = BTreeMap::new();
        objects.insert(
            20,
            b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1]>>".to_vec(),
        );
        for level in 1..=20u32 {
            let child = if level == 1 { 20 } else { 100 + level - 1 };
            let id = if level == 20 { 10 } else { 100 + level };
            objects.insert(
                id,
                format!(
                    "<</FunctionType 3 /Domain [0 1] /Functions [{child} 0 R {child} 0 R] /Bounds [0.5] /Encode [0 1 0 1]>>"
                )
                .into_bytes(),
            );
        }
        assert!(!parse_objects(objects).fault_free_unit());
    }

    #[test]
    fn type4_calculator() {
        let safe = parse_one(stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 10]",
            b"{ dup dup 0.5 gt { 1 add ln } { 0.5 add sqrt } ifelse exch pop dup 255 div add 1 2 copy pop pop 1 index pop pop 1 2 3 4 4 -1 roll pop pop pop pop }",
        ));
        assert_safe(&safe);

        let deep_overflow = format!("{{ {} }}", "1 ".repeat(260));
        let mut unsafe_programs: Vec<&str> = vec![
            "{ 0 div }",
            "{ 1 exch div }",
            "{ cvi 0 idiv }",
            "{ 10 mul cvi 4 mod 3 sub 1 exch div }",
            "{ 0.5 gt { 16777217 } { 16777216.0 } ifelse cvi 16777217 sub 1 exch div }",
            "{ 0.5 gt { 16777220 } { 16777220.0 } ifelse 1 add cvi 16777221 sub 1 exch div }",
            "{ 0.5 gt { 16777220 } { 16777220.0 } ifelse 1 sub cvi 16777219 sub 1 exch div }",
            "{ 0.5 gt { 4097 } { 4097.0 } ifelse 4097 mul cvi 16785409 sub 1 exch div }",
            "{ 0.5 sub sqrt }",
            "{ ln }",
            "{ dup atan }",
            "{ -1 exp }",
            "{ 0.5 sub 0.5 exp }",
            "{ pop 10000000000.0 dup mul dup mul 0 mul }",
            "{ pop pop }",
            "{ true add }",
            "{ pop }",
            "{ 0 gt }",
            "{ 0.5 gt { 1 } if }",
        ];
        unsafe_programs.push(&deep_overflow);

        for prog in unsafe_programs {
            let f = parse_one(stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1]",
                prog.as_bytes(),
            ));
            assert!(!f.fault_free_unit(), "expected unsafe Type 4: {prog}");
        }
    }

    /// What [`Function::quiet_unit`] proves raises nothing but `BOUNDARY` at the ends, on the
    /// bounds and between them; a function of type 0 or 4, one with a `/Range` and one with a
    /// parse quirk are not proved, alone or as a part of a type 3.
    #[test]
    fn quiet_unit() {
        const PLAIN: &str = "<</FunctionType 2 /Domain [0 1] /N 0.5 /C0 [0] /C1 [1]>>";
        // Object 11 is the part, 12 a plain type 2.
        let joined = |keys: &str, part: &[u8]| {
            let mut objects = BTreeMap::new();
            objects.insert(
                10,
                format!("<</FunctionType 3 /Domain [0 1] {keys}>>").into_bytes(),
            );
            objects.insert(11, part.to_vec());
            objects.insert(12, PLAIN.as_bytes().to_vec());
            parse_objects(objects)
        };
        const TWO: &str = "/Functions [11 0 R 12 0 R] /Bounds [0.25] /Encode [1 0 0 1]";
        let nested = format!(
            "<</FunctionType 3 /Domain [0 1] {} >>",
            TWO.replace("11", "12")
        );
        for f in [
            parse_one(PLAIN.as_bytes().to_vec()),
            joined(TWO, PLAIN.as_bytes()),
            joined(TWO, nested.as_bytes()),
            joined(
                "/Functions [11 0 R 12 0 R 11 0 R] /Bounds [0.25 0.75] /Encode [0 1 1 0 0 1]",
                PLAIN.as_bytes(),
            ),
        ] {
            assert!(f.quiet_unit(), "{f:?}");
            let mut out = [0.0f32];
            for x in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
                for reading in [Reading::Gs, Reading::Standard] {
                    let quirks = f.eval(&[x], &mut out, reading).expect("no fault");
                    assert!(
                        quirks.is_empty() || quirks == Quirks::BOUNDARY,
                        "{quirks:?} at {x}: {f:?}"
                    );
                }
            }
        }
        for part in [
            stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8",
                &[0, 255],
            ),
            stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{ sqrt }"),
            b"<</FunctionType 2 /Domain [0 1] /Range [0 1] /N 1 /C0 [0] /C1 [1]>>".to_vec(),
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1]>>".to_vec(),
        ] {
            let name = String::from_utf8_lossy(&part).into_owned();
            assert!(!joined(TWO, &part).quiet_unit(), "a part: {name}");
            assert!(!parse_one(part).quiet_unit(), "{name}");
        }
        let ranged = joined(&format!("{TWO} /Range [0 1]"), PLAIN.as_bytes());
        assert!(!ranged.quiet_unit(), "a type 3 with a /Range");
    }

    /// A chain of type 3 that names the next one twice has 2^depth paths. It lies in a segment
    /// beyond the input 1, which `fault_free` passes over, so the quirk walk alone meets it: a
    /// short chain is proved, a deep one runs out of the budget and is not.
    #[test]
    fn quiet_unit_shared_chain() {
        let chain = |depth: u32| {
            let mut objects = BTreeMap::new();
            objects.insert(
                100,
                b"<</FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1]>>".to_vec(),
            );
            for level in 1..=depth {
                let next = 100 + level - 1;
                objects.insert(
                    100 + level,
                    format!(
                        "<</FunctionType 3 /Domain [0 1] /Functions [{next} 0 R {next} 0 R] /Bounds [0.5] /Encode [0 1 0 1]>>"
                    )
                    .into_bytes(),
                );
            }
            let head = 100 + depth;
            objects.insert(
                10,
                format!(
                    "<</FunctionType 3 /Domain [0 2] /Functions [100 0 R {head} 0 R] /Bounds [1.5] /Encode [0 1 0 1]>>"
                )
                .into_bytes(),
            );
            parse_objects(objects)
        };
        assert!(chain(4).quiet_unit(), "a short chain");
        let deep = chain(24);
        assert!(deep.fault_free_unit(), "the chain is passed over");
        assert!(!deep.quiet_unit(), "a deep chain");
    }
}

/// [`Function::extent`] holds every value `eval` gives, and reads no more into a function than it
/// can prove. The expected ends are the samples and the powers themselves (ISO 32000-2 7.10.2 to
/// 7.10.4).
mod extent {
    use std::collections::BTreeMap;

    use super::fault_free::{parse_objects, parse_one, stream};
    use crate::Reading;
    use crate::function::Function;

    const STEPS: u64 = 1 << 20;

    /// The answer for one input over `ends`, checked against `eval` at 65 places.
    fn over(function: &Function, ends: [f32; 2]) -> Vec<Option<[f32; 2]>> {
        let found = function.extent(&[ends], &mut { STEPS });
        let mut out = vec![0f32; function.outputs()];
        for step in 0..=64 {
            let x = ends[0] + (ends[1] - ends[0]) * step as f32 / 64.0;
            if function.eval(&[x], &mut out, Reading::Gs).is_err() {
                continue;
            }
            for (value, known) in out.iter().zip(&found) {
                if let Some([lo, hi]) = known {
                    assert!(
                        lo <= value && value <= hi,
                        "{value} at {x} not in {known:?}"
                    );
                }
            }
        }
        found
    }

    fn table(more: &str, data: &[u8]) -> Function {
        let dict = format!("/FunctionType 0 /Domain [0 1] /BitsPerSample 8 {more}");
        parse_one(stream(&dict, data))
    }

    #[test]
    fn extent() {
        // One sample above zero in the middle: at 0.5.
        let peak = table("/Range [0 1] /Size [5]", &[0, 0, 255, 0, 0]);
        assert_eq!(over(&peak, [0.0, 1.0]), [Some([0.0, 1.0])]);
        assert_eq!(over(&peak, [0.0, 0.25]), [Some([0.0, 0.0])]);
        let cut = table("/Range [0.25 0.5] /Decode [0 1] /Size [3]", &[0, 255, 0]);
        assert_eq!(over(&cut, [0.0, 1.0]), [Some([0.25, 0.5])]);
        // Data that end within the last byte: the sample they lack is 0.
        let dict = "/FunctionType 0 /Domain [0 1] /BitsPerSample 4 /Range [0 1] /Size [3]";
        let short = parse_one(stream(dict, &[255]));
        assert_eq!(over(&short, [0.0, 1.0]), [Some([0.0, 1.0])]);

        let cubic = |data: &[u8]| over(&table("/Range [0 1] /Size [4] /Order 3", data), [0.0, 1.0]);
        assert_eq!(cubic(&[0; 4]), [Some([0.0, 0.0])]);
        assert_eq!(cubic(&[0, 0, 0, 255]), [None]);
        // Samples that differ and are cut to one value: the curve between them is not bound by it.
        let hidden = "/Range [0 1] /Decode [-1 0.01] /Size [4] /Order 3";
        assert_eq!(over(&table(hidden, &[0, 250, 250, 0]), [0.0, 1.0]), [None]);

        let two = parse_one(stream(
            "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [2 2] /BitsPerSample 8",
            &[0, 0, 0, 255],
        ));
        let whole = two.extent(&[[0.0, 1.0]; 2], &mut { STEPS });
        assert_eq!(whole, [Some([0.0, 1.0])]);
        let part = two.extent(&[[0.0, 1.0], [0.0, 0.5]], &mut { STEPS });
        assert_eq!(part, [None]);

        let power = |dict: &str| parse_one(format!("<</FunctionType 2 {dict}>>").into_bytes());
        let equal = power("/Domain [0 1] /C0 [0 0.5] /C1 [0 0.5] /N 1");
        assert_eq!(
            over(&equal, [0.0, 1.0]),
            [Some([0.0, 0.0]), Some([0.5, 0.5])]
        );
        // x squared over [-1 1] is 1 at both ends and 0 between them: C1, C0, C1.
        let square = "/Domain [-1 1] /C0 [0.75] /C1 [0] /N 2";
        assert_eq!(over(&power(square), [-1.0, 1.0]), [Some([0.0, 0.75])]);
        let inverse = power("/Domain [-1 1] /C0 [0] /C1 [0] /N -1 /Range [0 1]");
        assert_eq!(over(&inverse, [-1.0, 1.0]), [None]);

        let stitched = |encode: &str| {
            parse_objects(BTreeMap::from([
                (
                    10,
                    format!(
                        "<</FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R] /Bounds [0.5] /Encode [{encode}]>>"
                    )
                    .into_bytes(),
                ),
                (
                    11,
                    b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>".to_vec(),
                ),
                (12, format!("<</FunctionType 2 {square}>>").into_bytes()),
            ]))
        };
        // The first part runs from 1 down to 0: its quarter at the left gives 0.5 to 1.
        let reversed = stitched("1 0 -1 1");
        assert_eq!(over(&reversed, [0.0, 0.25]), [Some([0.5, 1.0])]);
        assert_eq!(over(&reversed, [0.5, 1.0]), [Some([0.0, 0.75])]);

        let program = stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{pop 0}");
        assert_eq!(over(&parse_one(program), [0.0, 1.0]), [None]);
        assert_eq!(peak.extent(&[[0.0, 1.0]], &mut 3), [None]);
    }

    /// Every part of a stitched function takes from the steps, whether or not the interval meets
    /// it, and a visit takes by its outputs.
    #[test]
    fn extent_steps() {
        const PARTS: usize = 1000;
        let spent = |function: &Function, ends: [f32; 2]| {
            let mut left = STEPS;
            let found = function.extent(&[ends], &mut left);
            assert!(found.iter().all(Option::is_some), "{found:?}");
            STEPS - left
        };
        let stitched = |part: u32| {
            let bounds: String = (1..PARTS)
                .map(|at| format!("{} ", at as f32 / PARTS as f32))
                .collect();
            let parts = format!("{part} 0 R ").repeat(PARTS);
            let encode = "0 0 ".repeat(PARTS);
            format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{parts}] /Bounds [{bounds}] /Encode [{encode}]>>"
            )
            .into_bytes()
        };
        let leaf = b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec();
        let nested = parse_objects(BTreeMap::from([
            (10, stitched(11)),
            (11, stitched(12)),
            (12, leaf),
        ]));
        // Three functions are visited; the parts of two were looked at.
        let took = spent(&nested, [0.0, 0.0]);
        assert!(took >= 2 * PARTS as u64, "{took}");
        assert_eq!(nested.extent(&[[0.0, 0.0]], &mut (took - 1)), [None]);

        let outputs = |count: usize| {
            let zeros = "0 ".repeat(count);
            let dict = format!("/FunctionType 2 /Domain [0 1] /C0 [{zeros}] /C1 [{zeros}] /N 1");
            spent(&parse_one(format!("<<{dict}>>").into_bytes()), [0.0, 1.0])
        };
        assert_eq!(outputs(64) - outputs(1), 63);
    }
}

/// The position in a table is Interpolate(x, Domain, Encode) (ISO 32000-2 7.10.2), and no
/// `/Domain` is too wide for it: over an axis whose product with the size overflows, and one whose
/// width does, a function is that over [0 1], at `/Order` 1 and 3.
#[test]
fn wide_domain_equals_the_unit_one() {
    use fault_free::{parse_one, stream};
    let huge = format!("3{}.0", "0".repeat(38));
    let table = |order: u8, domain: &str| {
        let dict = format!(
            "/FunctionType 0 /Order {order} /Domain [{domain}] /Range [0 1] /Size [5] \
             /BitsPerSample 8"
        );
        parse_one(stream(&dict, &[0, 200, 100, 180, 255]))
    };
    for order in [1, 3] {
        let twin = table(order, "0 1");
        for (domain, from) in [
            (format!("0 {huge}"), 0.0),
            (format!("-{huge} {huge}"), -3e38),
        ] {
            let wide = table(order, &domain);
            let at = |t: f64| (from + t * (3e38 - from)) as f32;
            let value = |f: &super::Function, x: f32| {
                let mut out = [0f32; 1];
                f.eval(&[x], &mut out, crate::Reading::Gs)
                    .expect("evaluation");
                out[0]
            };
            for t in [0.0, 0.1, 0.3, 0.5, 0.8, 1.0] {
                let (got, want) = (value(&wide, at(t)), value(&twin, t as f32));
                assert!(
                    (got - want).abs() <= 1e-5,
                    "/Order {order} /Domain [{domain}] at {t}: {got}, {want}"
                );
            }
            // Over the sample of .25, where the values turn, and inside one cell.
            let answers = [(0.1, 0.4), (0.3, 0.45)].map(|(a, b)| {
                let answer = twin.monotonic(&[a as f32], &[b as f32]).expect("answer");
                let got = wide.monotonic(&[at(a)], &[at(b)]).expect("answer");
                assert_eq!(got, answer, "/Order {order} /Domain [{domain}] {a} to {b}");
                answer
            });
            assert_ne!(answers[0], answers[1]);
        }
    }
}
