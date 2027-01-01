//! The page record's memory. Synthetic pages rendered on the fill list (`threads` 2, `band_rows` 16)
//! through a store of limit `u64::MAX`, without output conversion: (1) the store's `held` stays
//! under a bound twice the runs' value, (2) the heap that `KeptDocument::clear` frees is no more
//! than 1.1 × `held` + 64 KiB, (3) the plates equal a one-band render without a list, (4) the
//! record captured again and served to the window of rows 240–480, whose hand-overs fall inside
//! runs (D4), paints what a fresh render of that window does. On the image pages that window cuts
//! the image, on the shading page the shading's drawing rectangle: the whole page's record does
//! not serve it, so its first render puts the window's own record and the second is served from
//! it. A capture in progress is charged to the store's limit. A cut render's capture in progress
//! is dropped at `cut_page_bytes`. A counting global allocator gives the live heap and its peak;
//! the cases run one at a time.
//!
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{Pdf, stream};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{KeptDocument, Options, Window, render};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
/// The peak of `CURRENT` since its last reset.
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// All bytes ever allocated in blocks under 4 MB. A window of the command list reserves one block of
/// 4 MB, and how many windows there are hangs on the bytes the list is charged, not on a copy.
static TOTAL: AtomicUsize = AtomicUsize::new(0);

/// Adds `bytes` to the live heap and keeps the peak.
fn add(bytes: usize) {
    if bytes < 4 << 20 {
        TOTAL.fetch_add(bytes, Ordering::Relaxed);
    }
    let now = CURRENT.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: each call is passed to the system allocator as is; the counter is atomic.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            add(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            add(layout.size());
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
            add(new_size);
            CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The live heap is shared: one case at a time, its page built under the lock too.
static SERIAL: Mutex<()> = Mutex::new(());

/// The page, pt (one point per device pixel at 72 ppi).
const PAGE: (u32, u32) = (720, 480);

/// A DeviceCMYK 8-bit image of 300 × 200 samples of a fixed pseudo-random sequence, at 2.4
/// device pixels per sample.
fn image() -> Vec<u8> {
    image_of(300, 200)
}

/// [`image`] of `w` × `h` samples.
fn image_of(w: usize, h: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let data: Vec<u8> = (0..w * h * 4)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8"
        ),
        &data,
    )
}

fn page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Arc<Document> {
    let mut pdf = Pdf::new(&format!("0 0 {} {}", PAGE.0, PAGE.1), content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("the file opens"))
}

/// (a) The image on the device: span runs and their repeats.
fn spans() -> Arc<Document> {
    page(
        &format!("q {} 0 0 {} 0 0 cm /Im1 Do Q", PAGE.0, PAGE.1),
        "/XObject << /Im1 5 0 R >>",
        vec![image()],
    )
}

/// (b) The image under `/ca 0.5`: mark runs.
fn marks() -> Arc<Document> {
    page(
        &format!("/G1 gs q {} 0 0 {} 0 0 cm /Im1 Do Q", PAGE.0, PAGE.1),
        "/XObject << /Im1 5 0 R >> /ExtGState << /G1 << /ca 0.5 >> >>",
        vec![image()],
    )
}

/// (c) An axial shading of two DeviceCMYK colours under `/ca 0.5`, its gradient over a tenth of
/// the page width, extended on both sides: mark rows, mostly flat and partly graded.
fn rows() -> Arc<Document> {
    let (a, b) = (PAGE.0 * 9 / 20, PAGE.0 * 11 / 20);
    page(
        "/G1 gs /Sh1 sh",
        &format!(
            "/ExtGState << /G1 << /ca 0.5 >> >> /Shading << /Sh1 << /ShadingType 2 \
             /ColorSpace /DeviceCMYK /Coords [{a} 0 {b} 0] /Extend [true true] /Function << \
             /FunctionType 2 /Domain [0 1] /C0 [0.9 0.1 0 0.2] /C1 [0 0.7 0.8 0] /N 1 >> >> >>"
        ),
        Vec::new(),
    )
}

