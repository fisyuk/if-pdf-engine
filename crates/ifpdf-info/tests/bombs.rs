//! Bombs. The heavy ones — `#[ignore]`, release, one at a time under `/usr/bin/time -l`:
//! `cargo test --release -p ifpdf-info --test bombs -- --ignored --exact <name>`.
//!
//!
//! The allocator of this binary counts bytes only in the thread where counting is on
//! (`allocated_peak`) — the other tests of the binary do not disturb it.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::Instant;

use ifpdf_content::{Interpreter, Options};
use ifpdf_info::{Limits, Report, info};
use ifpdf_model::{Bytes, Document};

// ---------- counting of allocated bytes ----------

struct Counting;

thread_local! {
    /// Balance and the greatest balance of the bytes allocated by a thread while counting is on
    /// (`Some`).
    static LIVE: Cell<Option<(i64, i64)>> = const { Cell::new(None) };
}

fn live(delta: i64) {
    let _ = LIVE.try_with(|cell| {
        if let Some((now, peak)) = cell.get() {
            let now = now + delta;
            cell.set(Some((now, peak.max(now))));
        }
    });
}

// SAFETY: each call is passed to the system allocator as is; the count is in the thread's `Cell`
// without a destructor (access does not allocate memory).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            live(layout.size() as i64);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            live(layout.size() as i64);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` was allocated by this same allocator with this `layout`.
        unsafe { System.dealloc(pointer, layout) };
        live(-(layout.size() as i64));
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: `pointer` and `layout` are from this allocator; the new size is not 0.
        let moved = unsafe { System.realloc(pointer, layout, size) };
        if !moved.is_null() {
            live(size as i64 - layout.size() as i64);
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The greatest growth of the bytes allocated by a thread during `f`.
fn allocated_peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LIVE.with(|cell| cell.set(Some((0, 0))));
    let value = f();
    let (_, peak) = LIVE.with(|cell| cell.replace(None)).unwrap_or_default();
    (value, peak as usize)
}

thread_local! {
    /// The peak of the allocated memory during the last `info` call in [`timed_with`] of this
    /// thread, bytes.
    static INFO_PEAK: Cell<usize> = const { Cell::new(0) };
}

/// File of bodies: catalog 1, classic table.
fn build(objects: &BTreeMap<u32, Vec<u8>>, trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let size = objects.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in objects {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R {trailer}>>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// `count` pages (objects from 1000) with shared content 4 and resources at `/Pages`.
fn shared_pages(count: u32, resources: &str, content: Vec<u8>) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", 1000 + index))
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count {count} /Resources {resources}>>")
            .into_bytes(),
    );
    objects.insert(4, content);
    for index in 0..count {
        objects.insert(
            1000 + index,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>".to_vec(),
        );
    }
    objects
}

/// Parse limits of a file of 100 000 pages: 400 000 xref entries.
/// `Document::open` is called by the caller, not by `info` (R11).
fn file_limits() -> ifpdf_model::Limits {
    ifpdf_model::Limits {
        entries: 400_000,
        ..ifpdf_model::Limits::default()
    }
}

fn timed(label: &str, bytes: &[u8]) -> (Report, f64) {
    timed_with(label, bytes, &file_limits())
}

/// FNV-1a 64 of the `Debug` of the data: two runs of a bomb are compared by the hash.
///
fn digest(report: &Report) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in format!("{:?}", report.data).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// As [`timed`], with the parse limits `limits`; the open time is printed too.
fn timed_with(label: &str, bytes: &[u8], limits: &ifpdf_model::Limits) -> (Report, f64) {
    let started = Instant::now();
    let doc = Document::open(Bytes::from(bytes.to_vec()), limits).expect("the file opens");
    let opened = started.elapsed().as_secs_f64();
    let started = Instant::now();
    let (report, peak) = allocated_peak(|| info(&doc, &Limits::default()));
    let report = report.expect("info");
    let seconds = started.elapsed().as_secs_f64();
    INFO_PEAK.with(|cell| cell.set(peak));
    eprintln!(
        "{label}: open {opened:.2} s, info {seconds:.2} s, allocated at the peak {:.1} MiB, data {:016x}",
        peak as f64 / MIB as f64,
        digest(&report)
    );
    common::schema::check(&report.data);
    (report, seconds)
}

fn numbers(report: &Report) -> Vec<(Vec<[u32; 2]>, Option<String>)> {
    report
        .data
        .pages
        .iter()
        .map(|page| {
            (
                page.numbers.clone(),
                page.error.as_ref().map(|error| error.code.clone()),
            )
        })
        .collect()
}

/// 100 000 identical pages with their own `/Resources`: one record. Now an inherited direct
/// `/Resources` costs its subtree, which [`hundred_thousand_pages_inherited_resources`] holds; the
/// test stays as it is.
///
#[test]
#[ignore]
fn hundred_thousand_equal_pages() {
    let mut objects = shared_pages(100_000, "<<>>", stream("", b"0 0 10 10 re f"));
    for index in 0..100_000 {
        objects.insert(
            1000 + index,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <<>>>>"
                .to_vec(),
        );
    }
    let (report, _) = timed("100,000 pages", &build(&objects, ""));
    assert_eq!(numbers(&report), [(vec![[1, 100_000]], None)]);
}

