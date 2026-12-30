//! Bombs of the colour limits: each is a `Limit` before an allocation or work, without stack
//! overflow and panic. `#[ignore]`, release, one at a time: `cargo test --release -p ifpdf-color
//! --features probes --test bombs -- --ignored --test-threads 1` (built only with the `probes`
//! feature).
//!
//! Catches: a colour limit reached after the allocation or the work, a stack overflow or a panic
//! on a bomb; axes: the bomb kind (calculator nesting, stitching depth and cycle, sampled size and
//! overflow, shared subfunctions, DeviceN inputs) — the limit it hits.

mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeMap;
use std::time::Instant;

use common::{file, open, parse, parse_in, stream, with_object};
use ifpdf_color::{Converter, Error, Ink, Limits, Op, Options, Reading, intent_of, planes};
use ifpdf_content::{Flow, Interpreter, Paint, PaintKind, Sink};

fn limit_of(result: Result<impl std::fmt::Debug, Error>) -> &'static str {
    match result {
        Err(Error::Limit { what, .. }) => what,
        other => panic!("Limit expected, got {other:?}"),
    }
}

/// Type 4 with `{` nesting × 10⁵: the depth limit at parsing, without recursion.
#[test]
#[ignore]
fn calculator_nesting() {
    let start = Instant::now();
    let mut program = "{ ".repeat(100_000);
    program.push_str(&"} ".repeat(100_000));
    let doc = with_object(stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        program.as_bytes(),
    ));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_depth");
    eprintln!("calculator_nesting: {:?}", start.elapsed());
}

/// Type 3 at 10⁴ levels by references: the depth limit.
#[test]
#[ignore]
fn stitching_depth() {
    let start = Instant::now();
    let mut objects = BTreeMap::new();
    let levels = 10_000u32;
    for level in 0..levels {
        let number = 10 + level;
        let body = if level + 1 == levels {
            "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>".to_string()
        } else {
            format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{} 0 R] /Bounds [] /Encode [0 1]>>",
                number + 1
            )
        };
        objects.insert(number, body.into_bytes());
    }
    let doc = open(file(b"", "<<>>", &objects));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_depth");
    eprintln!("stitching_depth: {:?}", start.elapsed());
}

/// A cycle of sub-functions: a creation error, without stack overflow.
#[test]
#[ignore]
fn stitching_cycle() {
    let mut objects = BTreeMap::new();
    objects.insert(
        10,
        b"<</FunctionType 3 /Domain [0 1] /Functions [11 0 R] /Bounds [] /Encode [0 1]>>".to_vec(),
    );
    objects.insert(
        11,
        b"<</FunctionType 3 /Domain [0 1] /Functions [10 0 R] /Bounds [] /Encode [0 1]>>".to_vec(),
    );
    let doc = open(file(b"", "<<>>", &objects));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs).expect("without a limit");
    assert!(result.is_err(), "a cycle — a creation error");
}

/// Type 0 `/Size [4096 4096]`, 4 outputs, 16 bits (134 MB) — `function_bytes` before unpacking (the
/// data is a Flate stub, it is not unpacked).
#[test]
#[ignore]
fn sampled_too_big() {
    let doc = with_object(stream(
        "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Size [4096 4096] \
         /BitsPerSample 16 /Filter /FlateDecode",
        b"x\x9c",
    ));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_bytes");
}

/// Type 0 with 64 inputs, `/Size` 2²⁰ each: the product overflows u64 — `Limit`, without a panic.
#[test]
#[ignore]
fn sampled_overflow() {
    let domain = vec!["0 1"; 64].join(" ");
    let size = vec!["1048576"; 64].join(" ");
    let doc = with_object(stream(
        &format!("/FunctionType 0 /Domain [{domain}] /Range [0 1] /Size [{size}] /BitsPerSample 8"),
        b"",
    ));
    let result = parse_in(&doc, &Limits::default(), Reading::Gs);
    assert_eq!(limit_of(result), "function_bytes");
}

