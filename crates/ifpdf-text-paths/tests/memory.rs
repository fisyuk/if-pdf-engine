//! The memory of the conversion, by a counting `#[global_allocator]`. The counters are shared, so the
//! tests take a common lock.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use ifpdf_model::{Bytes, Document};
use ifpdf_text_paths::{Limits, TextPaths, codes, run};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// Bytes of all allocations, freed or not.
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static LOCK: Mutex<()> = Mutex::new(());

// SAFETY: every call is passed to the system allocator as is; the counters are atomic. `realloc` is
// the default one: `alloc` of the new block, then `dealloc` of the old.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
            TOTAL.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: `p` was allocated by this same allocator with this `layout`.
        unsafe { System.dealloc(p, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What `f` gives and the largest memory above that of its start.
fn peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let out = f();
    (out, PEAK.load(Ordering::Relaxed) - base)
}

fn stream(keys: &str, data: &[u8]) -> Vec<u8> {
    let head = format!("<< {keys} /Length {} >>\nstream\n", data.len());
    [head.as_bytes(), data, b"\nendstream"].concat()
}

/// A document of `objects`, numbered from 1; the catalogue is the first.
fn document(objects: &[Vec<u8>]) -> Document {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut at = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend(object);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1).bytes());
    for offset in &at {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    let size = at.len() + 1;
    out.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").bytes(),
    );
    Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).unwrap()
}

/// The catalogue, the pages and a page with `resources`, its content the object 4.
fn front(resources: &str) -> [Vec<u8>; 3] {
    [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
    ]
}

/// A Type 3 font whose glyph `a` is the object 6.
fn font(resources: &str) -> Vec<u8> {
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 97 /LastChar 97 \
         /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000] /CharProcs << /a 6 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a] >> /Resources << {resources} >> >>"
    )
    .into_bytes()
}

const SHOW: &[u8] = b"BT /T9 40 Tf 10 100 Td (a) Tj ET";

/// A page with a `d1` glyph whose `gs` has a colour key and a `/D` of `dashes` references to one real
/// of `digits` digits.
fn page(dashes: usize, digits: usize) -> Document {
    let [catalogue, pages, page] = front("/Font << /T9 5 0 R >>");
    let glyph = b"1000 0 0 0 1000 1000 d1 /G0 gs 200 200 500 500 re S";
    document(&[
        catalogue,
        pages,
        page,
        stream("", SHOW),
        font("/ExtGState << /G0 << /ca 0.5 /D [7 0 R 0] >> >>"),
        stream("", glyph),
        format!("[{}]", "8 0 R ".repeat(dashes)).into_bytes(),
        format!("150.{}", "0".repeat(digits)).into_bytes(),
    ])
}

/// Bomb: the `/D` of an ExtGState names one real of a megabyte 512 times, and after `d1` each dash is
/// written with the lexeme of the source. `Limits::memory` of 16 MiB stops it before the half
/// gigabyte is made: the peak is a few times the limit. With few dashes the same page converts.
#[test]
fn a_long_real_behind_every_dash_ends_in_the_limit() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let limits = Limits {
        memory: 1 << 24,
        ..Limits::default()
    };
    run(&mut page(4, 1 << 20), &TextPaths::default(), &limits).unwrap();
    let mut doc = page(512, 1 << 20);
    let (e, peak) = peak(|| run(&mut doc, &TextPaths::default(), &limits).unwrap_err());
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert!(peak < 4 * limits.memory, "peak {peak}");
}

