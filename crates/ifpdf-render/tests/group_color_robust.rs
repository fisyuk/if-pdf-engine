//! A5 and A6 of S1-29 (brief): colour bombs in groups and random scenes. `#[ignore]`, release, one
//! at a time:
//!
//! ```sh
//! /usr/bin/time -l cargo test --release -p ifpdf-render --test group_color_robust -- \
//!     --ignored --test-threads=1 <name>
//! ```
//!
//! A counting allocator and the peak formula — as in `transparency_bombs.rs` (A5 of S1-20: K = 3, C
//! = 16 MiB).
#![allow(unsafe_code)]

mod common;
// The shared A3 builder: part of it is needed only by `group_color.rs`.
#[allow(dead_code)]
#[path = "group_color/scene.rs"]
mod scene;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Error, Options, Rendered, Spent, render, render_measured};
use scene::{Doc, SPOT_REG};

/// The multiplier and the reserve of the peak formula (A5 of S1-20).
const K: u64 = 3;
const C: u64 = 16 << 20;

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: each call is passed to the system allocator as is; the counters are atomic.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was allocated by this same allocator with this `layout`.
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` and `layout` are from this allocator; the new size is not 0.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            grow(new_size);
            CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bombs — one at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    /// The peak above memory before the render, in bytes.
    peak: u64,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, content) = render_measured(&doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    Run {
        result,
        spent,
        content,
        peak,
    }
}

/// The peak in the formula: with planes — for `Ok`, without them — for a refusal before allocation.
fn check_peak(name: &str, run: &Run) {
    let planes = run.result.is_ok();
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = if planes {
        K * (run.spent.memory + content) + C
    } else {
        K * content + C
    };
    let outcome = match &run.result {
        Ok(_) => "Ok".to_string(),
        Err(e) => e.to_string(),
    };
    eprintln!(
        "{name}: {outcome}; peak {} MiB, render estimate {} MiB, interpreter {} MiB, bound {} MiB",
        run.peak >> 20,
        run.spent.memory >> 20,
        content >> 20,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: peak {} > {bound}", run.peak);
}

/// The result — `Ok` or a `Limit` of the list (`render.limit` of the render or the interpreter's
/// limit).
fn ok_or_limit(run: &Run, allowed: &[&str]) {
    match &run.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => {
            assert!(allowed.contains(what), "limit {what}, expected {allowed:?}")
        }
        Err(Error::Pdf(e)) if e.kind == ifpdf_model::ErrorKind::Limit => {}
        Err(e) => panic!("expected Ok or Limit {allowed:?}, got {e}"),
    }
}

/// 1,000 nested isolated groups `/CS /DeviceRGB` 100 × 100 pt, in each `/All` 0.5 and DeviceN
/// `[/Cyan /SpotA]` (0.5 0.5), 72 ppi: `Limit` (depth, memory) or `Ok`; the peak within the
/// formula.
#[test]
#[ignore]
fn nested_groups_all_and_devicen() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1000;
    let mut doc = Doc::new();
    doc.cs("SpA");
    let all = doc.cs("AllM");
    let dn = doc.cs("DnCA");
    let paint = format!("{all} 0.5 scn 10 10 30 30 re f {dn} 0.5 0.5 scn 50 50 30 30 re f\n");
    let mut inner = String::new();
    for _ in 0..n {
        let group = doc.group(Some("/DeviceRGB"), true, false);
        let body = format!("{paint}{inner}");
        let name = doc.form(&body, 100, 100, Some(&group));
        inner = format!("/{name} Do\n");
    }
    let pdf = doc.finish("", &format!("{SPOT_REG}\n{inner}"), 100, 100);
    let run = run(&pdf, &Options::new(72));
    check_peak("1 000 групп RGB с /All и DeviceN", &run);
    ok_or_limit(&run, &["depth", "memory"]);
}

/// An sRGB profile with a different date (bytes 24…35 of the ICC header): `i` — own profile.
fn dated_srgb(i: u32) -> Vec<u8> {
    let mut icc = SRGB.to_vec();
    let fields = [
        2000 + (i / 1440) as u16,
        1,
        1,
        ((i / 60) % 24) as u16,
        (i % 60) as u16,
        0,
    ];
    for (k, v) in fields.iter().enumerate() {
        icc[24 + 2 * k..26 + 2 * k].copy_from_slice(&v.to_be_bytes());
    }
    icc
}

/// 10,000 different Separation `/Cyan` with an alternate ICCBased (different profiles — the date)
/// in a page group `/CS /DeviceRGB`, 72 ppi: `Limit` `links` or `Ok`; the peak within the formula.
#[test]
#[ignore]
fn ten_thousand_icc_alternates() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 10_000u32;
    let mut doc = Doc::new();
    let mut content = String::new();
    for i in 0..n {
        let icc = doc.obj(stream("/N 3", &dated_srgb(i)));
        let cs = doc.custom(
            &format!("C{i}"),
            format!(
                "[/Separation /Cyan [/ICCBased {icc} 0 R] {}]",
                scene::f2("1 1 1", "0 0.5 1")
            ),
        );
        content.push_str(&format!("{cs} 1 scn {} {} 1 1 re f\n", i % 100, i / 100));
    }
    let pdf = doc.finish(
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        &content,
        100,
        100,
    );
    let run = run(&pdf, &Options::new(72));
    check_peak("10 000 Separation /Cyan с запасным ICCBased", &run);
    ok_or_limit(&run, &["links"]);
}

// ---------- A6 ----------

/// The render of the first page: opening and rendering may refuse, but not crash.
fn exercise(bytes: &[u8], options: &Options) -> Option<Result<String, String>> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    Some(
        render(&doc, &page, options)
            .map(|r| plates_hash(&to_gsref(&r.plates)))
            .map_err(|e| e.code().to_string()),
    )
}

/// The page census is ready (`ifpdf_render::missing` is empty; the compositor — as in the render);
/// `None` — the document or the census refused. The interpreter reads as the render reads, in the
/// gs reading: a group or mask `/CS /Foo` leaves the form undrawn or drops the mask there (brief
/// S1-194, D3; coordinator ruling of 2026-12-13 on the S1-194 K2 stop).
fn census_ready(bytes: &[u8]) -> Option<bool> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).ok()?;
    let page = doc.page(1)?.ok()?;
    let mut interpreter = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
        .ok()?
        .value;
    interpreter.set_gs_reading(true);
    let outcome = interpreter.inks(&page).ok()?;
    let mut features = outcome.features.clone();
    if ifpdf_render::compositor_enabled(&doc, &page, true, &features).ok()? {
        features.insert(ifpdf_content::Feature::GsCompositor);
    }
    Some(ifpdf_render::missing(&features).is_empty())
}

/// The painting spaces of the builder: P, A, spot colourants, Cal, ICCBased, Lab.
const SPACES: [&str; 24] = [
    "SepCm", "SepKg", "SepKk", "SepMr", "SepYi", "DnCMY", "DnCA", "DnAll", "AllM", "AllKi", "AllG",
    "AllCal", "SpA", "SepCal", "IdxC", "IdxCal", "iccS", "iccW", "iccP", "iccG", "iccI", "CalRGB",
    "CalGray", "Lab",
];

/// The `/CS` of groups and masks: Device, ICCBased from fixtures, Cal, Lab, garbage.
const GROUP_CS: [&str; 16] = [
    "",
    "/DeviceGray",
    "/DeviceRGB",
    "/DeviceCMYK",
    "iccS",
    "iccW",
    "iccP",
    "iccG",
    "iccI",
    "CalRGB",
    "CalGray",
    "Lab",
    "/Foo",
    "5",
    "[/ICCBased 99999 0 R]",
    "[/Separation /All /DeviceGray << >>]",
];

const MODES: [&str; 6] = [
    "Normal",
    "Multiply",
    "Difference",
    "Luminosity",
    "Foo",
    "Screen",
];

fn number(rng: &mut Lcg) -> String {
    match rng.below(10) {
        0 => "0".into(),
        1 => "1".into(),
        2 => "-0.5".into(),
        3 => "1.5".into(),
        4 => "100000".into(),
        _ => format!("{:.4}", rng.unit()),
    }
}

fn group_cs(doc: &mut Doc, rng: &mut Lcg) -> String {
    let cs = GROUP_CS[rng.below(GROUP_CS.len() as u64) as usize];
    match cs {
        "" => String::new(),
        c if c.starts_with('/') || c.starts_with('[') || c == "5" => format!(" /CS {c}"),
        c => format!(" /CS {}", doc.array(c)),
    }
}

/// A tile: space and components (the number is arbitrary), state, position.
fn tile(doc: &mut Doc, rng: &mut Lcg) -> String {
    let paint = match rng.below(8) {
        0 => format!(
            "{} {} {} {} k",
            number(rng),
            number(rng),
            number(rng),
            number(rng)
        ),
        1 => format!("{} {} {} rg", number(rng), number(rng), number(rng)),
        2 => format!("{} g", number(rng)),
        _ => {
            let space = SPACES[rng.below(SPACES.len() as u64) as usize];
            let cs = doc.cs(space);
            let n = 1 + rng.below(4);
            let values: Vec<String> = (0..n).map(|_| number(rng)).collect();
            format!("{cs} {} scn", values.join(" "))
        }
    };
    let state = match rng.below(6) {
        0 => "/Half gs ".to_string(),
        1 => "/Op gs ".to_string(),
        2 => "/Mul gs ".to_string(),
        3 => "/Dif gs ".to_string(),
        4 => {
            let name = format!("E{}", rng.below(1000));
            let mode = MODES[rng.below(MODES.len() as u64) as usize];
            let body = format!("<< /ca {} /BM /{mode} >>", number(rng));
            format!("/{} gs ", doc.extg(&name, &body))
        }
        _ => String::new(),
    };
    let (x, y) = (rng.below(90), rng.below(90));
    let (w, h) = (1 + rng.below(40), 1 + rng.below(40));
    format!("q {state}{paint} {x} {y} {w} {h} re f Q\n")
}

/// The body: tiles, images, groups and masks with a random `/CS` and `/BC`.
fn body(doc: &mut Doc, rng: &mut Lcg, depth: u32) -> String {
    let mut out = String::new();
    for _ in 0..1 + rng.below(5) {
        let kind = if depth >= 3 { 0 } else { rng.below(6) };
        match kind {
            0..=2 => out.push_str(&tile(doc, rng)),
            3 => {
                let cs = group_cs(doc, rng);
                let i = rng.below(2) == 0;
                let k = rng.below(4) == 0;
                let inner = body(doc, rng, depth + 1);
                let name = doc.form(
                    &inner,
                    100,
                    100,
                    Some(&format!("<< /S /Transparency{cs} /I {i} /K {k} >>")),
                );
                out.push_str(&format!("/{name} Do\n"));
            }
            4 => {
                let cs = group_cs(doc, rng);
                let inner = body(doc, rng, depth + 1);
                let name = doc.form(
                    &inner,
                    100,
                    100,
                    Some(&format!("<< /S /Transparency{cs} >>")),
                );
                let id: u32 = name[2..].parse().unwrap();
                let bc = if rng.below(2) == 0 {
                    let n = rng.below(6);
                    let v: Vec<String> = (0..n).map(|_| number(rng)).collect();
                    format!(" /BC [{}]", v.join(" "))
                } else {
                    String::new()
                };
                let s = if rng.below(3) == 0 {
                    "Alpha"
                } else {
                    "Luminosity"
                };
                let gs = format!("SM{}", rng.below(1000));
                doc.extg(
                    &gs,
                    &format!("<< /SMask << /Type /Mask /S /{s} /G {id} 0 R{bc} >> >>"),
                );
                out.push_str(&format!("q /{gs} gs 0 0 0 1 k 0 0 100 100 re f Q\n"));
            }
            _ => {
                let (space, data): (&str, &[u8]) = match rng.below(3) {
                    0 => ("SepCm", &[255, 128]),
                    1 => ("CalRGB", &[10, 20, 30, 200, 100, 50]),
                    _ => ("AllM", &[64, 192]),
                };
                let space = doc.array(space);
                let name = doc.image(&space, 2, 1, data);
                out.push_str(&format!(
                    "q 40 0 0 20 {} {} cm /{name} Do Q\n",
                    rng.below(60),
                    rng.below(80)
                ));
            }
        }
    }
    out
}

fn random_page(rng: &mut Lcg) -> Vec<u8> {
    let mut doc = Doc::new();
    doc.cs("SpA");
    let content = body(&mut doc, rng, 0);
    let page = match rng.below(3) {
        0 => {
            let cs = group_cs(&mut doc, rng);
            format!("/Group << /S /Transparency{cs} >>")
        }
        _ => String::new(),
    };
    doc.finish(&page, &format!("{SPOT_REG}\n{content}"), 100, 100)
}

/// Kinds after the pass (brief R5): the census does not predict them, the render refuses `NotReady`
/// only after the pass — an allowed discrepancy 'the census is ready, the render is not ready'. The
/// rows are parts of the refusal text. None since S1-280 P2: the two refusals of the internal mask
/// profiles (an RGB or Lab colour in a nested mask group with an internal CMYK, a buffer conversion
/// between the internal mask profiles) are drawn by research 38.
const AFTER_PASS: [&str; 0] = [];

/// The text of the `NotReady` refusal of the render (kinds by tasks).
fn not_ready_kind(bytes: &[u8], options: &Options) -> String {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    match render(&doc, &page, options) {
        Err(ifpdf_render::Error::NotReady(missing)) => missing
            .iter()
            .map(|m| format!("{}: {:?} {:?}", m.task, m.features, m.kinds))
            .collect::<Vec<_>>()
            .join("; "),
        other => format!("{:?}", other.map(|_| "Ok").map_err(|e| e.code())),
    }
}

/// Scenes: no panic; two renders — equal hashes; every hundredth page in four threads — the same
/// hashes.
fn scenes(n: usize, seed: u64) {
    let mut rng = Lcg(seed);
    let mut options = Options::new(72);
    let mut results = [0usize; 4];
    let mut unknown: Vec<String> = Vec::new();
    let mut unknown_over = 0usize;
    for k in 0..n {
        let pdf = random_page(&mut rng);
        options.draft = k % 4 == 0;
        let first = exercise(&pdf, &options);
        let second = exercise(&pdf, &options);
        assert_eq!(first, second, "scene {k}: two renders");
        if k % 100 == 0 {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let pdf = pdf.clone();
                    let options = options.clone();
                    std::thread::spawn(move || exercise(&pdf, &options))
                })
                .collect();
            for t in threads {
                assert_eq!(t.join().unwrap(), first, "scene {k}: four threads");
            }
        }
        // Census ⇔ render (diff review of S1-29, M5): without a 'draft' the render is not
        // `NotReady` ⇔ the census is ready; discrepancies — only the kinds after the pass.
        if !options.draft
            && let Some(ready) = census_ready(&pdf)
        {
            let not_ready = matches!(&first, Some(Err(code)) if code == "render.not_ready");
            if ready == not_ready {
                let kind = not_ready_kind(&pdf, &options);
                if not_ready && AFTER_PASS.iter().any(|k| kind.contains(k)) {
                    results[3] += 1;
                } else if unknown.len() < 20 {
                    let census = if ready {
                        "готова"
                    } else {
                        "не готова"
                    };
                    unknown.push(format!(
                        "scene {k}: census {census}, render {first:?} {kind}"
                    ));
                } else {
                    unknown_over += 1;
                }
            }
        }
        match first {
            Some(Ok(_)) => results[0] += 1,
            Some(Err(_)) => results[1] += 1,
            None => results[2] += 1,
        }
    }
    eprintln!(
        "random scenes S1-29: {n}, Ok {}, Err {}, did not open {}; census ready, render refused after the pass — {}",
        results[0], results[1], results[2], results[3]
    );
    assert!(
        unknown.is_empty(),
        "census ⇔ render: divergences outside the kinds after the pass {} (and {unknown_over} more):\n{}",
        unknown.len(),
        unknown.join("\n")
    );
}

/// 300 random scenes — in every run.
#[test]
fn random_scenes() {
    scenes(300, 0x5129_a6a6);
}

/// 100,000 random scenes (brief A6) — release.
#[test]
#[ignore]
fn random_scenes_100k() {
    scenes(100_000, 0x5129_a6a7);
}