/// The render through a store, the checks (1) and (2), then (3) and (4). `bound`: twice the
/// branch's `held`. `cut`: the window cuts an image draw or a shading draw, so the whole page's
/// record does not serve it.
///
fn check(name: &str, doc: impl FnOnce() -> Arc<Document>, bound: u64, cut: bool) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = doc();
    let page = doc.page(1).expect("a page").expect("the page");
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    let mut options = Options::new(72);
    options.threads = 2;
    options.band_rows = 16;
    options.kept = Some(kept.clone());
    let listed = render(&doc, &page, &options).expect("the list render");
    let stats = kept.stats();
    eprintln!("{name}: held {}", stats.held);
    assert_eq!(stats.pages, 1, "{name}: {stats:?}");
    // (1) The runs formed.
    assert!(stats.held <= bound, "{name}: held {} > {bound}", stats.held);
    // (2) The store's count holds its heap.
    let before = CURRENT.load(Ordering::Relaxed);
    kept.clear();
    let freed = before.saturating_sub(CURRENT.load(Ordering::Relaxed)) as u64;
    eprintln!("{name}: freed {freed}");
    assert!(
        freed as f64 <= 1.1 * stats.held as f64 + 65536.0,
        "{name}: freed {freed}, held {}",
        stats.held
    );
    // (3) The list with its runs paints what one band without a list does.
    options.kept = None;
    options.threads = 1;
    options.band_rows = 0;
    let whole = render(&doc, &page, &options).expect("the one-band render");
    assert!(listed.plates == whole.plates, "{name}: the plates differ");
    // (4) A window of another layout: its parts above row 240 add no routing bytes, so the
    // served hand-overs fall inside runs, and each window applies its part range (D4).
    options.threads = 2;
    options.band_rows = 16;
    options.kept = Some(kept.clone());
    render(&doc, &page, &options).expect("the capture");
    let hits = kept.stats().page_hits;
    options.window = Some(Window {
        x: 0,
        y: 240,
        width: PAGE.0,
        height: 240,
    });
    if cut {
        // The window's first render is fresh and puts its own record.
        render(&doc, &page, &options).expect("the window's capture");
        assert_eq!(
            kept.stats().page_hits,
            hits,
            "{name}: the cut window served by the page's record"
        );
    }
    let served = render(&doc, &page, &options).expect("the served window");
    assert_eq!(
        kept.stats().page_hits,
        hits + 1,
        "{name}: the window not served"
    );
    options.kept = None;
    let fresh = render(&doc, &page, &options).expect("the fresh window");
    assert!(
        served.plates == fresh.plates,
        "{name}: the served window differs"
    );
}

#[test]
fn image_spans_record() {
    check("spans", spans, 2_032_304, true);
}

#[test]
fn image_marks_record() {
    check("marks", marks, 1_593_464, true);
}

#[test]
fn shading_rows_record() {
    check("rows", rows, 320_960, true);
}

/// Two `/FlateDecode` DeviceGray 8-bit images of 2048 × 3072 samples (6 MiB decoded each, a
/// ramp), each drawn into half of a page of 72 × 72 pt.
fn two_images() -> Arc<Document> {
    let (w, h) = (2048usize, 3072usize);
    let image = |seed: usize| {
        let data: Vec<u8> = (0..w * h).map(|i| (i % w + i / w + seed) as u8).collect();
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /FlateDecode"
            ),
            &ifpdf_cos::testing::zlib(&data),
        )
    };
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "q 36 0 0 72 0 0 cm /A Do Q q 36 0 0 72 36 0 cm /B Do Q",
    );
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
    pdf.objects = vec![image(0), image(85)];
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("the file opens"))
}