/// A stream that no page runs is read for text only where it can hold resources, and without
/// keeping its operators. An image the page shows is not unpacked; a form that nothing calls is
/// read operator by operator.
#[test]
fn holders_are_searched_without_reading_images() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let converted = |other: Vec<u8>, content: &[u8]| {
        let [catalogue, pages, page] = front("/Font << /T9 5 0 R >> /XObject << /X 7 0 R >>");
        let glyph = stream("", b"1000 0 0 0 1000 1000 d1 200 200 500 500 re f");
        let content = stream("", content);
        let mut doc = document(&[catalogue, pages, page, content, font(""), glyph, other]);
        let limits = Limits::default();
        let (report, peak) = peak(|| run(&mut doc, &TextPaths::default(), &limits).unwrap());
        assert_eq!(report.forms, 1);
        peak
    };
    // 128 bytes behind every pair.
    let decoded = 1 << 24;
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 4096 /Height 4096 /BitsPerComponent 8 \
         /ColorSpace /DeviceGray /Filter /RunLengthDecode",
        &[&[129, 0].repeat(decoded / 128)[..], &[128]].concat(),
    );
    let peak = converted(image, &[SHOW, b" q 50 0 0 50 0 0 cm /X Do Q"].concat());
    assert!(peak < decoded, "an image: peak {peak}");
    let count = 200_000;
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << >>",
        &b"0 g ".repeat(count),
    );
    let peak = converted(form, SHOW);
    let records = count * std::mem::size_of::<ifpdf_content::edit::OpRecord>();
    assert!(peak < records, "a form: peak {peak} of {records}");
}

/// A name is read once in a pass over a glyph: 2,000 `Do` of an image mask whose dictionary has
/// 1,000 further entries do not copy the dictionary 2,000 times.
#[test]
fn a_name_is_read_once_in_a_glyph() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (calls, entries) = (2_000, 1_000);
    let keys: String = (0..entries).map(|i| format!("/K{i} {i} ")).collect();
    let mask = format!(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 /ImageMask true {keys}"
    );
    let [catalogue, pages, page] = front("/Font << /T9 5 0 R >>");
    let glyph = [&b"1000 0 0 0 1000 1000 d1 "[..], &b"/M Do ".repeat(calls)].concat();
    let mut doc = document(&[
        catalogue,
        pages,
        page,
        stream("", SHOW),
        font("/XObject << /M 7 0 R >>"),
        stream("", &glyph),
        stream(&mask, b"\0"),
    ]);
    let before = TOTAL.load(Ordering::Relaxed);
    let report = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap();
    let total = TOTAL.load(Ordering::Relaxed) - before;
    assert_eq!(report.forms, 1);
    let entry = std::mem::size_of::<(ifpdf_model::Name, ifpdf_model::Object)>();
    let copies = calls * entries * entry;
    assert!(
        total < copies,
        "allocated {total}, the copies take {copies}"
    );
}

/// The `/BBox` of a shading is read by its length first: 500 `sh` in a glyph of a shading whose
/// `/BBox` is an array of 10,000 numbers do not make 500 lists of them. No `/BBox` of four numbers:
/// the box is that of the clip.
#[test]
fn a_long_bbox_of_a_shading_is_not_read() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (calls, entries) = (500, 10_000);
    let [catalogue, pages, page] = front("/Font << /T9 5 0 R >>");
    let shading = "/ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 900 0] /BBox 8 0 R \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1 >>";
    let glyph = [
        &b"1000 0 d0 0 0 900 900 re W n "[..],
        &b"/S sh ".repeat(calls),
    ]
    .concat();
    let mut doc = document(&[
        catalogue,
        pages,
        page,
        stream("", SHOW),
        font("/Shading << /S 7 0 R >>"),
        stream("", &glyph),
        format!("<< {shading} >>").into_bytes(),
        format!("[{}]", "7 ".repeat(entries)).into_bytes(),
    ]);
    let before = TOTAL.load(Ordering::Relaxed);
    let report = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap();
    let total = TOTAL.load(Ordering::Relaxed) - before;
    assert_eq!(report.forms, 1);
    let lists = calls * entries * std::mem::size_of::<f64>();
    assert!(total < lists, "allocated {total}, the lists take {lists}");
}

/// The bytes that `items` of the type `T` take in a copy of their dictionary or array.
fn copy<T>(items: usize) -> usize {
    items * std::mem::size_of::<T>()
}

/// The conversion of `doc` under `limits`, its peak and the bytes of all its allocations.
fn measured(
    doc: &mut Document,
    limits: &Limits,
) -> (
    Result<ifpdf_text_paths::Report, ifpdf_text_paths::Error>,
    usize,
    usize,
) {
    let before = TOTAL.load(Ordering::Relaxed);
    let (report, peak) = peak(|| run(doc, &TextPaths::default(), limits));
    (report, peak, TOTAL.load(Ordering::Relaxed) - before)
}

