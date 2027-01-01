//! Light ones are ordinary tests; heavy ones are `#[ignore]`, release, one at a time under
//! `/usr/bin/time -l`: `cargo test --release -p ifpdf-inks --test bombs -- --ignored --exact
//! <name>`.
//!
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
mod support;

use std::time::{Duration, Instant};

use common::{Doc, Page};
use ifpdf_inks::{Ticket, plan};
use ifpdf_model::{Bytes, Document};
use support::*;

fn timed_plan(
    label: &str,
    bytes: &[u8],
    ticket: &Ticket,
) -> Result<ifpdf_inks::Plan, ifpdf_inks::Error> {
    let started = Instant::now();
    let limits = ifpdf_model::Limits {
        entries: 400_000,
        ..ifpdf_model::Limits::default()
    };
    let doc = Document::open(Bytes::from(bytes.to_vec()), &limits).expect("file");
    let opened = started.elapsed().as_secs_f64();
    let started = Instant::now();
    let planned = plan(&doc, ticket);
    eprintln!(
        "{label}: open {opened:.2} s, plan {:.2} s, result {:?}",
        started.elapsed().as_secs_f64(),
        planned
            .as_ref()
            .map(|plan| plan.warnings.len())
            .map_err(|error| error.code.clone())
    );
    planned
}

/// A type 0 function of 2^20 samples × 4 outputs (4 MB unpacked), Flate; at tint 1 — (1, 0, 0, 0).
/// `extra` — dictionary keys (different functions with the same data).
fn sampled(extra: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "<</FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [1048576] \
         /BitsPerSample 8 /Filter /FlateDecode {extra} /Length {}>>\nstream\n",
        data.len()
    )
    .into_bytes();
    body.extend(data);
    body.extend(b"\nendstream");
    body
}

fn samples() -> Vec<u8> {
    let mut raw = vec![0u8; 4 << 20];
    let at = raw.len() - 4;
    raw[at] = 255;
    ifpdf_cos::testing::zlib(&raw)
}

/// A page with spot inks `S0`…`S{count−1}` through the functions `functions(k)` — each is painted;
/// the functions are objects from 60 000.
fn shared_function_file(count: u32, distinct: bool) -> Vec<u8> {
    let spaces: String = (0..count)
        .map(|k| format!("/C{k} {} 0 R ", 1000 + k))
        .collect();
    let content: String = (0..count)
        .map(|k| format!("/C{k} cs 1 scn 0 0 1 1 re f "))
        .collect();
    let data = samples();
    let mut doc = Doc::one(content.as_bytes(), "<</ColorSpace 5 0 R>>")
        .obj(5, format!("<<{spaces}>>").as_bytes());
    for k in 0..count {
        let function = if distinct { 60_000 + k } else { 60_000 };
        doc = doc.obj(
            1000 + k,
            format!("[/Separation /S{k} /DeviceCMYK {function} 0 R]").as_bytes(),
        );
        if distinct || k == 0 {
            doc = doc.obj(function, &sampled(&format!("/Id {k}"), &data));
        }
    }
    doc.bytes()
}

/// 100 spot inks with one function of 4 MB — the equivalent hook once per definition value (cache),
/// the common budget of 256 MB is not spent on repeats: all 100 spot inks have an equivalent.
///
#[test]
fn bomb_shared_function_equivalent_once() {
    let bytes = shared_function_file(100, false);
    let doc = open(&bytes);
    let inks = ifpdf_info::inks_with(
        &doc,
        &ifpdf_info::Limits::default(),
        Some(ifpdf_inks::equivalent),
    )
    .expect("inks")
    .inks;
    let found: Vec<Option<[f64; 4]>> = inks
        .iter()
        .filter(|ink| ink.name.starts_with('S'))
        .map(|ink| {
            ink.definitions
                .first()
                .and_then(|definition| definition.equivalent)
        })
        .collect();
    assert_eq!(found.len(), 100);
    assert!(
        found
            .iter()
            .all(|value| *value == Some([1.0, 0.0, 0.0, 0.0])),
        "{found:?}"
    );
}

/// 70 different functions of 4 MB each — the common hook budget of 256 MB per call runs out, then
/// the equivalent is `null` and there is an `info.limit` record.
#[test]
#[ignore]
fn equivalent_budget_is_shared() {
    let bytes = shared_function_file(70, true);
    let doc = open(&bytes);
    let started = Instant::now();
    let report = ifpdf_info::info_with(
        &doc,
        &ifpdf_info::Limits::default(),
        Some(ifpdf_inks::equivalent),
    )
    .expect("info");
    let values: Vec<bool> = report
        .data
        .inks
        .iter()
        .filter(|ink| ink.name.starts_with('S'))
        .map(|ink| {
            ink.definitions
                .first()
                .is_some_and(|d| d.equivalent.is_some())
        })
        .collect();
    eprintln!(
        "70 functions × 4 MB: {:.2} s, with an equivalent {} of {}",
        started.elapsed().as_secs_f64(),
        values.iter().filter(|known| **known).count(),
        values.len()
    );
    assert!(values.iter().any(|known| *known));
    assert!(values.iter().any(|known| !*known));
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("ink equivalents")),
        "{:?}",
        report.notes
    );
}

/// 300 different Indexed over Separation `X` (different functions) — the bases of one name exceed
/// the limit (256): an `info.limit` record; the source of the first definition — `separation` (an
/// Indexed base is the installed space).
#[test]
fn bomb_indexed_bases_limited() {
    let mut content = String::new();
    let mut spaces = String::new();
    for k in 0..300 {
        spaces.push_str(&format!(
            "/I{k} [/Indexed [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 {}] /N 1>>] 0 <ff>] ",
            f64::from(k) / 300.0
        ));
        content.push_str(&format!("/I{k} cs 0 sc 0 0 1 1 re f\n"));
    }
    let bytes = Doc::one(content.as_bytes(), &format!("<</ColorSpace <<{spaces}>>>>")).bytes();
    let doc = open(&bytes);
    let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default()).expect("info");
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("Separation bases")),
        "{:?}",
        report.notes
    );
    let ink = report
        .data
        .inks
        .iter()
        .find(|ink| ink.name == "X")
        .expect("X");
    assert_eq!(
        ink.definitions.first().map(|definition| definition.source),
        Some(ifpdf_info::DefSource::Separation)
    );
}