/// The peak live heap of `run` above the live heap before it.
fn peak_above<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let out = run();
    (out, PEAK.load(Ordering::Relaxed).saturating_sub(before))
}

/// Through a store of 8 MiB, the second image's capture grows while the first is held only within
/// the store's limit: the peak live heap of the render passes a fresh render's by at most the
/// limit and 1 MiB.
#[test]
fn capture_within_limit() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = two_images();
    let page = doc.page(1).expect("a page").expect("the page");
    let mut options = Options::new(72);
    options.threads = 1;
    let (fresh, d_fresh) = peak_above(|| render(&doc, &page, &options).expect("the fresh render"));
    let limit = 8usize << 20;
    let (stored, d_store) = peak_above(|| {
        options.kept = Some(KeptDocument::new(Arc::clone(&doc), limit as u64));
        render(&doc, &page, &options).expect("the render with the store")
    });
    eprintln!("peak above the start: fresh {d_fresh}, with the store {d_store}");
    assert!(
        d_store <= d_fresh + limit + (1 << 20),
        "fresh {d_fresh}, with the store {d_store}"
    );
    assert!(stored.plates == fresh.plates, "the plates differ");
}

/// A window that leaves out a few page rows cuts both draws of the skewed image before their
/// first row. Under `cut_page_bytes` 0 the capture is dropped as it grows: the peak live heap of
/// the render passes a render's without a store by at most two hand-overs of 4 MiB and what the
/// store holds after it, where the record takes 32 MiB or more; its prepared page is kept and
/// serves the next call.
#[test]
fn cut_capture_dropped_at_bound() {
    // Before the page: its image of several MB would count in another case's peak.
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 1.5 device pixels per sample: a run of the record per sample and row. Two draws: the record
    // passes what the storeless render holds in its windows.
    let (w, h) = (1440usize, 960usize);
    let doc = page(
        "/G1 gs q 648 24 72 456 0 0 cm /Im1 Do /Im1 Do Q",
        "/XObject << /Im1 5 0 R >> /ExtGState << /G1 << /ca 0.5 >> >>",
        vec![image_of(w, h)],
    );
    let page = doc.page(1).expect("a page").expect("the page");
    let mut options = Options::new(216);
    options.threads = 1;
    options.window = Some(Window {
        x: 0,
        y: 0,
        width: PAGE.0 * 3,
        height: PAGE.1 * 3 - 32,
    });
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    options.kept = Some(kept.clone());
    render(&doc, &page, &options).expect("the render that keeps its record");
    let stats = kept.stats();
    let record = stats.held - stats.prepared_held;
    eprintln!("the record {record}");
    assert!(stats.pages == 1 && record >= 32 << 20, "{stats:?}");
    options.kept = None;
    kept.clear();
    let (fresh, d_fresh) = peak_above(|| render(&doc, &page, &options).expect("the fresh render"));
    assert!(
        record as usize > d_fresh + (8 << 20),
        "a record of {record} held to the end would stay within the bound of {d_fresh}"
    );
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    options.kept = Some(kept.clone());
    options.limits.cut_page_bytes = 0;
    let (stored, d_store) =
        peak_above(|| render(&doc, &page, &options).expect("the render with the store"));
    let stats = kept.stats();
    eprintln!("peak above the start: fresh {d_fresh}, with the store {d_store}, {stats:?}");
    assert!(
        d_store <= d_fresh + (8 << 20) + stats.held as usize,
        "fresh {d_fresh}, with the store {d_store}, {stats:?}"
    );
    assert_eq!(
        (stats.cut_pages_dropped, stats.pages, stats.prepared),
        (1, 0, 1),
        "{stats:?}"
    );
    assert!(stored.plates == fresh.plates, "the plates differ");
    let again = render(&doc, &page, &options).expect("the same call again");
    assert_eq!(kept.stats().prepared_hits, 1, "{:?}", kept.stats());
    assert!(again.plates == fresh.plates, "the replayed plates differ");
}