/// Elements of pages 1 and `last`: census, then `inks`.
///
fn page_items(bytes: &[u8], limits: &ifpdf_model::Limits, last: usize) -> [u64; 4] {
    let doc = Document::open(Bytes::from(bytes.to_vec()), limits).expect("file");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("layers")
        .value;
    let mut items = [0; 4];
    for (index, number) in [1, last].into_iter().enumerate() {
        let page = doc.page(number).expect("page").expect("page");
        let (_, census) = interpreter.census_measured(&page, &mut ifpdf_content::NoSink);
        let (_, inks) = interpreter.inks_measured(&page);
        items[index] = census.items as u64;
        items[2 + index] = inks.items as u64;
    }
    items
}

/// Elements of a page with `/Resources <<>>` at `/Pages`: the page dictionary `<</Type /Page
/// /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>` — 4 pairs and 4 elements, 8; the
/// stream dictionary `<</Length …>>` — 1; the subtree `<<>>` — 1 (not less than 1). The `/Pages`
/// node with `/Kids` is not charged by the run (it was 100 013).
const INHERITED_ITEMS: u64 = 8 + 1 + 1;

/// 100 000 equal pages with resources at `/Pages`: 100 000 × 10 = 10⁶ elements ≤ the cap 16 × 4 000
/// 000 — all pages as one record. The result is seconds of `info`.
fn inherited_resources(label: &str, limits: &ifpdf_model::Limits) -> f64 {
    let objects = shared_pages(100_000, "<<>>", stream("", b"0 0 10 10 re f"));
    let bytes = build(&objects, "");
    assert_eq!(
        page_items(&bytes, limits, 100_000),
        [INHERITED_ITEMS; 4],
        "census and inks of pages 1 and 100,000"
    );
    let (report, seconds) = timed_with(label, &bytes, limits);
    assert_eq!(numbers(&report), [(vec![[1, 100_000]], None)]);
    seconds
}

#[test]
#[ignore]
fn hundred_thousand_pages_inherited_resources() {
    inherited_resources("100 000 страниц, ресурсы у /Pages", &file_limits());
}

/// The same without the object cache (`cache_items: 0`): the work of the run is the same. The
/// `/Pages` node with an inherited direct `/Resources` is pinned at open, `Page::read` does not
/// parse it again. The threshold of 30 s is a coarse watchdog of the bomb, as in
/// [`shared_separations`]; the time is expected to be close to the variant with the cache.
///
#[test]
#[ignore]
fn hundred_thousand_pages_inherited_resources_uncached() {
    let limits = ifpdf_model::Limits {
        cache_items: 0,
        ..file_limits()
    };
    let seconds = inherited_resources("100 000 страниц, ресурсы у /Pages, без кеша", &limits);
    assert!(seconds <= 30.0, "{seconds}");
}

/// Elements of a page with shared 10 000 Separation: page 8, stream dictionary 1, subtree `<<
/// /ColorSpace 3 0 R >>` 1 and object 3 as a whole, 140 000. In object 3 for each of the 10 000
/// spaces: a pair, 4 array elements, 5 function pairs, `/Domain` 2, `/C0` 1 and `/C1` 1 — 14. It
/// was 240 014: the `/Pages` node with `/Kids` of 100 000 references.
const SEPARATION_ITEMS: u64 = 8 + 1 + 1 + 10_000 * (1 + 4 + 5 + 2 + 1 + 1);

/// 100 000 pages, shared resources of 10 000 Separation, `cs` on each; the limit — elements (16 ×
/// P). The sum before page k — (k − 1) × 140 010: 457 × 140 010 = 63 984 570 ≤ 64 000 000 < 458 ×
/// 140 010 = 64 124 580, hence `info.limit` — from the 459th.
#[test]
#[ignore]
fn shared_separations() {
    let spaces: String = (0..10_000)
        .map(|index| {
            format!("/CS{index} [/Separation /S{index} /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>]\n")
        })
        .collect();
    let mut objects = shared_pages(
        100_000,
        "<< /ColorSpace 3 0 R >>",
        stream("", b"/CS0 cs 1 sc 0 0 10 10 re f\n"),
    );
    objects.insert(3, format!("<< {spaces}>>").into_bytes());
    let bytes = build(&objects, "");
    assert_eq!(
        page_items(&bytes, &file_limits(), 100_000),
        [SEPARATION_ITEMS; 4],
        "census and inks of pages 1 and 100,000"
    );
    let (report, seconds) = timed("shared 10,000 Separation", &bytes);
    let found = numbers(&report);
    eprintln!("pages: {found:?}");
    assert_eq!(
        found,
        [
            (vec![[1, 458]], None),
            (vec![[459, 100_000]], Some("info.limit".to_string()))
        ]
    );
    let limit = report
        .notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .collect::<Vec<_>>();
    assert_eq!(limit.len(), 1);
    assert!(limit[0].text.contains("object items"), "{}", limit[0].text);
    assert!(seconds <= 30.0, "{seconds}");
}

/// Elements of a direct page in `/Kids` with its own `/Resources <<>>`: the subtree of the page
/// dictionary — 5 pairs and 4 elements of `/MediaBox`, 9 (`<<>>` inside is empty); the stream
/// dictionary — 1. A node with 10 000 page dictionaries is not charged by the run (it was 100
/// 004).
const DIRECT_ITEMS: u64 = 9 + 1;