/// Type 3 where each level is 10 references to one object of the next level. 8 levels — 10⁸
/// leaves, 32 (the depth limit) — 10³², from 9 and 33 objects. The parse is by object: fast, with
/// little memory, the function is the identity (gs 10.08.0 draws such a tree by parsing it whole:
/// 10 × 6 — 7.7 s and 4.3 GB, 10 × 8 did not finish in 120 s).
///
#[test]
#[ignore]
fn shared_subfunctions() {
    for depth in [8u32, 32] {
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
        // also measures the load of the machine. The parse and the evaluation run on the
        // calling thread.
        let mut memory = 0;
        let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
            cpu_time::spent(|| {
                let mut objects = BTreeMap::new();
                let bounds: Vec<String> = (1..10)
                    .map(|j| format!("{:.1}", f64::from(j) / 10.0))
                    .collect();
                let encode: Vec<String> = (0..10)
                    .flat_map(|j| {
                        [
                            format!("{:.1}", f64::from(j) / 10.0),
                            format!("{:.1}", f64::from(j + 1) / 10.0),
                        ]
                    })
                    .collect();
                for level in 0..depth {
                    let refs = vec![format!("{} 0 R", 11 + level); 10];
                    objects.insert(
                10 + level,
                format!(
                    "<</FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}]>>",
                    refs.join(" "),
                    bounds.join(" "),
                    encode.join(" ")
                )
                .into_bytes(),
            );
                }
                objects.insert(
                    10 + depth,
                    b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>".to_vec(),
                );
                let doc = open(file(b"", "<<>>", &objects));
                let function = parse_in(&doc, &Limits::default(), Reading::Gs)
                    .expect("within the limit")
                    .expect("function");
                let mut out = [0f32; 4];
                function
                    .eval(&[0.5], &mut out, Reading::Gs)
                    .expect("evaluation");
                assert_eq!(common::alternate_c(out[0]), 32767);
                assert!(function.memory() < 1 << 16, "memory {}", function.memory());
                memory = function.memory();
            })
            .0
        });
        assert!(elapsed.as_secs_f64() < 1.0, "{elapsed:?}");
        eprintln!("shared_subfunctions 10 × {depth}: {elapsed:?}, parse memory {memory} bytes");
    }
}

// ---------- drawings with a DeviceN function through the alternate ----------

/// The sink: registration on `cs`, drawing of fills; the first error stops the run.
struct Painter<'c, 'd> {
    converter: &'c mut Converter<'d>,
    ink: Ink,
    paints: usize,
    error: Option<Error>,
}

impl Sink for Painter<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> Flow {
        if op.name != b"cs" {
            return Flow::Continue;
        }
        match self
            .converter
            .register(&op.state.fill.space, intent_of(&op.state.intent))
        {
            Ok(()) => Flow::Continue,
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Path { fill: Some(_), .. } = paint.kind else {
            return Flow::Continue;
        };
        match self
            .converter
            .paint(&paint.state.fill, paint.state, Op::Fill, &mut self.ink)
        {
            Ok(_) => {
                self.paints += 1;
                Flow::Continue
            }
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }
}

/// Drawings of a colour conversion file without spot colourants (process planes only): the DeviceN
/// names are not on the planes — drawing through the alternate and the function. In the render
/// DeviceN with such names is always direct (the census registers the names), so the bomb is at the
/// colour conversion level. The result — the number of drawings before the error, and the error.
fn paint_without_spots(bytes: Vec<u8>) -> (usize, Option<Error>) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let options = Options::default();
    let planes = planes(&ifpdf_content::Inks::default(), &options.limits).expect("planes");
    assert_eq!(planes.count(), 4);
    let mut converter = Converter::new(&doc, &planes, &options).expect("colour conversion");
    let mut painter = Painter {
        ink: Ink::new(&planes),
        converter: &mut converter,
        paints: 0,
        error: None,
    };
    interpreter.run(&page, &mut painter).expect("run");
    (painter.paints, painter.error)
}

/// DeviceN of `m` names, the alternate DeviceGray, the function `function` (object 10); 300 fills
/// with different tones of the first component, the rest — 0.5 (the weight of every node is not 0:
/// a walk over all nodes, the worst case of the computation).
fn device_n_fills(m: usize, function: Vec<u8>) -> Vec<u8> {
    let names: Vec<String> = (0..m).map(|i| format!("/N{i}")).collect();
    let rest = " 0.5".repeat(m - 1);
    let content: String = (1..=300)
        .map(|k| format!("{:.6}{rest} scn 0 0 1 1 re f ", k as f64 / 301.0))
        .collect();
    let mut objects = BTreeMap::new();
    objects.insert(10, function);
    file(
        format!("/X cs {content}").as_bytes(),
        &format!(
            "<</ColorSpace <</X [/DeviceN [{}] /DeviceGray 10 0 R]>>>>",
            names.join(" ")
        ),
        &objects,
    )
}

