//! The peak of a render call follows its window in pixels, not the resolution. A counting global
//! allocator, as in `pass_memory.rs`; one test, the counters are shared.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Options, Window};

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

/// The page side in points.
const SIDE: u32 = 576;
/// The window side in pixels.
const WINDOW: u32 = 128;
/// The multiple of the peak at 72 ppi that the peak at 4608 ppi stays within.
const TIMES: u64 = 2;
/// Two work blocks past the window.
const BLOCKS: u64 = 2 << 20;

/// 36 bars 8 pt wide with long straight sides over the whole page.
fn bars() -> String {
    (0..36)
        .map(|i| format!("{} 0 8 {SIDE} re ", 16 * i))
        .collect()
}

/// A polyline up from `y` with a vertex every 4 pt, 1 pt to and fro.
fn zigzag(x: i32, y: i32, height: i32) -> Vec<(i32, i32)> {
    (0..=height / 4).map(|k| (x + k % 2, y + 4 * k)).collect()
}

fn polyline(points: &[(i32, i32)]) -> String {
    let mut path = String::new();
    for (k, (x, y)) in points.iter().enumerate() {
        path.push_str(&format!("{x} {y} {} ", if k == 0 { "m" } else { "l" }));
    }
    path
}

/// 36 bars with zigzag sides, from `x` and `y`, `height` pt tall: no side is long.
fn comb(x: i32, y: i32, height: i32) -> String {
    (0..36)
        .map(|i| {
            let mut bar = zigzag(16 * i + x, y, height);
            bar.extend(zigzag(16 * i + x + 8, y, height).into_iter().rev());
            polyline(&bar) + "h "
        })
        .collect()
}

/// 36 zigzag lines over the page.
fn lines() -> String {
    (0..36)
        .map(|i| polyline(&zigzag(16 * i, 0, SIDE as i32)))
        .collect()
}

/// A self-crossing star over the page.
fn star() -> String {
    let point = |i: i32| {
        let a = std::f64::consts::TAU * f64::from(i * 20 % 41) / 41.0;
        (288.0 + 280.0 * a.cos(), 288.0 + 280.0 * a.sin())
    };
    let mut path = String::new();
    for i in 0..41 {
        let (x, y) = point(i);
        path.push_str(&format!(
            "{x:.2} {y:.2} {} ",
            if i == 0 { "m" } else { "l" }
        ));
    }
    path + "h "
}

/// What the content of a case drawn without the compositor starts with: a comment.
const OPAQUE: &str = "%opaque\n";