/// 400 DeviceN arrays `array(k)` (objects from 1000, in the page resources) and shared objects
/// `shared`; the plan by ticket `ticket`. A shared object of 10⁵ elements is resolved once per
/// `ObjId`: 400 resolutions — 4·10⁷ elements, more than the plan work limit 2^25 (`pdf.limit`).
///
fn shared_place_plan(
    array: impl Fn(u32) -> String,
    shared: &[(u32, Vec<u8>)],
    ticket: &Ticket,
) -> Result<ifpdf_inks::Plan, ifpdf_inks::Error> {
    let count = 400u32;
    let spaces: String = (0..count)
        .map(|k| format!("/C{k} {} 0 R ", 1000 + k))
        .collect();
    // The page does not paint: the census `info` is not measured here.
    let mut doc = Doc::one(b"0 0 10 10 re f", "<</ColorSpace 5 0 R>>")
        .obj(5, format!("<<{spaces}>>").as_bytes())
        .obj(
            100,
            b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
        );
    for (number, body) in shared {
        doc = doc.obj(*number, body);
    }
    for k in 0..count {
        doc = doc.obj(1000 + k, array(k).as_bytes());
    }
    plan(&open(&doc.bytes()), ticket)
}

/// Array `[/N0 … /N{count−1}]`.
fn big_names(count: usize) -> Vec<u8> {
    let list: String = (0..count).map(|k| format!("/N{k} ")).collect();
    format!("[{list}]").into_bytes()
}

/// S5: a shared names array of 10⁵ at 400 NChannel with their own `/Process /Components`.
#[test]
fn bomb_shared_devicen_names_once() {
    let planned = shared_place_plan(
        |_| {
            "[/DeviceN 6 0 R /DeviceGray 100 0 R <</Subtype /NChannel /Process \
             <</ColorSpace /DeviceCMYK /Components [/Cyan]>>>>]"
                .to_string()
        },
        &[(6, big_names(100_000))],
        &Ticket::default(),
    );
    planned.expect("plan");
}

/// S5: a shared attributes dictionary of 10⁵ elements at 400 DeviceN (not NChannel).
#[test]
fn bomb_shared_devicen_attributes_once() {
    let pad = "0 ".repeat(100_000);
    let planned = shared_place_plan(
        |_| "[/DeviceN [/A] /DeviceGray 100 0 R 7 0 R]".to_string(),
        &[(
            7,
            format!("<</Subtype /DeviceN /Pad [{pad}]>>").into_bytes(),
        )],
        &Ticket::default(),
    );
    planned.expect("plan");
}

/// S5: a shared `/Process` with `/Components` of 10⁵ names at 400 NChannel.
#[test]
fn bomb_shared_process_components_once() {
    let mut process = b"<</ColorSpace /DeviceCMYK /Components ".to_vec();
    process.extend(big_names(100_000));
    process.extend(b">>");
    let planned = shared_place_plan(
        |_| "[/DeviceN [/A] /DeviceGray 100 0 R <</Subtype /NChannel /Process 7 0 R>>]".to_string(),
        &[(7, process)],
        &Ticket::default(),
    );
    planned.expect("plan");
}

/// A shared array of 10⁶ names at 2,000 DeviceN arrays, an empty ticket (before the fix — 39 s and
/// 2.4 GB: an array copy per reference).
#[test]
#[ignore]
fn shared_names_2000_arrays() {
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>")
        .obj(6, &big_names(1_000_000))
        .obj(
            100,
            b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
        );
    for k in 0..2_000u32 {
        doc = doc.obj(1000 + k, b"[/DeviceN 6 0 R /DeviceGray 100 0 R]");
    }
    let bytes = doc.bytes();
    timed_plan("10⁶ names × 2,000 DeviceN", &bytes, &Ticket::default()).expect("plan");
}

/// 400 NChannel with a shared `/Process 7 0 R` (`/Components` of 10⁵ names) and 250 own names each
/// — the `/Components` place is one, its spot inks are united: membership — by set (work — the spot
/// inks), a walk over a growing list — 250 · 250 · Σk ≈ 5·10⁹ checks, more than the plan work
/// limit.
#[test]
fn bomb_components_union_by_set() {
    let mut process = b"<</ColorSpace /DeviceCMYK /Components ".to_vec();
    process.extend(big_names(100_000));
    process.extend(b">>");
    let planned = shared_place_plan(
        |k| {
            let names: String = (250 * k..250 * (k + 1))
                .map(|n| format!("/N{n} "))
                .collect();
            format!(
                "[/DeviceN [{names}] /DeviceGray 100 0 R <</Subtype /NChannel /Process 7 0 R>>]"
            )
        },
        &[(7, process)],
        &Ticket::default(),
    );
    planned.expect("plan");
}

/// The first spot ink has a Lab with a reference to a stream of 255.5 MB of zeros (Flate) — of the
/// common budget for unpacking signatures (256 MB) 512 KB remains; then SA and SB with type 0
/// functions of one dictionary on 1 MB of samples (C = t and M = t): their unpacking for a
/// signature is refused too, the value signatures are the object's own — the equivalent of SB is
/// its own (0, 1, 0, 0), the `info.limit` note about signatures is there.
///
#[test]
#[ignore]
fn signature_budget_keeps_equivalents_apart() {
    // The rest of the common signature budget (256 MB) after the stream — 512 KB: fewer samples
    // than SA.
    let zeros = vec![0u8; (256 << 20) - (512 << 10)];
    let junk = common::stream("/Filter /FlateDecode", &ifpdf_cos::testing::zlib(&zeros));
    drop(zeros);
    let function = |last: [u8; 4]| {
        let mut samples = vec![0u8; 1 << 20];
        let at = samples.len() - 4;
        samples[at..].copy_from_slice(&last);
        common::stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [262144] \
             /BitsPerSample 8 /Filter /FlateDecode",
            &ifpdf_cos::testing::zlib(&samples),
        )
    };
    let bytes = Doc::one(
        b"/S0 cs 1 scn 0 0 1 1 re f /SA cs 1 scn 0 0 1 1 re f /SB cs 1 scn 0 0 1 1 re f",
        "<</ColorSpace <</S0 [/Separation /S0 [/Lab 400 0 R] 100 0 R] \
         /SA [/Separation /SA /DeviceCMYK 600 0 R] /SB [/Separation /SB /DeviceCMYK 601 0 R]>>>>",
    )
    .obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [100 0 0] /N 1>>",
    )
    .obj(400, b"<</WhitePoint [0.95 1 1.09] /Junk 401 0 R>>")
    .obj(401, &junk)
    .obj(600, &function([255, 0, 0, 0]))
    .obj(601, &function([0, 255, 0, 0]))
    .bytes();
    let started = Instant::now();
    let report = ifpdf_info::info_with(
        &open(&bytes),
        &ifpdf_info::Limits::default(),
        Some(ifpdf_inks::equivalent),
    )
    .expect("info");
    eprintln!(
        "signatures over the budget: info {:.2} s",
        started.elapsed().as_secs_f64()
    );
    let equivalent = |name: &str| {
        report
            .data
            .inks
            .iter()
            .find(|ink| ink.name == name)
            .and_then(|ink| ink.definitions.first())
            .and_then(|definition| definition.equivalent)
    };
    assert_eq!(equivalent("SA"), Some([1.0, 0.0, 0.0, 0.0]));
    assert_eq!(equivalent("SB"), Some([0.0, 1.0, 0.0, 0.0]));
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("signatures")),
        "{:?}",
        report.notes
    );
}