/// 10 000 direct page dictionaries in `/Kids` of node 2 (Table 29 requires references, the model
/// accepts them with `pdf.page_tree`): all pages as one record.
#[test]
#[ignore]
fn ten_thousand_direct_pages() {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    let kids: String = (0..10_000)
        .map(|_| {
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <<>>>> "
        })
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count 10000>>").into_bytes(),
    );
    objects.insert(4, stream("", b"0 0 10 10 re f"));
    let bytes = build(&objects, "");
    assert_eq!(
        page_items(&bytes, &file_limits(), 10_000),
        [DIRECT_ITEMS; 4],
        "census and inks of pages 1 and 10,000"
    );
    let (report, _) = timed("10 000 прямых страниц в /Kids", &bytes);
    assert_eq!(numbers(&report), [(vec![[1, 10_000]], None)]);
}

/// DeviceN of 100 000 names, `/D cs`, then `/F Do` × 10⁶ — the signature by the `Arc` address, not
/// by the bytes of the names: `census` takes no longer than 2 × `inks`.
#[test]
#[ignore]
fn devicen_names_repeated_form() {
    let names: String = (0..100_000).map(|index| format!("/S{index:07} ")).collect();
    let mut content = b"/D cs ".to_vec();
    content.extend_from_slice("/F Do ".repeat(1_000_000).as_bytes());
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <</ColorSpace <</D 7 0 R>> /XObject <</F 5 0 R>>>>>>".to_vec(),
    );
    objects.insert(4, stream("", &content));
    objects.insert(
        5,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
            b"0 0 1 1 re f",
        ),
    );
    objects.insert(
        7,
        format!("[/DeviceN [{names}] /DeviceCMYK 8 0 R]").into_bytes(),
    );
    objects.insert(
        8,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>".to_vec(),
    );
    let bytes = build(&objects, "");
    // The least of five wall-clock samples of each time, the two taking turns, on a fresh
    // document and interpreter each; this crate has no thread CPU clock (`ifpdf-cos`
    // `tests/cpu_time` needs `libc` or `windows-sys`).
    let (mut inks_seconds, mut seconds) = (f64::INFINITY, f64::INFINITY);
    let mut last = None;
    for _ in 0..5 {
        let doc = Document::open(Bytes::from(bytes.clone()), &ifpdf_model::Limits::default())
            .expect("file");
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("layers")
            .value;
        let page = doc.page(1).expect("page").expect("page");
        let started = Instant::now();
        let inks = interpreter.inks(&page).expect("inks");
        inks_seconds = inks_seconds.min(started.elapsed().as_secs_f64());
        let (report, spent) = timed("DeviceN 100,000 names, Do × 10⁶", &bytes);
        seconds = seconds.min(spent);
        last = Some((inks.inks.spots.len(), report));
    }
    let (spots, report) = last.expect("five rounds");
    eprintln!("inks: {inks_seconds:.2} s, info: {seconds:.2} s, spot inks {spots}");
    assert_eq!(report.data.inks.len(), 100_000);
    assert!(report.data.pages[0].error.is_none());
    assert!(
        seconds <= 2.0 * inks_seconds,
        "{seconds} > 2 × {inks_seconds}"
    );
}

/// A form of 10⁷ numbers, 72 distinct repeat keys on a page, 16 such pages; the limit — lexer
/// bytes (1 × P): from the 13th page.
#[test]
#[ignore]
fn numbers_form_sixteen_pages() {
    let mut form = "1 ".repeat(10_000_000).into_bytes();
    form.extend_from_slice(b"0 0 1 1 re f\n");
    let mut calls = Vec::new();
    for tr in 0..8 {
        for fill in ["0 g", "0 0 0 rg", "0 0 0 0 k"] {
            for stroke in ["0 G", "0 0 0 RG", "0 0 0 0 K"] {
                calls.push(format!("q {tr} Tr {fill} {stroke} /F Do Q"));
            }
        }
    }
    let mut objects = shared_pages(
        16,
        "<</XObject <</F 5 0 R>>>>",
        stream("", calls.join("\n").as_bytes()),
    );
    objects.insert(
        5,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
            &form,
        ),
    );
    let (report, seconds) = timed("10⁷ numbers × 72 × 16", &build(&objects, ""));
    eprintln!("time {seconds:.1} s; pages {:?}", numbers(&report));
    assert_eq!(
        numbers(&report),
        [
            (vec![[1, 12]], None),
            (vec![[13, 16]], Some("info.limit".to_string()))
        ]
    );
    let limit = report
        .notes
        .iter()
        .find(|note| note.code == "info.limit")
        .expect("note");
    assert!(limit.text.contains("lexer bytes"), "{}", limit.text);
}

#[test]
#[ignore]
fn ten_thousand_fonts() {
    let mut objects = BTreeMap::new();
    let fonts: String = (0..10_000)
        .map(|index| format!("/F{index} {} 0 R ", 10_000 + index))
        .collect();
    let mut content = b"BT ".to_vec();
    for index in 0..10_000 {
        content.extend_from_slice(format!("/F{index} 1 Tf (a) Tj ").as_bytes());
        objects.insert(
            10_000 + index,
            b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>".to_vec(),
        );
    }
    content.extend_from_slice(b"ET");
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <</Font <<{fonts}>>>>>>").into_bytes(),
    );
    objects.insert(4, stream("", &content));
    let (report, _) = timed("10 000 fonts", &build(&objects, ""));
    match &report.data.pages[0].error {
        None => assert_eq!(report.data.fonts.len(), 10_000),
        Some(error) => assert_eq!(error.code, "pdf.limit"),
    }
}