/// The page of a case: `content` over the resources that the cases name, without the transparent
/// ones for a content of [`OPAQUE`].
fn page(content: &str) -> Vec<u8> {
    let font = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-font/tests/fixtures/f1-nobytecode.ttf"
    );
    let font = std::fs::read(font).expect("the font");
    let bits: Vec<u8> = (0..512u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let gray: Vec<u8> = bits.iter().cycle().take(64 * 64).copied().collect();
    let all = format!("/BBox [0 0 {SIDE} {SIDE}]");
    let glyph: String = (0..36)
        .map(|i| format!("{} 0 14 1000 re ", 28 * i))
        .collect();
    let (comb, lines) = (comb(0, 0, SIDE as i32), lines());
    let mut pdf = Pdf::new(&format!("0 0 {SIDE} {SIDE}"), content);
    pdf.resources = "/ExtGState << /A << /ca 0.5 /CA 0.5 >> /O << /OP true /op true /OPM 1 >> \
         /OA << /OP true /op true /OPM 1 /ca 0.5 /CA 0.5 >> \
         /S << /SMask << /S /Luminosity /G 7 0 R >> >> >> \
         /Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans \
         /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >> /T3 13 0 R >> \
         /XObject << /GI 8 0 R /Im 9 0 R /ImM 10 0 R >> \
         /Pattern << /P2 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /Coords [0 0 576 576] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
         /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >> /T 11 0 R /TB 12 0 R \
         /TS 16 0 R /TO 17 0 R /TR 18 0 R /TN 19 0 R /TI 20 0 R /TC 21 0 R /TW 22 0 R /TP 23 0 R /TX 24 0 R /TM 25 0 R \
         /PB << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /BBox [10 10 566 566] /Coords [0 0 576 576] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> \
         >> >> >> /Shading << /SB << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /BBox [10 10 566 566] /Coords [0 0 576 576] /Extend [true true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >>"
        .into();
    if content.starts_with(OPAQUE) {
        pdf.resources = (pdf.resources)
            .replace("/ExtGState", "/Left1")
            .replace("/XObject", "/Left2");
    }
    pdf.objects = vec![
        // 5, 6: the font.
        stream(&format!("/Length1 {}", font.len()), &font),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
          /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
          /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
        // 7: the soft mask.
        stream(
            &format!(
                "/Type /XObject /Subtype /Form {all} \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            b"0.5 g 0 0 576 576 re f",
        ),
        // 8: an isolated knockout group.
        stream(
            &format!(
                "/Type /XObject /Subtype /Form {all} \
                 /Resources << /ExtGState << /A << /ca 0.5 /CA 0.5 >> >> >> \
                 /Group << /S /Transparency /I true /K true >>"
            ),
            format!("/A gs 1 0 0 0 k {comb} f 0 1 0 0 K {lines} S").as_bytes(),
        ),
        // 9, 10: an image and a stencil.
        stream(
            "/Type /XObject /Subtype /Image /Width 64 /Height 64 /BitsPerComponent 8 \
             /ColorSpace /DeviceGray",
            &gray,
        ),
        stream(
            "/Type /XObject /Subtype /Image /ImageMask true /Width 64 /Height 64 \
             /BitsPerComponent 1",
            &bits,
        ),
        // 11, 12: a tiling of small cells and one cell over the page.
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] \
             /XStep 40 /YStep 40 /Resources << >>",
            b"1 0 0 0 k 5 5 30 30 re f 0 1 0 0 K 0 0 m 40 40 l S",
        ),
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 {all} \
                 /XStep 576 /YStep 576 /Resources << >>"
            ),
            format!("1 0 0 0 k {comb} f").as_bytes(),
        ),
        // 13, 14, 15: a Type 3 font and its glyphs.
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 14 0 R /b 15 0 R >> \
          /Encoding << /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 \
          /Widths [1000 1000] /Resources << >> >>"
            .to_vec(),
        stream("", format!("1000 0 0 0 1000 1000 d1 {glyph} f").as_bytes()),
        stream("", format!("1000 0 d0 {glyph} f").as_bytes()),
        // 16 to 19, for `exceptions`: a cell of 12 pt; one that turns overprint on; one over the page
        // in a turned lattice; one as tall as the page and 1/50 pt wide, which the shading it names
        // keeps from being drawn once and repeated.
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 12 12] \
             /XStep 12 /YStep 12 /Resources << >>",
            b"1 0 0 0 k 1 1 10 10 re f",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] \
             /XStep 40 /YStep 40 /Resources << /ExtGState << /O << /OP true /op true >> >> >>",
            b"/O gs 1 0 0 0 k 5 5 30 30 re f",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 900 900] \
             /XStep 900 /YStep 900 /Matrix [0.8 0.6 -0.6 0.8 200 -300] /Resources << >>",
            b"1 0 0 0 k 0 0 900 900 re f",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 0.02 576] \
             /XStep 0.02 /YStep 576 /Resources << /Shading << /S << /ShadingType 2 >> >> >>",
            b"1 0 0 0 k 0 0 1 400 re f",
        ),
        // 20 to 23: a cell over the page with the image; cells of 8 pt and over the page with a clip;
        // one of 3 pt in a turned lattice.
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 {all} /XStep 576 \
                 /YStep 576 /Resources << /XObject << /Im 9 0 R >> >>"
            ),
            b"576 0 0 576 0 0 cm /Im Do",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 8 8] /XStep 8 \
             /YStep 8 /Resources << >>",
            b"0 0 m 8 1 l 7 8 l h W n 1 0 0 0 k 0 0 8 8 re f",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 3 3] /XStep 3 \
             /YStep 3 /Matrix [0.8 0.6 -0.6 0.8 200 -300] /Resources << >>",
            b"1 0 0 0 k 0 0 2 2 re f",
        ),
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 {all} /XStep 576 \
                 /YStep 576 /Resources << >>"
            ),
            format!("{comb} W n 1 0 0 0 k 0 0 576 576 re f").as_bytes(),
        ),
        // 24: a cell over the page with text.
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 {all} /XStep 576 \
                 /YStep 576 /Resources << /Font << /F1 << /Type /Font /Subtype /TrueType \
                 /BaseFont /PdfeTestSans /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >> >> >>"
            ),
            b"1 0 0 0 k BT /F1 300 Tf 0 200 Td (Win) Tj ET",
        ),
        // 25: the narrow cell of 19, repeated.
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 0.02 576] \
             /XStep 0.02 /YStep 576 /Resources << >>",
            b"1 0 0 0 k 0 0 1 400 re f",
        ),
    ];
    pdf.bytes()
}