/// The direct `/Resources` of a Type 3 font are kept once, not for each form, and are not copied
/// for each glyph shown or for each procedure read.
#[test]
fn a_type3_font_keeps_one_copy_of_its_resources() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (items, glyphs, shows) = (10_000, 256, 2_000);
    let names: String = (0..glyphs).map(|i| format!("/g{i} ")).collect();
    let procs: String = (0..glyphs)
        .map(|i| format!("/g{i} {} 0 R ", i + 6))
        .collect();
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 0 /LastChar 255 \
         /FontMatrix [0.001 0 0 0.001 0 0] /Widths [{}] /CharProcs << {procs} >> \
         /Encoding << /Differences [0 {names}] >> /Resources << /Other [{}] >> >>",
        "1000 ".repeat(glyphs),
        "7 ".repeat(items)
    );
    let all: String = (0..glyphs).map(|i| format!("{i:02x}")).collect();
    let content = format!("BT /T9 1 Tf <{all}> Tj {} ET", "<07> Tj ".repeat(shows));
    let [catalogue, pages, page] = front("/Font << /T9 5 0 R >>");
    let mut objects = vec![
        catalogue,
        pages,
        page,
        stream("", content.as_bytes()),
        font.into_bytes(),
    ];
    for i in 0..glyphs {
        let glyph = format!("1000 0 0 0 1000 1000 d1 {i} 0 500 500 re f");
        objects.push(stream("", glyph.as_bytes()));
    }
    let (report, peak, total) = measured(&mut document(&objects), &Limits::default());
    assert_eq!(report.unwrap().forms, glyphs as u64);
    let copy = copy::<ifpdf_model::Object>(items);
    let (peak, total) = (peak / copy, total / copy);
    println!("copies: peak {peak}, total {total}");
    assert!(peak < 40, "the peak is {peak} copies");
    assert!(total < 200, "{total} copies are made");
}

/// What is asked of a font written directly is asked once for it: (a) its name, at each show; (b)
/// its bytes, at each `gs` and for each state that names its array.
#[test]
fn a_direct_font_is_looked_up_once() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (items, times) = (10_000, 1_000);
    let copy = copy::<ifpdf_model::Object>(items);
    let made = |objects: &[Vec<u8>], what: &str| {
        let (report, _, total) = measured(&mut document(objects), &Limits::default());
        assert_eq!(report.unwrap().forms, 1, "{what}");
        println!("{what}: {} copies", total / copy);
        total / copy
    };
    let glyph = stream("", b"1000 0 0 0 1000 1000 d1 200 200 500 500 re f");
    let direct = String::from_utf8(font("")).unwrap();
    let [catalogue, pages, page] = front(&format!("/Font << /T9 {direct} >>"));
    let page = String::from_utf8(page).unwrap();
    let page = page.replacen("<<", &format!("<< /Other [{}]", "7 ".repeat(items)), 1);
    let content = format!("BT /T9 1 Tf {} ET", "(a) Tj ".repeat(times));
    let shows = made(
        &[
            catalogue,
            pages,
            page.into_bytes(),
            stream("", content.as_bytes()),
            b"null".to_vec(),
            glyph.clone(),
        ],
        "shows",
    );
    let states: String = (0..times)
        .map(|i| format!("/G{i} << /Font 7 0 R /LW {i} >> "))
        .collect();
    let [catalogue, pages, page] =
        front(&format!("/Font << /T9 5 0 R >> /ExtGState << {states} >>"));
    let sets: String = (0..times).map(|i| format!("/G{i} gs ")).collect();
    let array = format!(
        "[<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Other [{}] >> 12]",
        "1234567890 ".repeat(items)
    );
    let gs = made(
        &[
            catalogue,
            pages,
            page,
            stream("", &[sets.as_bytes(), SHOW].concat()),
            font(""),
            glyph,
            array.into_bytes(),
        ],
        "gs",
    );
    assert!(shows < 100, "{shows} copies for the shows");
    assert!(gs < 100, "{gs} copies for the states");
}