#[test]
#[ignore]
fn info_hundred_thousand_keys() {
    let keys: String = (0..100_000)
        .map(|index| format!("/K{index} (v) "))
        .collect();
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>".to_vec(),
    );
    objects.insert(4, stream("", b""));
    objects.insert(5, format!("<<{keys}>>").into_bytes());
    let bytes = build(&objects, "/Info 5 0 R");
    match Document::open(Bytes::from(bytes.clone()), &ifpdf_model::Limits::default()) {
        Ok(_) => {
            let (report, _) = timed("/Info на 100 000 ключей", &bytes);
            assert_eq!(report.data.document_info.len(), 100_000);
        }
        Err(error) => assert_eq!(error.code(), "pdf.limit"),
    }
}

/// Form depth beyond the interpreter limit (1 024) — page record `pdf.limit`.
#[test]
fn forms_deeper_than_limit() {
    let depth = 1100;
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources <</XObject <</N 100 0 R>>>>>>".to_vec(),
    );
    objects.insert(4, stream("", b"/N Do"));
    for level in 0..depth {
        let number = 100 + level;
        let body: &[u8] = if level + 1 == depth {
            b"0 0 1 1 re f"
        } else {
            b"/N Do"
        };
        objects.insert(
            number,
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <</XObject <</N {} 0 R>>>>",
                    number + 1
                ),
                body,
            ),
        );
    }
    let doc = Document::open(
        Bytes::from(build(&objects, "")),
        &ifpdf_model::Limits::default(),
    )
    .expect("file");
    let report = info(&doc, &Limits::default()).expect("info");
    let error = report.data.pages[0].error.as_ref().expect("page error");
    assert_eq!(error.code, "pdf.limit");
}

// XMP and output intent profiles ----

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const MIB: usize = 1 << 20;

/// File: one page, `/Metadata` — stream 5 (`dict`, `data`), output intents — the objects `intents`
/// (numbers from 100) and the other `objects`.
fn pdfx_file(
    metadata: Option<(&str, &[u8])>,
    intents: &[Vec<u8>],
    objects: BTreeMap<u32, Vec<u8>>,
) -> Vec<u8> {
    let mut all = objects;
    let refs: String = (0..intents.len())
        .map(|index| format!("{} 0 R ", 100 + index))
        .collect();
    let meta = if metadata.is_some() {
        " /Metadata 5 0 R"
    } else {
        ""
    };
    all.insert(
        1,
        format!("<</Type /Catalog /Pages 2 0 R{meta} /OutputIntents [{refs}]>>").into_bytes(),
    );
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R>>".to_vec(),
    );
    all.insert(4, stream("", b"0 g 0 0 10 10 re f"));
    if let Some((dict, data)) = metadata {
        all.insert(5, stream(dict, data));
    }
    for (index, body) in intents.iter().enumerate() {
        all.insert(100 + index as u32, body.clone());
    }
    build(&all, "")
}

/// XMP packet: `before` — inside `x:xmpmeta` before `rdf:RDF`; `rdf:Description` has the attributes
/// `attrs`, `GTS_PDFXVersion` and the child `body`.
fn xmp_packet(before: &str, attrs: &str, body: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">{before}<rdf:RDF xmlns:rdf="{RDF_NS}"><rdf:Description rdf:about="" xmlns:pdfxid="http://www.npes.org/pdfx/ns/id/"{attrs}><pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>{body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

/// XMP bomb: a Flate stream (or without a filter) with the packet `text`; `(read, XMP note codes)`.
fn xmp_bomb(label: &str, text: &[u8], flate: bool, seconds: f64) -> (Report, Vec<String>) {
    let (dict, data) = if flate {
        (
            "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
            ifpdf_cos::testing::zlib(text),
        )
    } else {
        ("/Type /Metadata /Subtype /XML", text.to_vec())
    };
    eprintln!(
        "{label}: package {} bytes, stream {} bytes",
        text.len(),
        data.len()
    );
    let (report, spent) = timed(label, &pdfx_file(Some((dict, &data)), &[], BTreeMap::new()));
    assert!(spent < seconds, "{label}: {spent:.2} s ≥ {seconds} s");
    let codes = report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("XMP"))
        .map(|note| note.code.to_string())
        .collect();
    (report, codes)
}

/// Pre-check or node limit: `info.limit`, the packet is not read.
fn limited(label: &str, text: &[u8], flate: bool) {
    let (report, codes) = xmp_bomb(label, text, flate, 1.0);
    assert!(!report.data.metadata.read, "{label}");
    assert_eq!(codes, ["info.limit"], "{label}");
}

#[test]
#[ignore]
fn xmp_over_budget() {
    let packet = xmp_packet("", "", "<t>FILL</t>");
    let text = packet.replace("FILL", &"x".repeat(16 * MIB + 1 - (packet.len() - 4)));
    assert_eq!(text.len(), 16 * MIB + 1);
    let (report, codes) = xmp_bomb("xmp_over_budget", text.as_bytes(), true, 1.0);
    assert!(!report.data.metadata.read);
    assert_eq!(codes, ["pdf.limit"], "budget core code");
}