/// A case: its name and content. Each holds a code path of its own.
fn cases() -> Vec<(&'static str, String)> {
    let full = "0 0 576 576 re";
    let (c, l) = (comb(0, 0, SIDE as i32), lines());
    let miss = comb(0, 0, 200);
    let dense = format!("{} W n {} W n", comb(0, 216, 144), comb(4, 216, 144));
    let clips = format!("{c} W n {} W* n", star());
    let show = |mode: &str| format!("BT /F1 300 Tf {mode} 0 200 Td (Win) Tj ET");
    let both_p2 = "/Pattern cs /P2 scn /Pattern CS /P2 SCN";
    let both_t = "/Pattern cs /T scn /Pattern CS /T SCN";
    vec![
        ("fill", format!("1 0 0 0 k {} f", bars())),
        // The cell's sample is kept as spans.
        ("tile sample", format!("{OPAQUE} /Pattern cs /TS scn {c} f")),
        ("text clip", format!("{} 1 0 0 0 k {full} f", show("7 Tr"))),
        ("op fill", format!("/O gs 1 0 0 0 k {c} f")),
        ("op stroke", format!("/O gs 1 0 0 0 K {l} S")),
        ("ca fill", format!("/A gs 1 0 0 0 k {c} f")),
        ("ca stroke", format!("/A gs 1 0 0 0 K {l} S")),
        ("B op ca", format!("/OA gs 1 0 0 0 k 0 1 0 0 K {c} B")),
        ("smask fill", format!("/S gs 1 0 0 0 k {c} f")),
        ("smask fill, miss", format!("/S gs 1 0 0 0 k {miss} f")),
        ("iso ko ca", "/A gs /GI Do".into()),
        ("clip2 fill", format!("{clips} 1 0 0 0 k {full} f")),
        ("clip2 fill, 144 pt", format!("{dense} 1 0 0 0 k {full} f")),
        ("clip image", format!("{c} W n 576 0 0 576 0 0 cm /Im Do")),
        (
            "clip smask fill",
            format!("/S gs {c} W n 1 0 0 0 k {full} f"),
        ),
        ("P2 fill", format!("/Pattern cs /P2 scn {c} f")),
        ("P2 stroke", format!("/Pattern CS /P2 SCN {l} S")),
        ("BBox fill", format!("/Pattern cs /PB scn {c} f")),
        ("BBox stroke", format!("/Pattern CS /PB SCN {l} S")),
        ("BBox sh", format!("{c} W n /SB sh")),
        (
            "BBox stencil",
            "/Pattern cs /PB scn 576 0 0 576 0 0 cm /ImM Do".into(),
        ),
        ("tiling fill", format!("/Pattern cs /T scn {c} f")),
        ("gs mode, tiling", format!("/Pattern cs /T scn {c} f")),
        ("rough tiling", format!("/Pattern cs /T scn {c} f")),
        ("rough B P2 ca", format!("/A gs {both_p2} {c} B")),
        (
            "rough stencil P2",
            "/Pattern cs /P2 scn 576 0 0 576 0 0 cm /ImM Do".into(),
        ),
        ("tiling stroke", format!("/Pattern CS /T SCN {l} S")),
        // The window's rows fill the box of the area, which is no rectangle.
        (
            "tiling bar fill",
            "/Pattern cs /T scn 268 0 40 500 re 270 540 30 36 re f".into(),
        ),
        (
            "tiling bar stroke",
            "/Pattern CS /T SCN 40 w 288 0 m 288 500 l 288 540 m 288 576 l S".into(),
        ),
        ("tiling big cell", format!("/Pattern cs /TB scn {full} f")),
        (
            "clipped stencil",
            format!("{c} W n /Pattern cs /P2 scn 576 0 0 576 0 0 cm /ImM Do"),
        ),
        ("cell image", format!("/Pattern cs /TI scn {c} f")),
        ("cell clip", format!("/Pattern cs /TC scn {c} f")),
        ("cell text", format!("/Pattern cs /TX scn {c} f")),
        ("narrow cell", format!("/A gs /Pattern cs /TM scn {c} f")),
        ("turned", format!("/Pattern cs /TW scn {c} f")),
        ("text ca", format!("/A gs 1 0 0 0 k {}", show(""))),
        (
            "text Tr2 op ca",
            format!("/OA gs 1 0 0 0 k 0 1 0 0 K {}", show("2 Tr")),
        ),
        (
            "text stroke",
            format!("{OPAQUE} 0 1 0 0 K {}", show("1 Tr")),
        ),
        (
            "text Tr2",
            format!("{OPAQUE} 0 1 0 0 k 1 0 0 0 K {}", show("2 Tr")),
        ),
        (
            "text Tr2 P2",
            format!("{OPAQUE} {both_p2} {}", show("2 Tr")),
        ),
        (
            "text Tr2 P2 ca",
            format!("/A gs {both_p2} {}", show("2 Tr")),
        ),
        ("text Tr2 T", format!("{OPAQUE} {both_t} {}", show("2 Tr"))),
        ("text Tr2 T ca", format!("/A gs {both_t} {}", show("2 Tr"))),
        ("B P2 ca", format!("/A gs {both_p2} {c} B")),
        ("B T ca", format!("/A gs {both_t} {c} B")),
        ("text P2", format!("/Pattern cs /P2 scn {}", show(""))),
        (
            "stencil P2",
            "/Pattern cs /P2 scn 576 0 0 576 0 0 cm /ImM Do".into(),
        ),
        (
            "stencil TB",
            "/Pattern cs /TB scn 576 0 0 576 0 0 cm /ImM Do".into(),
        ),
        ("text T", format!("/Pattern cs /T scn {}", show(""))),
        (
            "type3 d0",
            "1 0 0 0 k BT /T3 576 Tf 0 0 Td (b) Tj ET".into(),
        ),
        (
            "type3 d1",
            "1 0 0 0 k BT /T3 576 Tf 0 0 Td (a) Tj ET".into(),
        ),
        (
            "d1 glyph",
            format!("{c} W n 1 0 0 0 k BT /T3 8 Tf 280 288 Td (aa) Tj ET"),
        ),
    ]
}