/// R6, R14: the work estimate — a call and 2^24 nodes of 5 units per drawing (a node and its read,
/// `function/sampled.rs`): the drawings that fit into the limit, the next — `Limit function_ops`
/// before the computation.
fn assert_first_beyond_is_limit(name: &str, bytes: Vec<u8>) {
    let start = Instant::now();
    let (paints, error) = paint_without_spots(bytes);
    let elapsed = start.elapsed();
    let limit = Limits::default().function_ops;
    let cost = 16 + (5u64 << 24);
    assert_eq!(paints as u64, limit / cost, "{name}");
    match error {
        Some(Error::Limit {
            what,
            need,
            limit: l,
        }) => {
            assert_eq!(
                (what, need, l),
                ("function_ops", (limit / cost + 1) * cost, limit),
                "{name}"
            );
        }
        other => panic!("{name}: Limit expected, got {other:?}"),
    }
    eprintln!("{name}: {elapsed:?}, paintings up to the limit {paints}");
}

/// DeviceN of 24 names, type 0 `/Size [2 …]`, 1 bit, 1 output: 2^24 nodes per drawing.
#[test]
#[ignore]
fn device_n_24_inputs() {
    let domain = ["0 1"; 24].join(" ");
    let size = ["2"; 24].join(" ");
    let function = stream(
        &format!("/FunctionType 0 /Domain [{domain}] /Range [0 1] /Size [{size}] /BitsPerSample 1"),
        &vec![0u8; 1 << 21],
    );
    assert_first_beyond_is_limit("DeviceN, 24 inputs", device_n_fills(24, function));
}

/// DeviceN of 12 names, type 0 `/Order 3`, `/Size [4 …]`, 8 bits, 1 output: 4^12 = 2^24 nodes per
/// drawing.
#[test]
#[ignore]
fn device_n_12_inputs_order_3() {
    let domain = ["0 1"; 12].join(" ");
    let size = ["4"; 12].join(" ");
    let function = stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [0 1] /Size [{size}] /BitsPerSample 8 \
             /Order 3"
        ),
        &vec![0u8; 1 << 24],
    );
    assert_first_beyond_is_limit("DeviceN, 12 inputs, Order 3", device_n_fills(12, function));
}

/// Indexed with a DeviceN base of 300 000 names `/Cyan` — the table (hival + 1)·m = 256 · 300 000 =
/// 76.8 MB is larger than `function_bytes` (64 MiB): `Limit function_bytes` before parsing the
/// base, reading and allocating the table (earlier the table was padded with zeros up to 76.8 MB).
/// The table stream is 1 KiB: it never gets to it.
#[test]
#[ignore]
fn indexed_table_beyond_function_bytes() {
    let start = Instant::now();
    let m = 300_000;
    let names = "/Cyan ".repeat(m);
    let need = 256 * m;
    let mut objects = BTreeMap::new();
    objects.insert(10, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec());
    objects.insert(11, stream("", &[0u8; 1024]));
    let bytes = file(
        b"/X cs 0 sc 0 0 1 1 re f",
        &format!(
            "<</ColorSpace <</X [/Indexed [/DeviceN [{names}] /DeviceGray 10 0 R] 255 11 0 R]>>>>"
        ),
        &objects,
    );
    let (paints, error) = paint_without_spots(bytes);
    assert_eq!(paints, 0);
    match error {
        Some(Error::Limit {
            what,
            need: n,
            limit,
        }) => {
            assert_eq!((what, n), ("function_bytes", need as u64));
            assert_eq!(limit, Limits::default().function_bytes as u64);
        }
        other => panic!("Limit function_bytes expected, got {other:?}"),
    }
    eprintln!("indexed_table_beyond_function_bytes: {:?}", start.elapsed());
}