/// 5 DeviceN arrays of 999,000 different names (54 MB), an empty ticket (before the fix — a
/// 4.78 GB peak, about 950 B per name).
#[test]
#[ignore]
fn plan_memory_5m_names() {
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    for a in 0..5u32 {
        let list: String = (0..999_000).map(|k| format!("/N{a}x{k} ")).collect();
        doc = doc.obj(
            10 + a,
            format!("[/DeviceN [{list}] /DeviceGray 100 0 R]").as_bytes(),
        );
    }
    let bytes = doc.bytes();
    timed_plan("5 × 999,000 names", &bytes, &Ticket::default()).expect("plan");
}

/// A12 (part 2): a stream of 10⁶ `scn` operators with a converted space — the replacement of all
/// (`convert.inks ["X"]`) in one lexical pass; the output — an edit of every `scn`.
#[test]
#[ignore]
fn convert_scn_1m() {
    let mut content = String::from("/X cs\n");
    for k in 0..1_000_000u32 {
        content.push_str(&format!("{} scn\n", k % 100 / 10));
    }
    let page = Page::new(content.as_bytes(), "<</ColorSpace <</X 5 0 R>>>>");
    let bytes = Doc::new(vec![page])
        .obj(
            5,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]",
        )
        .bytes();
    let ticket = Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["X".to_string()],
            ..Default::default()
        }),
    };
    let started = Instant::now();
    let edited = edit(&bytes, &ticket).expect("edit");
    eprintln!(
        "10⁶ scn: input {} bytes, output {} bytes, {:.2} s",
        bytes.len(),
        edited.bytes.len(),
        started.elapsed().as_secs_f64()
    );
    let inks = ifpdf_info::inks_with(&open(&edited.bytes), &ifpdf_info::Limits::default(), None)
        .expect("inks")
        .inks;
    assert!(inks.iter().all(|ink| ink.name != "X"));
}

//
//
//
#[test]
#[ignore]
fn convert_devicen_image_4m_colors() {
    let side = 2048u32;
    let mut data = Vec::with_capacity((side * side * 4) as usize);
    for k in 0..side * side {
        data.extend_from_slice(&[k as u8, (k >> 8) as u8, (k >> 16) as u8, (k >> 3) as u8]);
    }
    let image = common::stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent 8 /ColorSpace [/DeviceN [/X /Y /Z /W] /DeviceCMYK 6 0 R]"
        ),
        &data,
    );
    let function = common::stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 4 1 roll 0.5 mul }",
    );
    let page = Page::new(
        b"q 100 0 0 100 0 0 cm /Im Do Q",
        "<</XObject <</Im 5 0 R>>>>",
    );
    let bytes = Doc::new(vec![page])
        .obj(5, &image)
        .obj(6, &function)
        .bytes();
    let ticket = Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["*".to_string()],
            ..Default::default()
        }),
    };
    let started = Instant::now();
    let edited = edit(&bytes, &ticket).expect("edit");
    let spent = started.elapsed().as_secs_f64();
    eprintln!(
        "DeviceN 2048²×4, 2^22 samples: {:.2} s, {:.1} MB samples/s, output {} bytes",
        spent,
        data.len() as f64 / spent / 1e6,
        edited.bytes.len()
    );
    let inks = ifpdf_info::inks_with(&open(&edited.bytes), &ifpdf_info::Limits::default(), None)
        .expect("inks")
        .inks;
    assert!(inks.iter().all(|ink| ink.kind != ifpdf_info::InkKind::Spot));
}

/// A stream with Flate compression.
fn flate(content: &[u8]) -> Vec<u8> {
    let packed = ifpdf_cos::testing::zlib(content);
    let mut body = format!(
        "<</Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend(packed);
    body.extend(b"\nendstream");
    body
}

/// Page X (objects 3, 4), `/Contents` — `content` with compression.
fn packed_page(content: &[u8]) -> Vec<u8> {
    let x = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.8 0 0.4 0.2] /N 1>>]";
    Doc::one(b"", &format!("<</ColorSpace <</X {x}>>>>"))
        .obj(4, &flate(content))
        .bytes()
}

fn convert_x() -> Ticket {
    Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["X".into()],
            ..Default::default()
        }),
    }
}

//
//
//
#[test]
#[ignore]
fn operators_64mb_packed() {
    let mut content = b"/X cs 1 scn 0 0 1 1 re f\n".to_vec();
    content.extend(b"n\n".repeat(1 << 25));
    let bytes = packed_page(&content);
    eprintln!("file {} bytes", bytes.len());
    timed_plan("64 MiB n", &bytes, &convert_x()).expect("plan");
}