/// The exceptions E5 to E8 of the rule (`docs/guide/embedding.md`). For a tiling: E5, the area
/// under a cell that may turn overprint on, before any object with overprint, and in the gs mode
/// after one or under a soft mask; E6, the area under a cell taller than a block, in the rows of a
/// tile for a turned lattice or a clip in the cell, or with more than 64 tiles in the window of a
/// cell that is not drawn once and repeated. E7: under a tall cell a stroke that a soft mask covers
/// and a stencil that is turned; glyphs that overlap, whose rows in the window fill the box of them
/// all. E8, a `d1` glyph under a tall clip that is no rectangle: a tall one, and one past the
/// window that a later object may read; and a tall one painted by a tiling.
fn exceptions() -> Vec<(&'static str, String)> {
    let c = comb(0, 0, SIDE as i32);
    let tiled = |name: &str| format!("/Pattern cs /{name} scn {c} f");
    let glyph = "BT /T3 576 Tf 0 0 Td (a) Tj ET";
    let stencil = |matrix: &str| format!("/Pattern cs /TB scn {matrix} cm /ImM Do");
    vec![
        ("E5 overprint", format!("/A gs {}", tiled("TO"))),
        ("gs mode, masked", format!("/S gs {}", tiled("T"))),
        (
            "gs mode, overprint first",
            format!("/O gs 1 0 0 0 k 280 280 9 9 re f {}", tiled("T")),
        ),
        ("E6 turned", format!("/A gs {}", tiled("TR"))),
        ("E6 narrow", format!("/A gs {}", tiled("TN"))),
        ("E6 cell clip", format!("/A gs {}", tiled("TP"))),
        (
            "E7 masked stroke",
            format!("/S gs 1 0 0 0 k /Pattern CS /T SCN {} B", bars()),
        ),
        ("E7 turned stencil", stencil("500 288 -288 500 180 -100")),
        (
            "E7 overlapping glyphs",
            format!(
                "/A gs /Pattern cs /T scn BT /F1 300 Tf -66 Tc 235 200 Td ({}) Tj ET",
                "i".repeat(64)
            ),
        ),
        ("E8 clipped d1 glyph", format!("{c} W n 1 0 0 0 k {glyph}")),
        (
            "E8 overprinted d1 glyph",
            format!("{c} W n /O gs 1 0 0 0 k BT /T3 8 Tf 280 100 Td (aa) Tj ET"),
        ),
        ("E8 tiled d1 glyph", format!("/Pattern cs /T scn {glyph}")),
    ]
}