#[test]
#[ignore]
fn xmp_million_attributes() {
    let attrs: String = (0..1_000_000).map(|i| format!(" a{i}=\"\"")).collect();
    limited(
        "xmp_million_attributes",
        xmp_packet("", &attrs, "").as_bytes(),
        false,
    );
}

#[test]
#[ignore]
fn xmp_million_attributes_behind_comment() {
    let attrs: String = (0..1_000_000).map(|i| format!(" a{i}=\"\"")).collect();
    let text = xmp_packet(r#"<!-- > <a " -->"#, &attrs, "");
    limited(
        "xmp_million_attributes_behind_comment",
        text.as_bytes(),
        false,
    );
}

#[test]
#[ignore]
fn xmp_long_namespace_uri() {
    let attrs = format!(r#" xmlns:p="{}""#, "u".repeat(8 * MIB));
    let element: String = (0..256).map(|i| format!(" p:a{i}=\"\"")).collect();
    let body = format!("<e{element}/>").repeat(3000);
    limited(
        "xmp_long_namespace_uri",
        xmp_packet("", &attrs, &body).as_bytes(),
        true,
    );
}

/// Pre-check `info.limit` with the note text `part`.
fn limited_by(label: &str, text: &[u8], flate: bool, part: &str) {
    let (report, codes) = xmp_bomb(label, text, flate, 1.0);
    assert!(!report.data.metadata.read, "{label}");
    assert_eq!(codes, ["info.limit"], "{label}");
    assert!(
        report.notes.iter().any(|note| note.text.contains(part)),
        "{label}: {:?}",
        report.notes
    );
}

/// Tag scanner without relying on `XMP_EQ`: 65 000 attributes (`=` at the limit) behind a comment
/// `<!-- > <a " -->`; without skipping the comment up to `-->` — a quadratic check of repeats.
#[test]
#[ignore]
fn xmp_attributes_behind_comment_within_eq() {
    let attrs: String = (0..65_000).map(|i| format!(" a{i}=\"\"")).collect();
    let text = xmp_packet(r#"<!-- > <a " -->"#, &attrs, "");
    limited_by(
        "xmp_attributes_behind_comment_within_eq",
        text.as_bytes(),
        false,
        "in a start tag",
    );
}

/// `XMP_NS_LEN` without relying on `XMP_EQ`: a URI of 8 MiB and 250 × 256 prefixed attributes.
#[test]
#[ignore]
fn xmp_long_namespace_uri_within_eq() {
    let attrs = format!(r#" xmlns:p="{}""#, "u".repeat(8 * MIB));
    let element: String = (0..256).map(|i| format!(" p:a{i}=\"\"")).collect();
    let body = format!("<e{element}/>").repeat(250);
    limited_by(
        "xmp_long_namespace_uri_within_eq",
        xmp_packet("", &attrs, &body).as_bytes(),
        true,
        "namespace declaration",
    );
}

#[test]
#[ignore]
fn xmp_namespace_inheritance() {
    let attrs: String = (0..5000).map(|i| format!(r#" xmlns:p{i}="u""#)).collect();
    let body = r#"<e xmlns:z="u"/>"#.repeat(900_000);
    let text = xmp_packet("", &attrs, &body);
    assert!(text.len() < 16 * MIB);
    limited("xmp_namespace_inheritance", text.as_bytes(), true);
}

#[test]
#[ignore]
fn xmp_equals_in_text() {
    let body = format!("<t>{}</t>", "=".repeat(16 * MIB - 1024));
    let text = xmp_packet("", "", &body);
    assert!(text.len() <= 16 * MIB);
    limited("xmp_equals_in_text", text.as_bytes(), true);
}

#[test]
#[ignore]
fn xmp_two_million_elements() {
    let text = xmp_packet("", "", &"<a/>".repeat(2_000_000));
    limited("xmp_two_million_elements", text.as_bytes(), true);
}

#[test]
#[ignore]
fn xmp_nodes_limit() {
    let text = xmp_packet("", "", &"<a/>x".repeat(600_000));
    limited("xmp_nodes_limit", text.as_bytes(), true);
}

/// At the pre-check limits: 250 nested elements with their own declaration (the URI — at
/// `XMP_NS_LEN`), inside — 255 elements of 256 prefixed attributes each and `<b></b>`, until `<`
/// reaches the limit.
#[test]
#[ignore]
fn xmp_at_limits() {
    let (mut open, mut close) = (String::new(), String::new());
    for level in 0..250 {
        let digits = level.to_string().len();
        let uri = "u".repeat(1024 - 10 - digits);
        open.push_str(&format!(r#"<q{level}:n xmlns:q{level}="{uri}">"#));
        close.insert_str(0, &format!("</q{level}:n>"));
    }
    let attrs: String = (0..256).map(|i| format!(" q249:a{i}=\"\"")).collect();
    let elements = format!("<q249:e{attrs}/>").repeat(255);
    let body = format!("{open}{elements}{}{close}", "<b></b>".repeat(520_000));
    let text = xmp_packet("", "", &body);
    let count = |byte: u8| text.bytes().filter(|&b| b == byte).count();
    eprintln!(
        "xmp_at_limits: < {}, = {}, xmlns {}",
        count(b'<'),
        count(b'='),
        text.matches("xmlns").count()
    );
    let (report, codes) = xmp_bomb("xmp_at_limits", text.as_bytes(), true, 2.0);
    assert_eq!(codes, Vec::<String>::new());
    assert!(report.data.metadata.read);
    assert_eq!(
        report.data.metadata.gts_pdfx_version.as_deref(),
        Some("PDF/X-4")
    );
}

/// The prefix lookup in `roxmltree` is a pass over the spaces in scope for every element: 250
/// declarations on `rdf:Description` and 1 048 512 elements with a prefix that is looked up
/// last; `<` and `xmlns` — at the limits.
#[test]
#[ignore]
fn xmp_prefix_lookup_at_limits() {
    let attrs: String = (0..250).map(|i| format!(r#" xmlns:p{i:03}="u""#)).collect();
    let text = xmp_packet("", &attrs, &"<p249:e/>".repeat((1 << 20) - 64));
    eprintln!(
        "xmp_prefix_lookup_at_limits: < {}, xmlns {}",
        text.bytes().filter(|&b| b == b'<').count(),
        text.matches("xmlns").count()
    );
    let (report, codes) = xmp_bomb("xmp_prefix_lookup_at_limits", text.as_bytes(), true, 2.0);
    assert_eq!(codes, Vec::<String>::new());
    assert!(report.data.metadata.read);
    assert_eq!(
        report.data.metadata.gts_pdfx_version.as_deref(),
        Some("PDF/X-4")
    );
}

#[test]
#[ignore]
fn xmp_deep_nesting() {
    let body = format!("{}{}", "<a>".repeat(500_000), "</a>".repeat(500_000));
    let (report, codes) = xmp_bomb(
        "xmp_deep_nesting",
        xmp_packet("", "", &body).as_bytes(),
        true,
        1.0,
    );
    assert_eq!(codes, Vec::<String>::new());
    assert!(report.data.metadata.read);
}

#[test]
#[ignore]
fn xmp_billion_laughs() {
    let mut dtd = String::from(r#"<!ENTITY l0 "lol">"#);
    for level in 1..10 {
        let refs = format!("&l{};", level - 1).repeat(10);
        dtd.push_str(&format!(r#"<!ENTITY l{level} "{refs}">"#));
    }
    let text = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE x:xmpmeta [{dtd}]>{}",
        xmp_packet("", "", "<t>&l9;</t>")
    );
    let (report, codes) = xmp_bomb("xmp_billion_laughs", text.as_bytes(), false, 1.0);
    assert!(!report.data.metadata.read);
    assert_eq!(codes, ["info.value"]);
}

/// A zlib stream of `1 + 258 · matches` zeros: the literal 0 and repeats of length 258 at distance
/// 1 with fixed Huffman codes (RFC 1951, §3.2.6), adler32 (RFC 1950).
fn zlib_zeros(matches: usize) -> (Vec<u8>, u64) {
    struct Bits {
        out: Vec<u8>,
        acc: u64,
        count: u32,
    }
    impl Bits {
        fn put(&mut self, value: u64, width: u32) {
            self.acc |= value << self.count;
            self.count += width;
            while self.count >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.count -= 8;
            }
        }
        /// Huffman code — most significant bit first.
        fn code(&mut self, code: u64, width: u32) {
            let mut reversed = 0;
            for bit in 0..width {
                reversed |= ((code >> bit) & 1) << (width - 1 - bit);
            }
            self.put(reversed, width);
        }
    }
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        count: 0,
    };
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    for _ in 0..matches {
        bits.code(0xC5, 8);
        bits.code(0, 5);
    }
    bits.code(0, 7);
    if bits.count > 0 {
        bits.put(0, 8 - bits.count);
    }
    let total = 1 + 258 * matches as u64;
    let adler = ((total % 65_521) << 16) | 1;
    bits.out.extend_from_slice(&(adler as u32).to_be_bytes());
    (bits.out, total)
}

/// Output intent with the profile object `profile`.
fn oi(profile: u32) -> Vec<u8> {
    format!(
        "<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Custom) /DestOutputProfile {profile} 0 R>>"
    )
    .into_bytes()
}

/// Profile bomb: `count` intents, each with its own object from 1000 with a stream `/N 4` and
/// `data`.
fn profiles_bomb(label: &str, count: usize, filter: &str, data: &[u8], seconds: f64) -> Report {
    let intents: Vec<Vec<u8>> = (0..count).map(|index| oi(1000 + index as u32)).collect();
    let objects = (0..count)
        .map(|index| (1000 + index as u32, stream(&format!("/N 4{filter}"), data)))
        .collect();
    let bytes = pdfx_file(None, &intents, objects);
    eprintln!("{label}: file {} bytes", bytes.len());
    let (report, spent) = timed(label, &bytes);
    assert!(spent < seconds, "{label}: {spent:.2} s ≥ {seconds} s");
    report
}

fn intent_codes(report: &Report) -> Vec<String> {
    report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("output intent"))
        .map(|note| note.code.to_string())
        .collect()
}

#[test]
#[ignore]
fn profile_gibibyte_of_zeros() {
    let (data, total) = zlib_zeros(4_161_790);
    assert!(total >= (1 << 30) - 258);
    let report = profiles_bomb(
        "profile_gibibyte_of_zeros",
        1,
        " /Filter /FlateDecode",
        &data,
        2.0,
    );
    assert_eq!(report.data.output_intents[0].profile, None);
    assert_eq!(intent_codes(&report), ["pdf.limit"]);
}

#[test]
#[ignore]
fn sixteen_whole_profiles() {
    let mut profile =
        common::Icc::v4().bytes(&[(b"desc", common::mluc_tag(&[(b"en", b"US", "Bomb v4")]))]);
    profile.resize(64 * MIB, 0);
    profile[0..4].copy_from_slice(&(64 * MIB as u32).to_be_bytes());
    let data = ifpdf_cos::testing::zlib(&profile);
    let report = profiles_bomb(
        "sixteen_whole_profiles",
        16,
        " /Filter /FlateDecode",
        &data,
        10.0,
    );
    for intent in &report.data.output_intents {
        let found = intent.profile.as_ref().expect("profile");
        assert_eq!(found.bytes, 64 * MIB as u64);
        assert_eq!(found.version.as_deref(), Some("4.4.0"));
        assert_eq!(found.description.as_deref(), Some("Bomb v4"));
    }
    assert_eq!(intent_codes(&report), Vec::<String>::new());
}

/// A 64 MiB profile whose description string is the whole profile: v2 `desc` of 0xFF bytes and v4
/// `mluc` of unpaired surrogates 0xD800 (each — U+FFFD, 3 UTF-8 bytes). The description is built no
/// longer than `TEXT + 1` characters: the peak allocated during `info` — one profile and the
/// constant C = 16 MiB, not a string three times longer than the profile.
///
#[test]
#[ignore]
fn profile_description_whole_profile() {
    let size = 64 * MIB;
    // Description tag — from byte 144 to the end; the length of the tag table entry — bytes
    // 140–143.
    let whole = |mut profile: Vec<u8>, tag: usize| {
        profile[0..4].copy_from_slice(&(size as u32).to_be_bytes());
        profile[140..144].copy_from_slice(&((size - tag) as u32).to_be_bytes());
        ifpdf_cos::testing::zlib(&profile)
    };
    let v2 = {
        let mut profile = common::Icc::v2().bytes(&[(b"desc", b"desc\0\0\0\0\0\0\0\0".to_vec())]);
        let tag = profile.len() - 12;
        profile.resize(size, 0xFF);
        profile[tag + 8..tag + 12].copy_from_slice(&((size - tag - 12) as u32).to_be_bytes());
        whole(profile, tag)
    };
    let v4 = {
        let mut record = b"mluc\0\0\0\0".to_vec();
        record.extend_from_slice(&1u32.to_be_bytes());
        record.extend_from_slice(&12u32.to_be_bytes());
        record.extend_from_slice(b"enUS");
        record.extend_from_slice(&[0; 8]);
        let mut profile = common::Icc::v4().bytes(&[(b"desc", record)]);
        let tag = profile.len() - 28;
        let units = (size - profile.len()) / 2;
        profile.reserve_exact(size - profile.len());
        profile.extend(std::iter::repeat_n([0xD8, 0x00], units).flatten());
        profile[tag + 20..tag + 24].copy_from_slice(&(2 * units as u32).to_be_bytes());
        profile[tag + 24..tag + 28].copy_from_slice(&28u32.to_be_bytes());
        whole(profile, tag)
    };
    let label = "profile_description_whole_profile";
    let objects = BTreeMap::from([
        (1000, stream("/N 3 /Filter /FlateDecode", &v2)),
        (1001, stream("/N 4 /Filter /FlateDecode", &v4)),
    ]);
    let bytes = pdfx_file(None, &[oi(1000), oi(1001)], objects);
    eprintln!("{label}: file {} bytes", bytes.len());
    let (report, spent) = timed(label, &bytes);
    assert!(spent < 2.0, "{label}: {spent:.2} s ≥ 2 s");
    let cut = "\u{FFFD}".repeat(1024);
    for intent in &report.data.output_intents {
        let found = intent.profile.as_ref().expect("profile");
        assert_eq!(found.bytes, size as u64);
        assert_eq!(found.description.as_deref(), Some(cut.as_str()));
    }
    assert_eq!(intent_codes(&report), ["info.value", "info.value"]);
    let peak = INFO_PEAK.with(Cell::get);
    assert!(
        peak <= size + 16 * MIB,
        "{label}: allocated at the peak {peak} bytes > profile + 16 MiB"
    );
}

#[test]
#[ignore]
fn hundred_profile_bombs() {
    let data = ifpdf_cos::testing::zlib(&vec![0; 64 * MIB + 1]);
    let report = profiles_bomb(
        "hundred_profile_bombs",
        100,
        " /Filter /FlateDecode",
        &data,
        10.0,
    );
    let codes = intent_codes(&report);
    assert_eq!(codes.len(), 17, "{codes:?}");
    assert!(codes[..16].iter().all(|code| code == "pdf.limit"));
    assert_eq!(codes[16], "info.limit");
    assert!(
        report
            .data
            .output_intents
            .iter()
            .all(|intent| intent.profile.is_none())
    );
}

#[test]
#[ignore]
fn profile_tag_count_max() {
    let mut profile = common::Icc::v4().bytes(&[]);
    profile[128..132].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(profile.len(), 132);
    let report = profiles_bomb("profile_tag_count_max", 1, "", &profile, 1.0);
    let found = report.data.output_intents[0]
        .profile
        .as_ref()
        .expect("profile");
    assert_eq!(found.description, None);
    assert_eq!(intent_codes(&report), ["info.value"]);
}

#[test]
#[ignore]
fn mluc_record_count_max() {
    let mut tag = common::mluc_tag(&[(b"en", b"US", "first")]);
    tag[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    let profile = common::Icc::v4().bytes(&[(b"desc", tag)]);
    let report = profiles_bomb("mluc_record_count_max", 1, "", &profile, 1.0);
    let found = report.data.output_intents[0]
        .profile
        .as_ref()
        .expect("profile");
    assert_eq!(found.description.as_deref(), Some("first"));
}

/// Bomb of definition signatures: the Separation function refers to a chain of 20 arrays, each with
/// 1 000 references to the next; the leaf is a 64 KB string. The signature of a reference — 32
/// bytes: the record is linear in objects, not 1000^depth.
#[test]
#[ignore]
fn definition_signature_dag() {
    let mut objects = shared_pages(
        1,
        "<< /ColorSpace << /CS0 [/Separation /S /DeviceGray 5 0 R] >> >>",
        stream("", b"/CS0 cs 1 sc 0 0 10 10 re f\n"),
    );
    objects.insert(
        5,
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 /Extra 10 0 R >>".to_vec(),
    );
    for k in 10..30u32 {
        objects.insert(
            k,
            format!("[{}]", format!("{} 0 R ", k + 1).repeat(1000)).into_bytes(),
        );
    }
    objects.insert(30, format!("({})", "a".repeat(64 << 10)).into_bytes());
    let bytes = build(&objects, "");
    let (report, seconds) = timed("DAG of definition signatures", &bytes);
    let ink = report
        .data
        .inks
        .iter()
        .find(|ink| ink.name == "S")
        .expect("ink S");
    assert_eq!(ink.definitions.len(), 1);
    assert!(seconds <= 5.0, "{seconds}");
}

/// 15·10⁶ times `/DeviceRGB cs` on a page, Flate (before the fix — 5.44 GB peak: every space was
/// kept in `set`).
#[test]
#[ignore]
fn device_cs_15m() {
    let content = "/DeviceRGB cs\n".repeat(15_000_000);
    let data = ifpdf_cos::testing::zlib(content.as_bytes());
    let objects = shared_pages(1, "<<>>", stream("/Filter /FlateDecode", &data));
    let bytes = build(&objects, "");
    let (report, _) = timed("15·10⁶ /DeviceRGB cs", &bytes);
    assert!(report.data.pages[0].error.is_none());
}

/// 20 pages on one array of 1,000 items, `/Annots` or `/Contents`: the pages after the bound of
/// the items are not read.
#[test]
fn arrays_that_pages_share_are_counted() {
    for (key, item) in [
        (
            "/Contents 4 0 R /Annots",
            "<</Type /Annot /Subtype /Text /Rect [0 0 1 1]>>",
        ),
        ("/Contents", "<</Length 0>>\nstream\n\nendstream"),
    ] {
        let mut objects = shared_pages(20, "<<>>", stream("", b""));
        objects.insert(5, format!("[{}]", "6 0 R ".repeat(1_000)).into_bytes());
        objects.insert(6, item.as_bytes().to_vec());
        for at in 1_000..1_020 {
            let page = format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {key} 5 0 R>>");
            objects.insert(at, page.into_bytes());
        }
        let doc = Document::open(Bytes::from(build(&objects, "")), &file_limits()).expect("open");
        let mut limits = Limits::default();
        limits.ceiling.items = 5_000;
        let report = info(&doc, &limits).expect("info");
        assert_eq!(report.data.unread, [[6, 20]], "{key}: {:?}", report.notes);
        assert!(report.notes.iter().any(|note| note.code == "info.limit"));
    }
}

/// 200 images over one DeviceN of 400 names of 1,000 bytes: the names of 165 fit in the 64 MiB
/// of texts, 400 × 1,016 bytes each.
#[test]
fn the_names_of_images_are_bounded() {
    let names: String = (0..400).map(|at| format!("/{at:0>1000} ")).collect();
    let listed: String = (0..200)
        .map(|at| format!("/I{at} {} 0 R ", 2_000 + at))
        .collect();
    let content: String = (0..200).map(|at| format!("/I{at} Do ")).collect();
    let resources = format!("<</XObject <<{listed}>>>>");
    let mut objects = shared_pages(1, &resources, stream("", content.as_bytes()));
    objects.insert(
        5,
        format!("[/DeviceN [{names}] /DeviceGray 6 0 R]").into_bytes(),
    );
    objects.insert(6, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec());
    let keys = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8";
    let image = stream(&format!("{keys} /ColorSpace 5 0 R"), &[0; 400]);
    for at in 0..200 {
        objects.insert(2_000 + at, image.clone());
    }
    let doc = Document::open(Bytes::from(build(&objects, "")), &file_limits()).expect("open");
    let report = info(&doc, &Limits::default()).expect("info");
    let named = |image: &&ifpdf_info::ImageData| {
        (image.space.as_ref()).is_some_and(|space| !space.colorants.is_empty())
    };
    assert_eq!(report.data.images.len(), 200);
    assert_eq!(report.data.images.iter().filter(named).count(), 165);
    let notes: Vec<_> = (report.notes.iter())
        .filter(|note| note.text.starts_with("texts of the report"))
        .collect();
    assert_eq!(notes.len(), 1, "{:?}", report.notes);
    assert!(
        notes[0].text.contains("the colorants of 35 images"),
        "{notes:?}"
    );
}