/// A zlib stream of stored blocks.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
    for (k, chunk) in chunks.iter().enumerate() {
        out.push(u8::from(k + 1 == chunks.len()));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// The in-memory hook of T3: the bytes `write_to` gives, by key; `rejected` counts the rejects.
#[derive(Default)]
struct Records {
    map: Mutex<std::collections::HashMap<ifpdf_render::RecordKey, Vec<u8>>>,
}

impl ifpdf_render::ImageRecords for Records {
    fn get(&self, key: &ifpdf_render::RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>> {
        let bytes = self.map.lock().unwrap().get(key)?.clone();
        Some(Box::new(bytes))
    }

    fn put(&self, key: &ifpdf_render::RecordKey, record: ifpdf_render::ImageRecord) {
        let mut bytes = Vec::new();
        record.write_to(&mut bytes).expect("written");
        self.map.lock().unwrap().insert(*key, bytes);
    }

    fn reject(&self, _key: &ifpdf_render::RecordKey, _reason: ifpdf_render::Rejected) {}
}

/// Its fixed fields (73 bytes: magic, format, head length, key, row bytes, height, count, work,
/// the answer's tag) with no rows held, the answer's work (8 bytes after a tag of 1 or 2), then a
/// warnings' count of 2^24 and no texts; the head's length and the CRC-32 trailer made valid.
///
fn forged(record: &[u8]) -> Vec<u8> {
    const FIXED: usize = 73;
    let answer = if matches!(record[FIXED - 1], 1 | 2) {
        8
    } else {
        0
    };
    let mut out = record[..FIXED + answer].to_vec();
    out.extend_from_slice(&(1u32 << 24).to_le_bytes());
    let head = out.len() as u32;
    out[12..16].copy_from_slice(&head.to_le_bytes());
    out[60..64].copy_from_slice(&0u32.to_le_bytes());
    let crc = crc32fast::hash(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

/// A record whose warnings' count is 2^24 with no texts reserves nothing by its count: the peak
/// live heap of a render through a hook giving such records passes that of the same render
/// through a store without a hook by at most 1 MiB, and the record is rejected.
#[test]
fn forged_count_reserves_nothing() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = page(
        "q 720 0 0 480 0 0 cm /A Do Q",
        "/XObject << /A 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(
                &(0..80u8)
                    .map(|i| i.wrapping_mul(37) ^ 1)
                    .collect::<Vec<_>>(),
            ),
        )],
    );
    let page = doc.page(1).expect("a page").expect("the page");
    let mut options = Options::new(72);
    options.threads = 1;
    let collect = Arc::new(Records::default());
    options.kept = Some(KeptDocument::with_records(
        Arc::clone(&doc),
        u64::MAX,
        collect.clone(),
    ));
    render(&doc, &page, &options).expect("the first render");
    let forgeries: std::collections::HashMap<_, _> = collect
        .map
        .lock()
        .unwrap()
        .iter()
        .map(|(key, record)| (*key, forged(record)))
        .collect();
    assert!(!forgeries.is_empty(), "the first render offered a record");
    let hook = Arc::new(Records {
        map: Mutex::new(forgeries),
    });
    let (_, plain) = peak_above(|| {
        options.kept = Some(KeptDocument::new(Arc::clone(&doc), u64::MAX));
        render(&doc, &page, &options).expect("the render without a hook")
    });
    let forged_store = KeptDocument::with_records(Arc::clone(&doc), u64::MAX, hook);
    let (_, through) = peak_above(|| {
        options.kept = Some(forged_store.clone());
        render(&doc, &page, &options).expect("the render through the forged records")
    });
    eprintln!("peak above the start: without a hook {plain}, forged records {through}");
    assert!(
        through <= plain + (1 << 20),
        "without a hook {plain}, forged {through}"
    );
    assert!(
        forged_store.stats().records_rejected >= 1,
        "{:?}",
        forged_store.stats()
    );
}