/// The estimate `Spent::memory` and the counted peak of live bytes above the call's start, for the
/// window at the page's centre; the case `name` tells the gs mode and a rough render.
fn peaks(name: &str, bytes: &[u8], ppi: u32) -> [u64; 2] {
    let doc = open(bytes);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(ppi);
    let corner = (SIDE * ppi / 144 - WINDOW / 2) as i32;
    options.window = Some(Window {
        x: corner,
        y: corner,
        width: WINDOW,
        height: WINDOW,
    });
    options.threads = 2;
    options.gs_mode = name.starts_with("gs mode");
    options.rough_window = name.starts_with("rough");
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    result.expect("the window");
    [spent.memory, peak as u64]
}

/// T-rule: for one content and one window in pixels the peak at 4608 ppi is at most [`TIMES`] the
/// peak at 72 ppi and [`BLOCKS`] more, by the estimate and by the allocator (a buffer that nobody
/// charges leaves the estimate flat), the empty page's peak taken off the latter. A path, clip,
/// glyph or region built whole breaks it, while every plate stays equal. Each of [`exceptions`]
/// does break it, and its bytes are in the estimate.
#[test]
fn peak_follows_the_window() {
    let empty = page("");
    let empty = [peaks("", &empty, 72)[1], peaks("", &empty, 4608)[1]];
    let mut failed = Vec::new();
    let all = (cases().into_iter().map(|case| (case, true)))
        .chain(exceptions().into_iter().map(|case| (case, false)));
    for ((name, content), follows) in all {
        let bytes = page(&content);
        let [mut low, mut high] = [peaks(name, &bytes, 72), peaks(name, &bytes, 4608)];
        low[1] = low[1].saturating_sub(empty[0]);
        high[1] = high[1].saturating_sub(empty[1]);
        println!("{name}: {low:?} at 72 ppi, {high:?} at 4608 ppi");
        let holds = (0..2).all(|k| high[k] <= TIMES * low[k] + BLOCKS);
        if holds != follows || (!follows && high[1] > high[0] + BLOCKS) {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "the peak follows the zoom: {failed:?}");
}