//
//
//
#[test]
#[ignore]
fn edits_64mb_packed() {
    let mut content = b"/X cs\n".to_vec();
    content.extend(b"0.5 scn\n".repeat(1 << 23));
    let bytes = packed_page(&content);
    eprintln!("file {} bytes", bytes.len());
    let planned = timed_plan("64 MiB scn", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Page X (objects 3, 4) with resources `extra`, `/Contents` — `content` with compression.
fn packed_page_with(content: &[u8], extra: &str, objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let x = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.8 0 0.4 0.2] /N 1>>]";
    let mut doc =
        Doc::one(b"", &format!("<</ColorSpace <</X {x}>> {extra}>>")).obj(4, &flate(content));
    for (number, body) in objects {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

/// The places of `Do` calls (a compressed stream, 4·10⁶ `Do` of a DeviceGray image after one
/// painting of X) — in the edit memory estimate: `pdf.limit` on the plan.
#[test]
#[ignore]
fn calls_do_4m_packed() {
    let mut content = b"/X cs 1 scn 0 0 1 1 re f\n".to_vec();
    content.extend(b"/I Do\n".repeat(4_000_000));
    let image = b"<</Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                  /BitsPerComponent 8 /Length 1>>\nstream\n\x80\nendstream"
        .to_vec();
    let bytes = packed_page_with(&content, "/XObject <</I 30 0 R>>", &[(30, image)]);
    eprintln!("file {} bytes", bytes.len());
    let planned = timed_plan("4·10⁶ Do", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// The same with `sh` (a DeviceGray shading): `pdf.limit` on the plan.
#[test]
#[ignore]
fn calls_sh_4m_packed() {
    let mut content = b"/X cs 1 scn 0 0 1 1 re f\n".to_vec();
    content.extend(b"/S sh\n".repeat(4_000_000));
    let shading = b"<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] \
                    /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>"
        .to_vec();
    let bytes = packed_page_with(&content, "/Shading <</S 30 0 R>>", &[(30, shading)]);
    eprintln!("file {} bytes", bytes.len());
    let planned = timed_plan("4·10⁶ sh", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// Places with a colour from the caller, collected by the interpreter, — in the same estimate. A
/// form of 1.3·10⁶ `0.5 scn` (compressed), called after `/DeviceGray cs`: the place records and
/// the copy for the interpreter — within the limit, what the run collected — beyond: `pdf.limit`
/// on the plan (no stream edits: the space is not converted).
#[test]
#[ignore]
fn found_1300k_packed() {
    let content = b"/X cs 1 scn 0 0 1 1 re f /DeviceGray cs /F Do\n";
    let body = b"0.5 scn\n".repeat(1_300_000);
    let packed = ifpdf_cos::testing::zlib(&body);
    let form = format!(
        "<</Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources <<>> \
         /Filter /FlateDecode /Length {}>>",
        packed.len()
    );
    let mut stream = format!("{form}\nstream\n").into_bytes();
    stream.extend(packed);
    stream.extend(b"\nendstream");
    let bytes = packed_page_with(content, "/XObject <</F 30 0 R>>", &[(30, stream)]);
    eprintln!("file {} bytes", bytes.len());
    let planned = timed_plan("1.3·10⁶ places", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// N = 400 shadings, all with g — one type 4 with a flat body of about 880 KB (compressed), f of
/// each its own — 400 different composition programs: their length goes into the new streams
/// (`file_bytes`, R15) — `pdf.limit` on the plan.
#[test]
#[ignore]
fn calc_programs_400() {
    let mut body = String::from("{ ");
    body.push_str(&"dup pop ".repeat(110_000));
    body.push_str("0.8 mul 0 0 0 }");
    let mut shadings = String::new();
    let mut doc = Doc::one(b"/S0 sh", "<</Shading 5 0 R>>")
        .obj(
            31,
            &flate_dict(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                body.as_bytes(),
            ),
        )
        .obj(32, b"[/Separation /X /DeviceCMYK 31 0 R]");
    for i in 0..400u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc = doc.obj(
            100 + i,
            format!(
                "<</ShadingType 2 /ColorSpace 32 0 R /Coords [0 0 100 0] /Function \
                 <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N {}>>>>",
                1 + i
            )
            .as_bytes(),
        );
    }
    let bytes = doc.obj(5, format!("<<{shadings}>>").as_bytes()).bytes();
    eprintln!("file {} bytes", bytes.len());
    let planned = timed_plan("400 programs", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// A stream with the dictionary `dict` and Flate compression.
fn flate_dict(dict: &str, content: &[u8]) -> Vec<u8> {
    let packed = ifpdf_cos::testing::zlib(content);
    let mut body = format!(
        "<<{dict} /Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend(packed);
    body.extend(b"\nendstream");
    body
}

/// f = T — a stitching of 256 parts S with a narrow `/Encode`, S — a stitching of 2·10⁵ references
/// to one type 2 function; 1,024 shadings with f = T. The enumeration of parts at every entry — in
/// the count of the expansion links (256 entries × 2·10⁵ — beyond 2^20: `pdf.limit`), the parsing
/// of f by reference — one per object: the total is within 60 s.
///
#[test]
fn flatten_long_stitch_1024() {
    let (k, m) = (200_000usize, 256usize);
    let mut s = String::from("<</FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..k {
        s.push_str(&format!("{} ", i as f64 / k as f64));
    }
    s.push_str("] /Encode [");
    s.push_str(&"0 1 ".repeat(k));
    s.push_str("] /Functions [");
    s.push_str(&"41 0 R ".repeat(k));
    s.push_str("]>>");
    let mut t = String::from("<</FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..m {
        t.push_str(&format!("{} ", i as f64 / m as f64));
    }
    t.push_str("] /Encode [");
    t.push_str(&"0 0.000001 ".repeat(m - 1));
    t.push_str("0.999999 1 ] /Functions [");
    t.push_str(&"40 0 R ".repeat(m));
    t.push_str("]>>");
    let mut shadings = String::new();
    let mut doc = Doc::one(b"/S0 sh", "<</Shading 5 0 R>>")
        .obj(39, t.as_bytes())
        .obj(40, s.as_bytes())
        .obj(
            41,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
        )
        .obj(
            32,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0.8 0 0.4 0.2] /N 1>>]",
        );
    for i in 0..1024u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc = doc.obj(
            100 + i,
            b"<</ShadingType 2 /ColorSpace 32 0 R /Coords [0 0 100 0] /Function 39 0 R>>",
        );
    }
    let bytes = doc.obj(5, format!("<<{shadings}>>").as_bytes()).bytes();
    let planned = within(60, move || {
        timed_plan("stitching 1024", &bytes, &convert_x()).map(|_| ())
    });
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// 100 shadings with a sampled function (g — type 0), each with its own object f — a stitching of
/// 256 parts: the sampled function of each — 256 pieces of 1,024 CMYK samples (2 MB). The samples
/// of the sampled functions in the composition cache (about 205 MB) — within the limit
/// `file_bytes`, together with the written objects — not: `pdf.limit` on the plan.
#[test]
#[ignore]
fn sampled_written_100() {
    let parts = 256usize;
    let mut f = String::from("<</FunctionType 3 /Domain [0 1] /Bounds [");
    for i in 1..parts {
        f.push_str(&format!("{} ", i as f64 / parts as f64));
    }
    f.push_str("] /Encode [");
    f.push_str(&"0 1 ".repeat(parts));
    f.push_str("] /Functions [");
    f.push_str(&"41 0 R ".repeat(parts));
    f.push_str("]>>");
    let g = b"<</FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] \
              /BitsPerSample 8 /Length 8>>\nstream\n\x00\x00\x00\x00\xcc\x00\x66\x33\nendstream";
    let mut shadings = String::new();
    let mut doc = Doc::one(b"/S0 sh", "<</Shading 5 0 R>>")
        .obj(31, g)
        .obj(32, b"[/Separation /X /DeviceCMYK 31 0 R]")
        .obj(
            41,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
        );
    for i in 0..100u32 {
        shadings.push_str(&format!("/S{i} {} 0 R ", 100 + i));
        doc = doc.obj(300 + i, f.as_bytes()).obj(
            100 + i,
            format!(
                "<</ShadingType 2 /ColorSpace 32 0 R /Coords [0 0 100 0] /Function {} 0 R>>",
                300 + i
            )
            .as_bytes(),
        );
    }
    let bytes = doc.obj(5, format!("<<{shadings}>>").as_bytes()).bytes();
    eprintln!("file {} bytes", bytes.len());
    let planned = timed_plan("100 sampled functions", &bytes, &convert_x());
    if let Err(error) = &planned {
        eprintln!("{}", error.text);
    }
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// A DeviceN image of width 2^60 and height 0 — w · n · bpc overflows u64; sizes by saturating
/// multiplication, `pdf.limit`.
#[test]
fn image_width_2_60() {
    let image = common::stream(
        "/Type /XObject /Subtype /Image /Width 1152921504606846976 /Height 0 \
         /BitsPerComponent 8 /ColorSpace [/DeviceN [/X /Cyan] /DeviceCMYK 6 0 R]",
        b"",
    );
    let function = common::stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch 0 0 0 }",
    );
    let page = Page::new(
        b"q 100 0 0 100 0 0 cm /Im Do Q",
        "<</XObject <</Im 5 0 R>>>>",
    );
    let bytes = Doc::new(vec![page])
        .obj(5, &image)
        .obj(6, &function)
        .bytes();
    let planned = timed_plan("width 2^60", &bytes, &convert_x());
    assert_eq!(planned.err().map(|e| e.code), Some("pdf.limit".into()));
}

/// The limit of the edit memory estimate — the field `Limits::edit_memory` of the caller; the
/// `pdf.limit` text names the limit and what exhausted it.
#[test]
fn edit_memory_from_caller() {
    let resources = "<</ColorSpace <</X [/Separation /X /DeviceCMYK 6 0 R]>>>>";
    let content = "/X cs 0.5 scn 0 0 10 10 re f ".repeat(100);
    let bytes = Doc::one(content.as_bytes(), resources)
        .obj(
            6,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
        )
        .bytes();
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("file");
    assert!(plan(&doc, &convert_x()).is_ok());
    let tight = ifpdf_inks::Limits {
        edit_memory: 4096,
        ..ifpdf_inks::Limits::default()
    };
    let error = ifpdf_inks::plan_with(&doc, &convert_x(), &tight).expect_err("limit");
    assert_eq!(error.code, "pdf.limit");
    assert!(
        error.text.contains("Limits::edit_memory limit (4096 bytes"),
        "{}",
        error.text
    );
    assert!(
        error.text.contains("exhausted: colour edits"),
        "{}",
        error.text
    );
}

/// The shared part of `/Contents` of three pages — the first pass is free, each next one debits
/// its unpacked size from the common per-document `Limits::repeat_decoded`. A limit exactly for
/// two repeats — there is a plan; one byte less — `pdf.limit`, the text names the limit.
///
#[test]
fn repeat_decoded_shared_contents() {
    let resources = "<</ColorSpace <</X [/Separation /X /DeviceCMYK 20 0 R]>>>>";
    let content = "/X cs 0.5 scn 0 0 10 10 re f ".repeat(40);
    let page = Page::new(content.as_bytes(), resources);
    let mut doc = Doc::new(vec![page.clone(), page.clone(), page]).obj(
        20,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
    );
    for number in [5, 7] {
        doc = doc.obj(
            number,
            format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources {resources} \
                 /Contents 4 0 R>>"
            )
            .as_bytes(),
        );
    }
    let doc =
        Document::open(Bytes::from(doc.bytes()), &ifpdf_model::Limits::default()).expect("file");
    let size = content.len();
    let with = |repeat_decoded: usize| {
        let limits = ifpdf_inks::Limits {
            repeat_decoded,
            ..ifpdf_inks::Limits::default()
        };
        ifpdf_inks::plan_with(&doc, &convert_x(), &limits)
    };
    assert!(with(2 * size).is_ok());
    let error = with(2 * size - 1).expect_err("limit");
    assert_eq!(error.code, "pdf.limit");
    assert!(
        error.text.contains("Limits::repeat_decoded"),
        "{}",
        error.text
    );
}

/// A form 5 — `need` times `0.5 scn` with a colour from the caller (`/DeviceGray cs` before the
/// call: no edits, places for the interpreter exist), `views` annotation appearances, each also in
/// the page `/XObject`. The check 'annotation appearance and a form with a colour from the caller'
/// looks up the places of the stream by a key range: the time is linear (by enumerating all places
/// for each appearance — 21 s for 8·10⁵ × 5·10³).
///
fn views_and_needs(need: usize, views: u32) -> Vec<u8> {
    let names: String = (0..views)
        .map(|k| format!("/A{k} {} 0 R ", 10 + k))
        .collect();
    let annots: String = (0..views).map(|k| format!("{} 0 R ", 20_000 + k)).collect();
    let page = Page::new(
        b"/CS0 cs 0.5 scn 0 0 10 10 re f /DeviceGray cs /F Do /A0 Do",
        &format!(
            "<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>> /XObject <</F 5 0 R {names}>>>>"
        ),
    )
    .extra(&format!(" /MediaBox [0 0 100 100] /Annots [{annots}]"));
    let packed = ifpdf_cos::testing::zlib(&b"0.5 scn\n".repeat(need));
    let mut form = format!(
        "<</Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>> \
         /Filter /FlateDecode /Length {}>>\nstream\n",
        packed.len()
    )
    .into_bytes();
    form.extend(packed);
    form.extend(b"\nendstream");
    let mut doc = Doc::new(vec![page]).obj(5, &form);
    for k in 0..views {
        doc = doc
            .obj(
                10 + k,
                b"<</Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 12>>\nstream\n\
                  0 0 1 1 re f\nendstream",
            )
            .obj(
                20_000 + k,
                format!(
                    "<</Type /Annot /Subtype /Square /Rect [0 0 1 1] /AP <</N {} 0 R>>>>",
                    10 + k
                )
                .as_bytes(),
            );
    }
    doc.bytes()
}

/// V-Zh1 (heavy, release): 10⁵ places × 10³ appearances and 8·10⁵ × 10⁴ — the edit passes, the time
/// grows with the input size (numbers in the output), the large case within 10 s (by enumeration —
/// about 43 s).
#[test]
#[ignore]
fn views_times_needs_linear() {
    let mut times = Vec::new();
    for (need, views) in [(100_000, 1_000), (800_000, 10_000)] {
        let bytes = views_and_needs(need, views);
        let size = bytes.len();
        let seconds = within(10, move || {
            let started = Instant::now();
            let edited = edit(&bytes, &convert_x());
            (
                started.elapsed().as_secs_f64(),
                edited.map(|_| ()).map_err(|e| e.code),
            )
        });
        assert_eq!(seconds.1, Ok(()), "{need} × {views}");
        eprintln!("{need} × {views}: file {size} bytes, {:.2} s", seconds.0);
        times.push(seconds.0);
    }
    eprintln!("time ratio {:.1}", times[1] / times[0].max(1e-3));
}

/// Walk of `bytes` (entries up to 10⁶) with a fresh budget: result and seconds.
fn timed_walk(bytes: &[u8]) -> (Result<ifpdf_inks::walk::Walk, ifpdf_inks::Error>, f64) {
    let limits = ifpdf_model::Limits {
        entries: 1_000_000,
        ..ifpdf_model::Limits::default()
    };
    let doc = Document::open(Bytes::from(bytes.to_vec()), &limits).expect("file");
    let started = Instant::now();
    let walked = ifpdf_inks::walk::walk(&doc, &mut ifpdf_inks::plan::Budget::default());
    (walked, started.elapsed().as_secs_f64())
}

/// 6 000 NChannels with a CMYK `/Process`, each with its names array and `/Colorants` in
/// one object, give 12 000 places to drop `/Components` names from and about 30 000
/// containers; one pass over the containers, not one per place (before: 12 000 passes,
/// 3.6·10⁸ container visits).
#[test]
fn bomb_nchannel_process_places_one_pass() {
    let count = 6_000u32;
    let spaces: String = (0..count)
        .map(|k| {
            format!(
                "/C{k} [/DeviceN [/S{k} /Cy] /DeviceCMYK 100 0 R <</Subtype /NChannel /Process \
                 <</ColorSpace /DeviceCMYK /Components [/Cy /Ma /Ye /Bk]>> /Colorants <</S{k} \
                 [/Separation /S{k} /DeviceCMYK 100 0 R] /Cy [/Separation /Cy /DeviceCMYK 100 0 \
                 R]>>>>] "
            )
        })
        .collect();
    let bytes = Doc::one(b"0 0 10 10 re f", "<</ColorSpace 5 0 R>>")
        .obj(5, format!("<<{spaces}>>").as_bytes())
        .obj(
            100,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>",
        )
        .bytes();
    let (walked, seconds) = timed_walk(&bytes);
    let walked = walked.expect("traversal");
    eprintln!("{count} NChannel: {seconds:.2} s");
    // `/Cy` (place 0) leaves every names array and `/Colorants`; the spots stay.
    assert!(
        walked
            .containers
            .iter()
            .all(|c| c.names.iter().all(|name| name.as_bytes() != b"Cy"))
    );
    let spots = walked
        .containers
        .iter()
        .filter(|c| c.names.iter().any(|n| n.as_bytes().starts_with(b"S")))
        .count();
    assert!(spots >= count as usize, "{spots}");
    assert!(seconds < 5.0, "{seconds:.2} s");
}

/// 2 000 DeviceN with the attributes `attributes`, which hold the object `7 0 R`, `shared`;
/// `resources`: they are the page's `/ColorSpace` too.
fn shared_attributes_file(attributes: &str, shared: &[u8], resources: bool) -> Vec<u8> {
    let entries: String = (0..2_000u32)
        .map(|k| format!("/C{k} {} 0 R ", 1000 + k))
        .collect();
    let resources = match resources {
        true => format!("<</ColorSpace <<{entries}>>>>"),
        false => "<<>>".to_string(),
    };
    let mut doc = Doc::one(b"0 0 10 10 re f", &resources).obj(7, shared).obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    let space = format!("[/DeviceN [/A] /DeviceGray 100 0 R {attributes}]");
    for k in 0..2_000u32 {
        doc = doc.obj(1000 + k, space.as_bytes());
    }
    doc.bytes()
}

/// The attributes `7 0 R`, whose `/Process` holds `/Components` of `count` names.
fn shared_attributes(count: usize, resources: bool) -> Vec<u8> {
    let mut attributes =
        b"<</Subtype /NChannel /Process <</ColorSpace /DeviceRGB /Components ".to_vec();
    attributes.extend(big_names(count));
    attributes.extend(b">>>>");
    shared_attributes_file("7 0 R", &attributes, resources)
}

/// Direct attributes and `/Process`, `/Components 7 0 R` of `count` elements that are no names:
/// they do not count to the four components, so the array is read to its end.
fn shared_components(count: usize, resources: bool) -> Vec<u8> {
    let attributes =
        "<</Subtype /NChannel /Process <</ColorSpace /DeviceCMYK /Components 7 0 R>>>>";
    let components = format!("[{}]", "0 ".repeat(count));
    shared_attributes_file(attributes, components.as_bytes(), resources)
}

/// 2 000 DeviceN share NChannel attributes `7 0 R` whose `/Process` holds `/Components` of 10⁵
/// names. They are read once, charged to the walk budget (before: an uncharged copy of the
/// attributes per DeviceN, 2·10⁸ names). The conversion of their ink reads them once too
/// (before: 9.3 s, release). The same where they share the `/Components` array alone.
///
#[test]
fn bomb_shared_attributes_components_once() {
    for (what, file) in [
        (
            "attributes",
            shared_attributes as fn(usize, bool) -> Vec<u8>,
        ),
        ("components", shared_components),
    ] {
        let (walked, seconds) = timed_walk(&file(100_000, false));
        eprintln!("2 000 DeviceN, shared {what}: {seconds:.2} s");
        walked.expect("traversal");
        assert!(seconds < 5.0, "{what}: {seconds:.2} s");
        let files = [1, 100_000].map(|count| open(&file(count, true)));
        let ticket = Ticket {
            convert: Some(ifpdf_inks::Convert {
                inks: vec!["A".to_string()],
                ..Default::default()
            }),
        };
        let [one, many] = cpu_time::least(3, |index| {
            let (spent, planned) = cpu_time::spent(|| plan(&files[index], &ticket).expect("plan"));
            assert!(!planned.is_empty());
            spent
        });
        eprintln!("ticket, {what}: {one:.2?} {many:.2?}");
        let bound = one * 3 + Duration::from_millis(500);
        assert!(many <= bound, "{what}, 10⁵: {many:?}, one: {one:?}");
    }
}

/// 8 000 definitions, their keys not in sorted order, in the `/Colorants` of a DeviceN that is a
/// direct, painted `/ColorSpace` resource under a name of `length` bytes; beside it `others`
/// resources whose names have the same length and beginning.
fn long_name_file(length: usize, others: usize) -> Vec<u8> {
    let name = "N".repeat(length);
    let definitions: String = (0..8_000u32)
        .map(|k| k * 4_567 % 8_000)
        .map(|k| format!("/D{k} [/Separation /D{k} /DeviceGray 5 0 R]"))
        .collect();
    let others: String = (0..others)
        .map(|k| format!("/{}{k:02} /DeviceGray ", &name[2..]))
        .collect();
    let content = format!("/{name} cs 1 scn 0 0 5 5 re f");
    let resources = format!(
        "<</ColorSpace <<{others}/{name} [/DeviceN [/X] /DeviceGray 5 0 R \
         <</Colorants <<{definitions}>>>>]>>>>"
    );
    Doc::one(content.as_bytes(), &resources)
        .obj(5, b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>")
        .bytes()
}

/// The read of a value does not cost the length of the names on its path. Before, with the name
/// of 1 MB: `inks_with` 7.2 s, the walk 4.9 s (release).
#[test]
fn long_resource_name() {
    let files = [(1, 0), (1_000_000, 0), (100_000, 39)]
        .map(|(length, others)| open(&long_name_file(length, others)));
    let inks = |doc: &Document| {
        let (spent, report) = cpu_time::spent(|| {
            ifpdf_info::inks_with(doc, &ifpdf_info::Limits::default(), None).expect("inks")
        });
        assert_eq!(report.inks.len(), 8_001);
        spent
    };
    let walk = |doc: &Document| {
        let (spent, walked) = cpu_time::spent(|| {
            ifpdf_inks::walk::walk(doc, &mut ifpdf_inks::plan::Budget::default()).expect("walk")
        });
        assert!(walked.containers.len() > 8_000);
        spent
    };
    let [short, long, alike] = &files;
    let [short, long, alike, short_walk, long_walk] = cpu_time::least(3, |index| match index {
        0 => inks(short),
        1 => inks(long),
        2 => inks(alike),
        3 => walk(short),
        _ => walk(long),
    });
    eprintln!("inks {short:.2?} {long:.2?} {alike:.2?}, walk {short_walk:.3?} {long_walk:.3?}");
    let bound = short * 3 + Duration::from_millis(500);
    assert!(long <= bound, "1 MB: {long:?}, 1 byte: {short:?}");
    assert!(alike <= bound, "alike: {alike:?}, 1 byte: {short:?}");
    let bound = short_walk * 3 + Duration::from_millis(100);
    assert!(
        long_walk <= bound,
        "walk: {long_walk:?}, 1 byte: {short_walk:?}"
    );
}

/// 2 000 references to one name of 400 KB cost no copy each. The plan alone copies the names of the
/// walk; the conversion of A, in a DeviceN that a resource holds, copies the other inks of the
/// space.
#[test]
fn bomb_long_name_by_reference() {
    let file = |length: usize, resources: &str| {
        let names = "24 0 R ".repeat(2_000);
        let bytes = Doc::one(b"0 0 10 10 re f", resources)
            .obj(
                10,
                format!("[/DeviceN [/A {names}] /DeviceGray 100 0 R]").as_bytes(),
            )
            .obj(24, format!("/{}#00X", "N".repeat(length)).as_bytes())
            .obj(
                100,
                b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
            )
            .bytes();
        open(&bytes)
    };
    let ticket = Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["A".to_string()],
            ..Default::default()
        }),
    };
    for (what, resources, ticket) in [
        ("plan", "<<>>", Ticket::default()),
        ("ticket", "<</ColorSpace <</C 10 0 R>>>>", ticket),
    ] {
        let files = [1, 400_000].map(|length| file(length, resources));
        let [short, long] = cpu_time::least(3, |index| {
            let (spent, planned) = cpu_time::spent(|| plan(&files[index], &ticket).expect("plan"));
            assert_eq!(planned.is_empty(), what == "plan");
            spent
        });
        eprintln!("{what}: 1 byte {short:.2?}, 400 KB {long:.2?}");
        let bound = short * 3 + Duration::from_millis(40);
        assert!(long <= bound, "{what}, 400 KB: {long:?}, 1 byte: {short:?}");
    }
}

/// The comparisons of long names go to the work of the plan, so these files are refused. "readers":
/// 2 000 NChannel over one names array, with two attributes whose components are 1 MB each.
/// "places": 64 names arrays, each beside 64 `/Components` arrays, with two names of 1 MB that
/// differ in the last byte.
#[test]
fn bomb_long_names_are_charged() {
    let long = |last: &str| format!("/{}{last}", "N".repeat(1 << 20));
    let attributes = |space: &str, names: &str| {
        format!("<</Subtype /NChannel /Process <</ColorSpace /{space} /Components [{names}]>>>>")
    };
    let page = || Doc::one(b"0 0 10 10 re f", "<<>>");
    let space =
        |names: u32, held: u32| format!("[/DeviceN {names} 0 R /DeviceGray 100 0 R {held} 0 R]");
    let mut readers = page().obj(6, b"[/A]");
    for k in 0..2u32 {
        let names = ["C", "M", "Y"].map(|name| long(&format!("{name}{k}")));
        let names = format!("{}{}", names.concat(), long(""));
        readers = readers.obj(7 + k, attributes("DeviceCMYK", &names).as_bytes());
    }
    for k in 0..2_000u32 {
        readers = readers.obj(1000 + k, space(6, 7 + k % 2).as_bytes());
    }
    let mut places = page()
        .obj(24, long("1").as_bytes())
        .obj(25, long("2").as_bytes());
    for k in 0..64u32 {
        places = places
            .obj(200 + k, b"[24 0 R]")
            .obj(300 + k, attributes("DeviceRGB", "25 0 R").as_bytes());
    }
    for k in 0..64 * 64u32 {
        places = places.obj(1000 + k, space(200 + k / 64, 300 + k % 64).as_bytes());
    }
    for (what, doc) in [("readers", readers), ("places", places)] {
        let (walked, seconds) = timed_walk(&doc.bytes());
        eprintln!("long names, {what}: {seconds:.2} s");
        // Not `expect_err`: it would print the walk, gigabytes of names.
        let code = walked.err().map(|error| error.code);
        assert_eq!(code.as_deref(), Some("pdf.limit"), "{what}");
    }
}

/// The pass over a stream keeps no more nested `q` than the interpreter, which counts all the
/// streams of a page together: a deeper page is drawn by neither.
#[test]
fn nested_saves_beyond_the_interpreter() {
    let nested = |count| {
        let content = format!("/X cs 1 scn 0 0 1 1 re f {}", "q ".repeat(count));
        plan(&open(&packed_page(content.as_bytes())), &convert_x())
    };
    let error = nested(100_001).expect_err("a limit");
    assert_eq!(error.code, "pdf.limit", "{}", error.text);
    assert_eq!(error.object.map(|id| id.num), Some(4));
}

/// The depth the interpreter takes is converted.
#[test]
fn nested_saves_of_the_interpreter() {
    let content = format!("/X cs 1 scn 0 0 1 1 re f {}", "q ".repeat(100_000));
    let plan = plan(&open(&packed_page(content.as_bytes())), &convert_x()).expect("plan");
    assert!(!plan.is_empty());
}

/// Empty parts of `/Contents` shared by many pages have no bytes to charge, and each still takes a
/// place in the lists of each page.
#[test]
fn repeated_empty_contents_are_charged() {
    let resources = "<</ColorSpace <</X [/Separation /X /DeviceCMYK 20000 0 R]>>>>";
    let mut doc = Doc::new(vec![Page::new(b"/X cs 1 scn 0 0 1 1 re f", resources); 10]).obj(
        20_000,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
    );
    let parts: String = (0..100u32).map(|k| format!("{} 0 R ", 1000 + k)).collect();
    for k in 0..100 {
        doc = doc.obj(1000 + k, &common::stream("", b""));
    }
    for k in 0..10 {
        let page = format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources {resources} \
             /Contents [{} 0 R {parts}]>>",
            4 + 2 * k
        );
        doc = doc.obj(3 + 2 * k, page.as_bytes());
    }
    let limits = ifpdf_inks::Limits {
        repeat_decoded: 32 << 10,
        ..ifpdf_inks::Limits::default()
    };
    let error = ifpdf_inks::plan_with(&open(&doc.bytes()), &convert_x(), &limits);
    let error = error.expect_err("a limit");
    assert_eq!(error.code, "pdf.limit");
    assert!(
        error.text.contains("Limits::repeat_decoded"),
        "{}",
        error.text
    );
}

/// The hot path of the paints under overprint, two spaces in turn: `cs` with a space already read,
/// and a change of the space at each paint. The processor time of the plan; the peak of the memory
/// is that of `/usr/bin/time -l`. 400,000 repeats: `edit_memory` holds two edits and the place of a
/// colour for each.
#[test]
#[ignore]
fn paints_of_two_spaces_400k() {
    let mut content = String::from("/GS gs\n");
    for k in 0..400_000u32 {
        let space = if k % 2 == 0 { 'A' } else { 'B' };
        content.push_str(&format!("/{space} cs {} scn 0 0 m 9 0 l 9 9 l f\n", k % 10));
    }
    let tint = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>";
    let resources = format!(
        "<</ColorSpace <</A [/Separation /X /DeviceCMYK {tint}] \
         /B [/Separation /Y /DeviceCMYK {tint}]>> /ExtGState <</GS <</OP true /op true>>>>>>"
    );
    let bytes = Doc::one(content.as_bytes(), &resources).bytes();
    let ticket = Ticket {
        convert: Some(ifpdf_inks::Convert {
            inks: vec!["X".into(), "Y".into()],
            ..Default::default()
        }),
    };
    let doc = open(&bytes);
    let (time, planned) = cpu_time::spent(|| plan(&doc, &ticket));
    assert!(!planned.expect("plan").is_empty());
    println!("400k paints of two spaces: {:.3} s", time.as_secs_f64());
}

/// A sink that asks for nothing.
struct Nothing;
impl ifpdf_content::Sink for Nothing {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
}

/// `Limits::page_work` counts over the pages and over both passes, each quantity apart. Three pages
/// call one form that paints with the X of the caller under overprint and shows glyphs, so both the
/// overprint pass and the pass of places run; they name one `/Annots` array of two elements, which
/// a run walks uncounted. Catches a count of one pass or one that starts anew at a page or a pass,
/// a quantity left out and the shared array not counted.
#[test]
fn page_work_is_counted_over_pages_and_passes() {
    type Field = fn(&mut ifpdf_info::Work) -> &mut u64;
    let resources = "<</ColorSpace <</X [/Separation /X /DeviceCMYK 20 0 R]>> \
                     /ExtGState <</GS <</OP true /op true>>>> /XObject <</Fm 30 0 R>>>>";
    let page = Page::new(b"/GS gs /X cs /Fm Do", resources)
        .extra(" /MediaBox [0 0 100 100] /Annots 40 0 R");
    let font = "<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>";
    let content = b"0.5 scn 0 0 9 9 re f BT /F 9 Tf (abc) Tj ET";
    let bytes = Doc::new(vec![page; 3])
        .obj(
            20,
            b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
        )
        .obj(30, &common::form(content, font, ""))
        .obj(40, b"[41 0 R 41 0 R]")
        .obj(
            41,
            b"<</Type /Annot /Subtype /Square /F 2 /Rect [0 0 9 9]>>",
        )
        .bytes();
    let doc = open(&bytes);
    let interpreter =
        ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default()).expect("new");
    let spent: Vec<ifpdf_content::Spent> = (1..=3)
        .map(|number| {
            let page = doc.page(number).expect("page").expect("page");
            let (run, spent) = interpreter.value.run_measured(&page, &mut Nothing);
            run.expect("the page runs");
            spent
        })
        .collect();
    let sum = |share: fn(&ifpdf_content::Spent) -> u64| spent.iter().map(share).sum::<u64>();
    let rows: [(&str, u64, Field); 6] = [
        ("operators", sum(|s| s.operators), |w| &mut w.operators),
        ("bytes", sum(|s| s.bytes), |w| &mut w.bytes),
        ("work", sum(|s| s.work), |w| &mut w.work),
        ("decoded", sum(|s| s.decoded as u64), |w| &mut w.decoded),
        ("items", sum(|s| s.items as u64 + 2), |w| &mut w.items),
        ("glyphs", sum(|s| s.glyphs), |w| &mut w.glyphs),
    ];
    for (quantity, pages, field) in rows {
        assert!(pages > 0, "{quantity}");
        let with = |ceiling: u64| {
            let mut limits = ifpdf_inks::Limits::default();
            *field(&mut limits.page_work) = ceiling;
            ifpdf_inks::plan_with(&doc, &convert_x(), &limits)
        };
        assert!(
            with(2 * pages).is_ok(),
            "{quantity}: {:?}",
            with(2 * pages).err()
        );
        let error = with(2 * pages - 1).expect_err(quantity);
        assert_eq!(error.code, "pdf.limit", "{quantity}");
        let limit = format!("Limits::page_work.{quantity} limit");
        assert!(error.text.contains(&limit), "{}", error.text);
        assert_eq!(error.object.map(|id| id.num), Some(7), "the last page");
    }
}