/// No paint copies the clip it is drawn under. Under 298 bars, a clip of 2 MB at 72 ppi, twenty
/// paints more of each kind allocate under 2 MB in all.
#[test]
fn a_complex_clip_is_not_copied_by_each_paint() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let bars = |y: u32, height: u32| -> String {
        let bar = |k| format!("{} {y} 1 {height} re ", 2 * k);
        (0..298).map(bar).collect::<String>() + "W n "
    };
    let all = bars(0, 842);
    let show = |y: u32| format!("BT /T3 1 Tf 0 {y} Td (a) Tj ET");
    let fill = "0 0 1 1 re f ";
    let space = "q BT /F1 10 Tf 7 Tr ( ) Tj ET 0 0 1 1 re f Q ";
    let stencil = "q 10 0 0 10 20 20 cm BI /IM true /W 40 /H 40 /BPC 1 /F /AHx ID > EI Q ";
    let image = "q 0 842 -595 0 595 0 cm /Im Do Q ";
    // The page, the glyph `a`, the greatest filter, the window's height.
    type Made<'a> = &'a dyn Fn(usize) -> (String, String);
    let wide = |n| {
        (
            all.clone() + &show(0),
            format!("595 0 0 0 595 842 d1 {}", fill.repeat(n)),
        )
    };
    let narrow = |n| {
        (
            all.clone() + &show(0),
            format!("300 0 0 0 300 842 d1 {}", fill.repeat(n)),
        )
    };
    let past = |n| {
        let page = bars(342, 400) + &show(350);
        (page, format!("300 0 0 0 300 30 d1 {}", fill.repeat(n)))
    };
    let of = |draw: &'static str| {
        let all = all.clone();
        move |n| (all.clone() + &draw.repeat(n), String::new())
    };
    let (spaces, stencils, images) = (of(space), of(stencil), of(image));
    let cases: [(&str, Made<'_>, u32); 6] = [
        ("a wide glyph", &wide, 0),
        ("a narrow glyph", &narrow, 0),
        ("a glyph past the window", &past, 410),
        ("text clips", &spaces, 0),
        ("stencils", &stencils, 0),
        ("images", &images, 0),
    ];
    let mut bad = Vec::new();
    for (name, made, height) in cases {
        let allocated = |n: usize| {
            let (content, glyph) = made(n);
            let mut pdf = Pdf::new("0 0 595 842", &content);
            pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
                             /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 595 842] \
                             /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 5 0 R >> /Encoding << \
                             /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
                             /Widths [1] >> >> /XObject << /Im 6 0 R >>"
                .into();
            let gray = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace \
                        /DeviceGray /BitsPerComponent 8";
            pdf.objects = vec![
                stream("", glyph.as_bytes()),
                stream(gray, &[9, 99, 199, 50]),
            ];
            let doc = Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("opens");
            let page = doc.page(1).expect("a page").expect("the page");
            let mut options = Options::new(72);
            // An image row is a command of a list alone.
            (options.threads, options.band_rows) = if name == "images" { (2, 16) } else { (1, 0) };
            if name == "stencils" {
                options.image_filter = ifpdf_render::ImageFilter::Greatest;
            }
            options.window = (height > 0).then_some(Window {
                x: 0,
                y: 0,
                width: 595,
                height,
            });
            let before = TOTAL.load(Ordering::Relaxed);
            let drawn = render(&doc, &page, &options).expect("the render");
            assert!(drawn.omitted.list.is_empty(), "{name}: {:?}", drawn.omitted);
            TOTAL.load(Ordering::Relaxed) - before
        };
        allocated(20);
        let more = allocated(40).saturating_sub(allocated(20));
        eprintln!("{name}: {more} bytes");
        if more >= 2 << 20 {
            bad.push(format!("{name}: {more}"));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}