/// The price of a unit of [`ifpdf_color::function::Function::cost`] for each shape of a function,
/// in ns of thread CPU time, and the price of one colour conversion. Prints; the weights of the
/// cost and `UNITS_PER_COLOUR` of `ifpdf-transform` rest on it.
#[test]
#[ignore]
fn prices_of_functions() {
    let print = |name: &str, function: &ifpdf_color::function::Function| {
        // Scattered over the domain, so that a large table or list is not read from the nearest
        // cache alone. A point on a node, which drops a half of the cell, is rare.
        let mut state = 1u64;
        let mut scattered = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 41) as f32 / (1u32 << 23) as f32
        };
        let points: Vec<Vec<f32>> = (0..1 << 16)
            .map(|_| (0..function.inputs()).map(|_| scattered()).collect())
            .collect();
        let mut out = vec![0f32; function.outputs()];
        let mut next = 0;
        let mut calls = |count: usize| {
            for _ in 0..count {
                let point = &points[next % points.len()];
                next += 1;
                let _ = std::hint::black_box(function.eval(point, &mut out, Reading::Gs));
            }
        };
        calls(1);
        let count = usize::try_from((1u64 << 22) / function.cost().max(1)).map_or(1, |n| n.max(1));
        let [time] = cpu_time::least(cpu_time::ROUNDS, |_| {
            cpu_time::per_run(|| (), |()| calls(count)).0
        });
        let ns = time.as_secs_f64() * 1e9 / count as f64;
        eprintln!(
            "{name}: {ns:.1} ns a call, {} units, {:.2} ns a unit",
            function.cost(),
            ns / function.cost() as f64
        );
    };
    let one = |name: &str, body: Vec<u8>| {
        print(name, &parse(body, Reading::Gs).expect("function"));
    };

    // Type 0: the size is 2 for `/Order 1` (each cell is every node), 4 for `/Order 3`.
    let table = |inputs: usize, size: usize, bits: usize, outputs: usize, extra: &str| {
        let list = |item: &str, count: usize| vec![item; count].join(" ");
        let nodes = size.pow(inputs as u32);
        let data: Vec<u8> = (0..(nodes * outputs * bits).div_ceil(8))
            .map(|k| (k * 167 + k / 256) as u8)
            .collect();
        stream(
            &format!(
                "/FunctionType 0 /Domain [{}] /Range [{}] /Size [{}] /BitsPerSample {bits} {extra}",
                list("0 1", inputs),
                list("0 1", outputs),
                list(&size.to_string(), inputs)
            ),
            &data,
        )
    };
    for inputs in [1, 3, 4, 8, 16, 24] {
        for bits in [1, 8, 12, 32] {
            // 24 inputs of 32 bits are at the limit of the bytes of a function.
            one(
                &format!("type 0, {inputs} inputs, {bits} bits"),
                table(inputs, 2, bits, 1, ""),
            );
        }
    }
    // Tables far over the caches: a node is a miss.
    for (inputs, size) in [(1, 1 << 26), (2, 8_000), (3, 400), (4, 80), (8, 9), (20, 2)] {
        one(
            &format!("type 0, {inputs} inputs of size {size}, 8 bits"),
            table(inputs, size, 8, 1, ""),
        );
    }
    for (inputs, outputs) in [(1, 4), (1, 32), (2, 4), (4, 4), (4, 32)] {
        one(
            &format!("type 0, {inputs} inputs, 8 bits, {outputs} outputs"),
            table(inputs, 2, 8, outputs, ""),
        );
    }
    for inputs in [1, 3, 12] {
        one(
            &format!("type 0, {inputs} inputs, 8 bits, /Order 3"),
            table(inputs, 4, 8, 1, "/Order 3"),
        );
    }

    let power = |n: &str, outputs: usize| {
        let list = |value: &str| vec![value; outputs].join(" ");
        format!(
            "<</FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {n}>>",
            list("0.1"),
            list("0.9")
        )
        .into_bytes()
    };
    for n in ["1", "2.2"] {
        for outputs in [1, 4, 8, 64] {
            one(
                &format!("type 2, N {n}, {outputs} outputs"),
                power(n, outputs),
            );
        }
    }

    for parts in [3usize, 100_001] {
        for leaf in ["1", "2.2"] {
            let bounds: Vec<String> = (1..parts)
                .map(|k| (k as f64 / parts as f64).to_string())
                .collect();
            let mut objects = BTreeMap::new();
            objects.insert(
                10,
                format!(
                    "<</FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}]>>",
                    "11 0 R ".repeat(parts),
                    bounds.join(" "),
                    "0 1 ".repeat(parts)
                )
                .into_bytes(),
            );
            objects.insert(11, power(leaf, 4));
            let doc = open(file(b"", "<<>>", &objects));
            let function = parse_in(&doc, &Limits::default(), Reading::Gs)
                .expect("within the limits")
                .expect("function");
            print(
                &format!("type 3, {} bounds, over type 2 with N {leaf}", parts - 1),
                &function,
            );
        }
    }

    // Type 4: 1,000 times the operators on the input, which stays the only operand.
    let calls = |before: &str, body: &str, after: &str| {
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1]",
            format!("{{ {before} {} {after} }}", body.repeat(1_000)).as_bytes(),
        )
    };
    one("type 4, no operators", calls("", "", ""));
    for body in [
        "dup pop ",
        "1 add ",
        "1.5 mul ",
        "dup mul ",
        "2 div ",
        "neg ",
        "0 index pop ",
        "1 exch pop ",
        "cvi 7 idiv ",
        "cvi 7 mod ",
        "round ",
        "ceiling ",
        "truncate ",
        "abs ",
        "cvr ",
        "dup cvi 3 bitshift pop ",
        "dup 0.5 gt pop ",
        "dup 0.5 gt { } { } ifelse ",
        "dup sin pop ",
        "dup cos pop ",
        "dup 0.3 atan pop ",
        "dup ln pop ",
        "dup log pop ",
        "dup sqrt pop ",
        "dup 12345 mul sin pop ",
        "dup 100000000000.0 mul sin pop ",
        "dup 7 atan pop ",
        "dup 9.7 exp pop ",
        "dup 2.2 exp pop ",
        "0.7 2.2 exp pop ",
        "1 copy pop ",
        "1 1 roll ",
    ] {
        one(&format!("type 4, {body}"), calls("", body, ""));
    }
    let deep = "0.5 ".repeat(120);
    let bare = "pop ".repeat(120);
    for body in [
        "120 copy clear ",
        "120 1 roll ",
        "120 60 roll ",
        "120 119 roll ",
    ] {
        let body = body.replace("clear ", &bare);
        one(
            &format!("type 4, {}", body.get(..14).unwrap_or(&body)),
            calls(&deep, &body, &bare),
        );
    }

    // The deepest stack.
    let deep = "0.5 ".repeat(240);
    let bare = "pop ".repeat(240);
    one("type 4, 240 119 roll", calls(&deep, "240 119 roll ", &bare));

    // One colour conversion, as `ifpdf-transform` makes it for a node of a function.
    let doc = with_object(b"null".to_vec());
    let options = Options::default();
    let planes = planes(&ifpdf_content::Inks::default(), &options.limits).expect("planes");
    let mut converter = Converter::new(&doc, &planes, &options).expect("colour conversion");
    let intent = ifpdf_color::Intent::RelativeColorimetric;
    for space in [
        ifpdf_content::ColorSpace::DeviceGray,
        ifpdf_content::ColorSpace::DeviceRGB,
        ifpdf_content::ColorSpace::DeviceCMYK,
    ] {
        let name = format!("{space:?}");
        let space = std::sync::Arc::new(space);
        let components = space.components();
        let colours: Vec<Vec<f32>> = (0..4096u32)
            .map(|k| {
                (0..components as u32)
                    .map(|c| ((k * 37 + c * 911) % 4096) as f32 / 4095.0)
                    .collect()
            })
            .collect();
        converter
            .convert(&space, &colours[0], intent, &mut [0u16; 4])
            .expect("conversion");
        let mut fork = converter
            .image_fork(&space, &colours[0], intent, false, 0, false, false, true)
            .expect("fork");
        let mut ink = Ink::new(&planes);
        let [time] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let run = |()| {
                for colour in &colours {
                    fork.image(colour, &mut ink).expect("colour");
                }
            };
            cpu_time::per_run(|| (), run).0
        });
        eprintln!(
            "a conversion of {name}: {:.1} ns",
            time.as_secs_f64() * 1e9 / colours.len() as f64
        );
    }
}