/// 100 pages with one content and one `/XObject` object of 10,000 names do not copy it for each
/// page, neither for the names nor for the edit. The new entries stand behind the old.
#[test]
fn a_shared_dictionary_of_forms_is_read_once() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (items, count) = (10_000, 100);
    let first = 11;
    let kids: String = (0..count).map(|i| format!("{} 0 R ", first + i)).collect();
    let old: Vec<String> = (0..items).map(|i| format!("Im{i:05}")).collect();
    let names: String = old.iter().map(|n| format!("/{n} 10 0 R ")).collect();
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 97 /LastChar 99 \
                /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000 1000 1000] \
                /CharProcs << /a 6 0 R /b 7 0 R /c 8 0 R >> \
                /Encoding << /Differences [97 /a /b /c] >> /Resources << >> >>";
    let glyph = |side: u32| {
        let proc = format!("1000 0 0 0 1000 1000 d1 0 0 {side} {side} re f");
        stream("", proc.as_bytes())
    };
    let image =
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 /ImageMask true";
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
        b"null".to_vec(),
        stream("", b"BT /T9 40 Tf 10 100 Td (abc) Tj ET"),
        font.as_bytes().to_vec(),
        glyph(300),
        glyph(400),
        glyph(500),
        format!("<< {names} >>").into_bytes(),
        stream(image, b"\0"),
    ];
    for _ in 0..count {
        objects.push(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
              /Resources << /Font << /T9 5 0 R >> /XObject 9 0 R >> >>"
                .to_vec(),
        );
    }
    let mut doc = document(&objects);
    let (report, peak, total) = measured(&mut doc, &Limits::default());
    assert_eq!(report.unwrap().forms, 3);
    let parsed = doc.get(ifpdf_model::ObjId::new(9, 0)).unwrap().unwrap();
    let ifpdf_model::Body::Object(ifpdf_model::Object::Dict(all)) = &parsed.body else {
        panic!("no dictionary");
    };
    let stand: Vec<&[u8]> = all.iter().map(|(name, _)| name.as_bytes()).collect();
    let mut expected: Vec<&[u8]> = old.iter().map(String::as_bytes).collect();
    expected.extend([&b"TP1"[..], b"TP2", b"TP3"]);
    assert!(stand == expected, "the entries of /XObject");
    let copy = copy::<(ifpdf_model::Name, ifpdf_model::Object)>(items);
    let (peak, total) = (peak / copy, total / copy);
    println!("copies: peak {peak}, total {total}");
    assert!(peak < 40, "the peak is {peak} copies");
    assert!(total < 100, "{total} copies are made");
}

/// The streams that no page runs are read for text within one `Limits::bytes`; past it a stream
/// counts as one with text, and its fonts stay.
#[test]
fn streams_that_no_page_runs_share_one_budget() {
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (forms, decoded) = (20, 1 << 20);
    let [_, pages, page] = front("/Font << /T9 5 0 R >>");
    let others: String = (0..forms).map(|i| format!("{} 0 R ", 7 + 2 * i)).collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /Other [{others}] >>").into_bytes(),
        pages,
        page,
        stream("", SHOW),
        font(""),
        stream("", b"1000 0 0 0 1000 1000 d1 200 200 500 500 re f"),
    ];
    // 128 spaces behind every pair.
    let spaces = [&[129, b' '].repeat(decoded / 128)[..], &[128]].concat();
    for i in 0..forms {
        let keys = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter /RunLengthDecode \
             /Resources << /Font << /F {} 0 R >> >>",
            8 + 2 * i
        );
        objects.push(stream(&keys, &spaces));
        let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /Other{i:02} >>");
        objects.push(font.into_bytes());
    }
    let (report, _, _) = measured(&mut document(&objects), &Limits::default());
    assert_eq!(report.unwrap().fonts_remain, []);
    let limits = Limits {
        bytes: 4 * decoded,
        ..Limits::default()
    };
    let (report, _, total) = measured(&mut document(&objects), &limits);
    let report = report.unwrap();
    println!("total {total}, fonts left {}", report.fonts_remain.len());
    assert_eq!(report.forms, 1);
    assert!(total < 24 << 20, "allocated {total}");
    let why = "stream that page printing does not execute";
    let last = ("Other19".to_owned(), why);
    assert!(
        report.fonts_remain.contains(&last),
        "{:?}",
        report.fonts_remain
    );
    let read = forms - report.fonts_remain.len();
    assert!((1..=4).contains(&read), "{read} streams are read");
}
