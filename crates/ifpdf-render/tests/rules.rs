//! A2: rules without gs — relations: 'draft', 8 and 16 bits, a clip larger than the page, the
//! guard box, a refusal, determinism (A7).
//!

mod common;

use std::collections::BTreeSet;

use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Samples, render};

fn run(pdf: &Pdf, options: &Options) -> Result<Rendered, Error> {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

fn hash(rendered: &Rendered) -> String {
    plates_hash(&to_gsref(&rendered.plates))
}

fn draft(ppi: u32) -> Options {
    let mut o = Options::new(ppi);
    o.draft = true;
    o
}

const RECT: &str = "0 0 0 1 k 10 10 30 20 re f 1 0 0 0 k 25 15 20 20 re f";

/// Stroke is ready (before it — skipped, for `B`, `b` — fill only): the 'draft' of a page with a
/// stroke and `B`, `b` = the normal render, with nothing skipped.
///
///
///
///
///
///
#[test]
fn refused_show_left_out_in_both_modes() {
    let plain = run(&Pdf::new("0 0 60 60", RECT), &Options::new(72)).unwrap();
    assert!(plain.skipped.is_empty());
    let mut text = Pdf::new(
        "0 0 60 60",
        &format!("{RECT} BT /F1 12 Tf 5 40 Td <0041> Tj ET"),
    );
    text.resources = "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /PdfeTest \
                      /Encoding /Identity-V /DescendantFonts [<< /Type /Font \
                      /Subtype /CIDFontType2 /BaseFont /PdfeTest /W2 (x) /CIDSystemInfo << \
                      /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >> >>"
        .into();
    for options in [Options::new(72), draft(72)] {
        let rendered = run(&text, &options).unwrap();
        assert_eq!(hash(&rendered), hash(&plain));
        assert!(rendered.skipped.is_empty());
        assert!(rendered.omitted.list.iter().any(|r| r.reason == "font"));
    }
    let path = "0 0 0 1 k 10 10 m 50 15 l 30 50 l 20 30 l";
    let mut pages = vec![("обводка".to_string(), format!("{RECT} 2 w 0 0 m 60 60 l S"))];
    for b in ["B", "B*", "b", "b*"] {
        pages.push((b.to_string(), format!("{path} 1 0 0 0 K 3 w {b}")));
    }
    for (name, content) in pages {
        let pdf = Pdf::new("0 0 60 60", &content);
        let normal = run(&pdf, &Options::new(72)).unwrap();
        let rough = run(&pdf, &draft(72)).unwrap();
        assert_eq!(hash(&rough), hash(&normal), "{name}");
        assert_ne!(hash(&normal), hash(&plain), "{name}");
        assert!(rough.skipped.is_empty(), "{name}");
        assert!(!rough.warnings.iter().any(|w| w.code == "render.draft"));
    }
}

/// The set of painted pixels of a path of one colour without a clip (colourant 100 %) is the same
/// at 8 and 16 bits.
#[test]
fn eight_and_sixteen_paint_same_pixels() {
    let pdf = Pdf::new(
        "0 0 60 60",
        "0 0 0 1 k 3.3 4.7 m 55.1 12.9 l 40 58.25 l 7 33 l h 30 30 m 50 50 20 60 10 10 c f*",
    );
    let painted = |bits: Bits| -> Vec<bool> {
        let mut o = Options::new(150);
        o.bits = bits;
        let r = run(&pdf, &o).unwrap();
        match &r.plates.planes[3].samples {
            Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    let eight = painted(Bits::Eight);
    assert!(eight.iter().any(|&p| p));
    assert_eq!(eight, painted(Bits::Sixteen));
}

/// `W n` with a rectangle larger than the page = without a clip.
#[test]
fn page_sized_clip_changes_nothing() {
    let body = "0 0 0 1 k 3.3 4.7 m 55.1 12.9 l 40 58.25 l h f";
    let a = run(&Pdf::new("0 0 60 60", body), &Options::new(300)).unwrap();
    let b = run(
        &Pdf::new("0 0 60 60", &format!("-10 -10 300 300 re W n {body}")),
        &Options::new(300),
    )
    .unwrap();
    assert_eq!(hash(&a), hash(&b));
}

/// The guard box (R4): a path of segments with points beyond ±2²³ px — the same pixels as a path
/// pre-clipped by the test inside the range; curves beyond the limit — no panic, two runs are
/// equal.
#[test]
fn guard_frame_relations() {
    // A 64 × 64 pt page at 72 ppi: the matrix [1 0 0 −1 0 64], the device points are exact in
    // `f32`. The vertex (32, 32), the edges with slopes ±½ go off to 2²⁵ px (beyond 2²³) — and the
    // same lines up to 2²⁰ px.
    let far = Pdf::new(
        "0 0 64 64",
        "0 0 0 1 k -33554400 -16777184 m 32 32 l 33554464 -16777184 l h f",
    );
    let near = Pdf::new(
        "0 0 64 64",
        "0 0 0 1 k -1048544 -524256 m 32 32 l 1048608 -524256 l h f",
    );
    let a = run(&far, &Options::new(72)).unwrap();
    let b = run(&near, &Options::new(72)).unwrap();
    assert!(a.spent.pixels > 0);
    assert_eq!(hash(&a), hash(&b));
    let curves = Pdf::new(
        "0 0 60 60",
        "0 0 0 1 k 10 10 m 90000000 -5 -70000000 80000000 50 50 c \
         1000000000 0 0 1000000000 0 0 cm 0 0 m 1 2 3 -4 5 6 c f",
    );
    let a = run(&curves, &Options::new(300)).unwrap();
    let b = run(&curves, &Options::new(300)).unwrap();
    assert_eq!(hash(&a), hash(&b));
}

/// A path inside the range ±2²³ px — including a curve with a control point between the guard box
/// (page ± 2¹⁶ px) and 2²³ — is not touched by the box: on a 60 × 60 pt page the same pixels as in
/// the first 60 columns of a page 200 000 pt wide, where the same points are inside the box.
#[test]
fn guard_frame_leaves_in_range_paths() {
    // Control points and vertices at x = 100 000 px — beyond the box of the narrow page (60 + 2¹⁶)
    // and inside the box of the wide one (200 000 + 2¹⁶); in y — inside both. The curve — in K, the
    // wedge — in C.
    let body = "0 0 0 1 k 10 10 m 100000 -5 -60000 60000 50 50 c h f \
                1 0 0 0 k 30 30 m 100000 65000 l 100000 0 l h f";
    let render_planes = |media: &str| -> (u32, Vec<Vec<u8>>) {
        let r = run(&Pdf::new(media, body), &Options::new(72)).unwrap();
        assert!(!r.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
        let planes = r.plates.planes[..4]
            .iter()
            .map(|p| match &p.samples {
                Samples::U8(v) => v.clone(),
                Samples::U16(_) => panic!("8 bits"),
            })
            .collect();
        (r.plates.width, planes)
    };
    let (w, narrow) = render_planes("0 0 60 60");
    let (wide_w, wide) = render_planes("0 0 200000 60");
    assert_eq!(w, 60);
    for (k, (a, b)) in narrow.iter().zip(&wide).enumerate() {
        let cropped: Vec<u8> = b
            .chunks(wide_w as usize)
            .flat_map(|row| row[..60].to_vec())
            .collect();
        assert_eq!(*a, cropped, "plate {k}");
    }
    assert!(narrow[0].iter().any(|&v| v != 0) && narrow[3].iter().any(|&v| v != 0));
}

/// The `NotReady` refusal — with a list by task, before the planes are allocated: an empty raster
/// is not built, the render work is zero.
///
///
///
#[test]
fn not_ready_before_planes() {
    let pdf = Pdf::new(
        "0 0 6000 6000",
        "1 0 0 rg 0 0 10 10 re f 2 w 1.5 j 0 0 m 9 9 l S",
    );
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &Options::new(1)).expect("the default reading draws");
    let doc = ifpdf_model::Document::open_gs_reading_stop(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    let page = doc.page(1).unwrap().unwrap();
    let (result, spent, content) = ifpdf_render::render_measured(&doc, &page, &Options::new(600));
    let Err(Error::NotReady(missing)) = result else {
        panic!("NotReady")
    };
    let tasks: Vec<&str> = missing.iter().map(|m| m.task).collect();
    assert!(
        (missing.iter().flat_map(|m| &m.kinds)).any(|k| k.contains(ifpdf_model::GS_STOP)),
        "{missing:?}"
    );
    assert_eq!(tasks, ["gs-repair"]);
    assert_eq!(spent.memory, 0);
    assert_eq!(spent.pixels, 0);
    assert!(content.operators > 0);
}

/// A7: two renders — equal hashes; the render of one page in four threads — the same.
#[test]
fn deterministic_across_threads() {
    let pdf = Pdf::new(
        "0 0 100 100",
        "0 0 0 1 k 20 20 m 120 80 -20 80 80 20 c h f* 0.5 g q 10 10 50 50 re W n \
         50 10 m 72.09 10 90 27.91 90 50 c 90 72.09 72.09 90 50 90 c f Q",
    );
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let one = {
        let page = doc.page(1).unwrap().unwrap();
        hash(&render(&doc, &page, &Options::new(300)).unwrap())
    };
    let hashes: BTreeSet<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let page = doc.page(1).unwrap().unwrap();
                    hash(&render(&doc, &page, &Options::new(300)).unwrap())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(hashes, BTreeSet::from([one]));
}

/// The page work limit (edges plus entries): one unit less than the work of the page — a `work`
/// refusal; exactly it — `Ok` with the same count.
#[test]
fn page_work_limit() {
    let pdf = Pdf::new(
        "0 0 60 60",
        "0 0 0 1 k 10 10 30 30 re W n 3 4 m 55 12 l 40 58 l h f 0 0 m 60 0 l 30 60 l h f",
    );
    let full = run(&pdf, &Options::new(150)).unwrap();
    let work = full.spent.work;
    assert!(work > 0);
    let mut o = Options::new(150);
    o.limits.work = work;
    assert_eq!(run(&pdf, &o).unwrap().spent.work, work);
    o.limits.work = work - 1;
    let Err(Error::Limit { what, limit, .. }) = run(&pdf, &o) else {
        panic!("work limit")
    };
    assert_eq!((what, limit), ("work", work - 1));
}

// Device (R2, R3, R9, R13, R14) ----------

const K_FN: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";

fn spots(content: &str, names: &[&str]) -> Pdf {
    let mut pdf = Pdf::new("0 0 10 10", content);
    let spaces: String = names
        .iter()
        .map(|n| format!("/{n} [/Separation /{n} /DeviceCMYK 5 0 R] "))
        .collect();
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.objects = vec![K_FN.as_bytes().to_vec()];
    pdf
}

fn samples(s: &Samples) -> Vec<u16> {
    match s {
        Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
        Samples::U16(v) => v.clone(),
    }
}

/// R3: the capacity S — the colourants of the resources, free slots min(S, 60) − colourants; the
/// shared buffer of free slots exists only with `All` and is written with the tone `All` — the same
/// as the other planes.
#[test]
fn shared_buffer_only_with_all() {
    // SpotA, SpotB, SpotC in the resources; only SpotA is registered.
    let names = ["SpotA", "SpotB", "SpotC", "All"];
    let plain = run(
        &spots("/SpotA cs 1 scn 0 0 10 10 re f", &names),
        &Options::new(72),
    )
    .unwrap()
    .plates;
    assert_eq!((plain.capacity, plain.free), (3, 2));
    assert!(plain.shared.is_none());
    let all = run(
        &spots("/SpotA cs /All cs 0.5 scn 0 0 10 10 re f", &names),
        &Options::new(72),
    )
    .unwrap()
    .plates;
    assert_eq!((all.capacity, all.free), (3, 2));
    let names: Vec<&[u8]> = all.planes.iter().map(|p| p.name.as_bytes()).collect();
    assert_eq!(
        names,
        [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black", b"SpotA"]
    );
    let shared = all.shared.as_ref().expect("the shared buffer with All");
    assert_eq!(samples(shared), samples(&all.planes[4].samples));
    assert_eq!(samples(shared), samples(&all.planes[0].samples));
    assert!(samples(shared).iter().all(|&v| v == 127));
}

/// R9: overprint on the raster — under the flag with OPM 1 a zero component of DeviceCMYK is not
/// drawn: the K of the backdrop stays, C — from the second fill. Without the flag — it knocks out.
#[test]
fn overprint_keeps_unpainted_planes() {
    let under = "0 0 0 1 k 0 0 10 10 re f";
    let over = "1 0 0 0 k 0 0 10 10 re f";
    let mut flagged = Pdf::new("0 0 10 10", &format!("{under} /OP gs {over}"));
    flagged.resources = "/ExtGState << /OP << /OP true /op true /OPM 1 >> >>".into();
    let mut plain = flagged.clone();
    plain.content = format!("{under} {over}").into_bytes();
    let base = run(&Pdf::new("0 0 10 10", under), &Options::new(72)).unwrap();
    let top = run(&Pdf::new("0 0 10 10", over), &Options::new(72)).unwrap();
    let flagged = run(&flagged, &Options::new(72)).unwrap();
    let plain = run(&plain, &Options::new(72)).unwrap();
    let plane = |r: &Rendered, i: usize| samples(&r.plates.planes[i].samples);
    assert_eq!(
        plane(&flagged, 3),
        plane(&base, 3),
        "the K of the backdrop is kept"
    );
    assert_eq!(plane(&flagged, 0), plane(&top, 0));
    assert_eq!(hash(&plain), hash(&top), "without the flag — it knocks out");
}

/// R14, R2: the work of colour conversion — in `Spent::color`, the memory of the colour caches — a
/// summand of `Spent::memory`; the limits of `Options::color` act: one unit less than the work of
/// the functions — `Limit`.
#[test]
fn color_work_is_spent_and_limited() {
    let mut pdf = Pdf::new("0 0 10 10", "/X cs 0.5 scn 0 0 10 10 re f");
    pdf.resources = "/ColorSpace << /X [/Separation /Non /DeviceCMYK 5 0 R] >>".into();
    pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.5 mul exch dup mul 0 0 }",
    )];
    let full = run(&pdf, &means(72)).unwrap();
    let color = full.spent.color;
    assert!(color.function_ops > 0);
    // The same fill in DeviceGray: the render without colour caches is the same, the memory
    // difference — the caches.
    let gray = run(&Pdf::new("0 0 10 10", "0 0 10 10 re f"), &means(72))
        .unwrap()
        .spent;
    assert!(color.memory > gray.color.memory);
    assert_eq!(
        full.spent.memory - color.memory,
        gray.memory - gray.color.memory
    );
    let mut o = means(72);
    o.color.function_ops = color.function_ops;
    assert!(run(&pdf, &o).is_ok());
    o.color.function_ops = color.function_ops - 1;
    let Err(Error::Limit { what, .. }) = run(&pdf, &o) else {
        panic!("function_ops limit")
    };
    assert_eq!(what, "function_ops");
}

/// A page of images in a DeviceN space with a sampled tint function goes on drawing at the default
/// `function_ops`. The images are too large to paint here: a small one, of samples that all differ,
/// gives the charge of a sample, which bounds that of any image, and the charge of the page is this
/// times its samples. The pages: a four-ink image of 4096 × 4096 placed 25 times, and as many
/// samples as the default held when it was 2^36 and a sample cost its interpolation nodes times
/// four outputs. Catches a default, or a price of a function, that refuses such a page.
#[test]
fn images_of_sampled_tints_fit_the_default() {
    const SIDE: usize = 16;
    let sample_charge = |inks: usize| {
        let names: Vec<String> = (0..inks).map(|j| format!("/Non{j}")).collect();
        let mut pdf = Pdf::new("0 0 16 16", "16 0 0 16 0 0 cm /I Do");
        pdf.resources = "/XObject << /I 5 0 R >>".into();
        let samples: Vec<u8> = (0..SIDE * SIDE)
            .flat_map(|at| (0..inks).map(move |j| if j == 0 { at as u8 } else { 100 }))
            .collect();
        let table: Vec<u8> = (0..4usize << inks).map(|v| (v * 5) as u8).collect();
        pdf.objects = vec![
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} \
                     /BitsPerComponent 8 /ColorSpace [/DeviceN [{}] /DeviceCMYK 6 0 R]",
                    names.join(" ")
                ),
                &samples,
            ),
            stream(
                &format!(
                    "/FunctionType 0 /Domain [{}] /Range [0 1 0 1 0 1 0 1] /Size [{}] \
                     /BitsPerSample 8",
                    vec!["0 1"; inks].join(" "),
                    vec!["2"; inks].join(" ")
                ),
                &table,
            ),
        ];
        let mut options = Options::new(72);
        options.unavailable = names.iter().map(|n| n.as_bytes()[1..].to_vec()).collect();
        let ops = run(&pdf, &options).unwrap().spent.color.function_ops;
        let count = (SIDE * SIDE) as u64;
        assert!(
            ops > 0 && ops.is_multiple_of(count),
            "{inks} inks: {ops}: the setup"
        );
        ops / count
    };
    let default = ifpdf_render::ColorLimits::default().function_ops;
    let before = |inks: u32| (1u64 << 36) / (4 << inks);
    for (inks, samples) in [(4, 25 * 4096 * 4096), (4, before(4)), (6, before(6))] {
        let page = sample_charge(inks as usize) * samples;
        assert!(page <= default, "{inks} inks, {samples} samples: {page}");
    }
}

/// R14: the memory of the planes before allocation — W·H·(4 + colourants)·sample bytes: a limit one
/// unit less — `Limit` before the run.
#[test]
fn planes_memory_counts_spots() {
    let pdf = spots(
        "/SpotA cs 1 scn 0 0 5 5 re f /SpotB cs 1 scn 5 5 5 5 re f",
        &["SpotA", "SpotB"],
    );
    let need = 10 * 10 * (4 + 2);
    let mut o = Options::new(72);
    o.limits.memory = need;
    let rendered = run(&pdf, &o);
    assert!(
        !matches!(rendered, Err(Error::Limit { need: n, .. }) if n == need),
        "exactly at the limit — no refusal on the planes"
    );
    o.limits.memory = need - 1;
    let Err(Error::Limit { what, need: n, .. }) = run(&pdf, &o) else {
        panic!("memory limit")
    };
    assert_eq!((what, n), ("memory", need));
}

/// The path of a text clip is checked against the remaining memory along the way, before the
/// raster. The price of a glyph — segments × 112 bytes and `Move` × 320 (a subpath and the first
/// element buffer); the glyph 'A' of `dots.ttf` [`DOTS`] has one `Move` per contour. The limit
/// after the first glyph — `need` = the memory before the text (not less than the planes) + the
/// price of one; after the second — the same memory + the price of two; exactly at the limit —
/// without this refusal.
#[test]
fn text_clip_path_is_memory_limited() {
    const SEGMENT: u64 = 2 * (3 * 16 + 8);
    const MOVE: u64 = 2 * 48 + 4 * 56;
    let pdf = dots_pdf(
        "0 0 100 100",
        "BT /F1 100 Tf 7 Tr (AA) Tj ET 0 0 100 100 re f",
    );
    let planes = 100 * 100 * 4;
    let glyph = DOTS * (SEGMENT + MOVE);
    let mut o = Options::new(72);
    let mut needs = Vec::new();
    for k in 1..=2 {
        o.limits.memory = planes + k * glyph - 1;
        let rendered = run(&pdf, &o);
        let Err(Error::Limit { what, need, limit }) = rendered else {
            panic!(
                "memory limit after the glyph {k}: {:?}",
                rendered.map(|r| r.warnings)
            )
        };
        assert_eq!((what, limit), ("memory", o.limits.memory));
        needs.push(need);
    }
    assert_eq!(needs[1] - needs[0], glyph, "the price of one glyph");
    let now = needs[0] - glyph;
    assert!(
        now >= planes,
        "memory before the text {now} < planes {planes}"
    );
    o.limits.memory = now + 2 * glyph;
    let rendered = run(&pdf, &o);
    assert!(
        !matches!(rendered, Err(Error::Limit { need, .. }) if need == now + 2 * glyph),
        "exactly at the limit — no refusal on the clip path"
    );
}

/// A model refusal in the font program at the width of a hidden glyph is not a page error but
/// `pdf.gs_reading` 'the width of a hidden glyph is unknown'; the same glyph visible — a page
/// error. The program — `/FontFile2` with the unsupported filter `[/FlateDecode /XXXDecode]` (a
/// broken FlateDecode alone is read as not embedded), no `/Widths`: the width — from the program.
/// Hidden content — R11, rendering as a 'draft'.
#[test]
fn hidden_glyph_program_error_is_warning() {
    let page = |content: &str| {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /Broken \
                         /FontDescriptor 6 0 R >> >> /Properties << /oc1 7 0 R >>"
            .into();
        pdf.objects = vec![
            stream("/Filter [/FlateDecode /XXXDecode]", b"not a zlib stream"),
            b"<< /Type /FontDescriptor /FontName /Broken /Flags 32 /FontBBox [0 0 1000 1000] \
               /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 \
               /FontFile2 5 0 R >>"
                .to_vec(),
            b"<< /Type /OCG /Name (L) >>".to_vec(),
        ];
        pdf.catalog = " /OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >>".into();
        pdf
    };
    let hidden = run(
        &page("/OC /oc1 BDC BT /F1 10 Tf 10 10 Td (A) Tj ET EMC"),
        &draft(72),
    );
    let warnings = match &hidden {
        Ok(rendered) => &rendered.warnings,
        Err(e) => panic!("hidden glyph: {e}"),
    };
    assert!(
        warnings
            .iter()
            .any(|w| w.code == "pdf.gs_reading" && w.text.contains("width of a hidden glyph")),
        "{warnings:?}"
    );
    let visible = run(&page("BT /F1 10 Tf 10 10 Td (A) Tj ET"), &draft(72));
    assert!(
        matches!(visible, Err(Error::Pdf(_))),
        "{:?}",
        visible.map(|r| r.warnings)
    );
}

/// Painted pixels of the plane `k`.
fn painted_plane(rendered: &Rendered, k: usize) -> Vec<bool> {
    match &rendered.plates.planes[k].samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// Text over an image with `/Interpolate` removes the 'smooth colour' (`Rendered::smooth`) from
/// exactly the pixels of the glyph — those painted on a page with the text alone; the other
/// pixels of the image are in the mask.
#[test]
fn text_clears_smooth_mask() {
    let text = "0 0 0 1 k BT /F1 60 Tf 10 25 Td (H) Tj ET";
    let page = |content: &str| {
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = "/XObject << /Im 5 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 \
                         /BaseFont /Helvetica >> >>"
            .into();
        pdf.objects = vec![stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 64],
        )];
        pdf
    };
    let mut o = Options::new(72);
    o.smooth_mask = true;
    let glyph = painted_plane(&run(&page(text), &o).unwrap(), 3);
    assert!(glyph.iter().any(|&p| p));
    let both = run(&page(&format!("q 100 0 0 100 0 0 cm /Im Do Q {text}")), &o).unwrap();
    let mask = both.smooth.expect("the mask is tracked");
    assert_eq!(mask.sources.len(), glyph.len());
    for (k, (source, &under)) in mask.sources.iter().zip(&glyph).enumerate() {
        assert_eq!(source.is_none(), under, "pixel {k}: {source:?}");
    }
}

/// An image mask inside a Type 3 `d1` glyph is cut by the glyph's box, like a fill: a glyph with a
/// 1 × 1 mask over 1 000 × 1 000 units and a glyph with a rectangle of the same size paint the
/// same pixels (the `d1` box — 500 × 500).
#[test]
fn image_in_type3_is_cut_by_glyph_frame() {
    let glyph = |proc: &[u8]| {
        let mut pdf = Pdf::new("0 0 100 100", "0 0 0 1 k BT /T3 50 Tf 10 10 Td (a) Tj ET");
        pdf.resources = "/Font << /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
                         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
                         /LastChar 97 /Widths [1000] >> >>"
            .into();
        let mut body = b"500 0 0 0 500 500 d1 ".to_vec();
        body.extend_from_slice(proc);
        pdf.objects = vec![stream("", &body)];
        painted_plane(&run(&pdf, &Options::new(72)).unwrap(), 3)
    };
    let rect = glyph(b"0 0 1000 1000 re f");
    let image = glyph(b"1000 0 0 1000 0 0 cm BI /IM true /W 1 /H 1 /BPC 1 ID \x00 EI");
    let count = |v: &[bool]| v.iter().filter(|&&p| p).count();
    assert!(count(&rect) > 0);
    assert_eq!(count(&image), count(&rect));
    assert_eq!(image, rect);
}

/// R13: profiles — from `Options::profiles`; a non-CMYK output profile — a model error
/// `pdf.unsupported` before the run, not a panic.
#[test]
fn engine_profiles_are_checked() {
    let mut o = Options::new(72);
    o.profiles =
        ifpdf_render::Profiles::new(GREY.into(), SRGB.into(), ISOCOATED.into(), GREY.into());
    let Err(Error::Pdf(error)) = run(&Pdf::new("0 0 10 10", "0.5 g 0 0 10 10 re f"), &o) else {
        panic!("profile refusal")
    };
    assert_eq!(error.kind.code(), "pdf.unsupported");
}

/// The R5 spaces, overprint and device parameters are drawn as in the normal mode: the hash is the
/// same, nothing is skipped.
///
#[test]
fn draft_draws_colour() {
    let mut pdf = spots(
        "1 0 0 rg 0 0 5 5 re f /SpotA cs 0.5 scn 5 0 5 5 re f \
         /OP gs 0 0 1 0 k 0 0 10 5 re f /P gs 0.5 g 0 5 10 5 re f",
        &["SpotA"],
    );
    pdf.resources.push_str(
        " /ExtGState << /OP << /OP true /op true /OPM 1 >> /P << /HT /Default /TR /Identity >> >>",
    );
    let plain = run(&pdf, &Options::new(72)).unwrap();
    let rough = run(&pdf, &draft(72)).unwrap();
    assert_eq!(hash(&rough), hash(&plain));
    assert!(rough.skipped.is_empty(), "{:?}", rough.skipped);
    assert!(!rough.warnings.iter().any(|w| w.code == "render.draft"));
}

/// A zlib stream of uncompressed deflate blocks (RFC 1951, §3.2.4) with adler32 (RFC 1950).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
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

/// Measurement V5: an Indexed table stream and type 0 samples longer than needed — the first needed
/// bytes are taken, the surplus has no effect (in gs the cells equal the cells of an exact-length
/// stream, no complaints): a page with a 100 000-byte tail — without a filter and in FlateDecode —
/// equals the page with exact-length streams.
#[test]
fn longer_streams_take_first_bytes() {
    let mut lcg = Lcg(1505);
    let table: Vec<u8> = (0..8 * 4).map(|_| lcg.below(256) as u8).collect();
    let samples: Vec<u8> = [0u8, 90, 170, 255]
        .iter()
        .flat_map(|&s| [s, 0, 0, 0])
        .collect();
    let tail: Vec<u8> = (0..100_000).map(|_| lcg.below(256) as u8).collect();
    let content: String = (0..8)
        .map(|i| format!("/I cs {i} sc {i} 0 1 5 re f "))
        .chain(
            ["0", "0.2", "0.5", "0.77", "1"]
                .iter()
                .enumerate()
                .map(|(k, t)| format!("/F cs {t} scn {k} 5 1 5 re f ")),
        )
        .collect();
    let page = |extra: &[u8], flate: bool| -> String {
        let body = |data: &[u8]| -> (Vec<u8>, &str) {
            let mut all = data.to_vec();
            all.extend_from_slice(extra);
            if flate {
                (zlib_stored(&all), "/Filter /FlateDecode ")
            } else {
                (all, "")
            }
        };
        let (t, t_filter) = body(&table);
        let (f, f_filter) = body(&samples);
        let mut pdf = Pdf::new("0 0 10 10", &content);
        pdf.resources = "/ColorSpace << /I [/Indexed /DeviceCMYK 7 5 0 R] \
                         /F [/Separation /Non /DeviceCMYK 6 0 R] >>"
            .to_string();
        pdf.objects = vec![
            stream(t_filter, &t),
            stream(
                &format!(
                    "{f_filter}/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] \
                     /Size [4] /BitsPerSample 8"
                ),
                &f,
            ),
        ];
        let rendered = run(&pdf, &means(72)).expect("Ok");
        hash(&rendered)
    };
    let exact = page(&[], false);
    assert_eq!(page(&[], true), exact, "exact, Flate");
    assert_eq!(page(&tail, false), exact, "tail");
    assert_eq!(page(&tail, true), exact, "tail, Flate");
}

/// A page with colour — Separation and DeviceN directly, a Separation with a name that is a prefix
/// of `None` (`/Non`) via the alternate (type 0), ICCBased PSO (the file link) and sRGB, Lab,
/// Indexed, overprint and intent — in four threads with shared parameters (the default links are
/// shared): the same hashes and `Spent` as for the render in one thread.
#[test]
fn color_deterministic_across_threads() {
    let mut pdf = Pdf::new(
        "0 0 100 100",
        "/S cs 0.6 scn 10 10 60 60 re f /OP gs /N cs 0.4 0.9 scn 30 30 60 60 re f \
         /Perceptual ri /I cs 0.8 0.3 0.1 sc 0 50 40 40 re f /L cs 50 30 -40 sc 50 0 30 30 re f \
         /X cs 2 sc 60 60 30 30 re f /T cs 0.35 scn 5 80 90 10 re f 0.2 0 0.1 0 k 0 0 20 20 re f \
         /P cs 0.1 0.6 0.2 0.05 sc 70 20 25 25 re f /R cs 0.2 0.5 0.9 sc 40 40 10 10 re f",
    );
    pdf.resources = "/ColorSpace << /S [/Separation /SpotA /DeviceCMYK 5 0 R] \
                     /N [/DeviceN [/SpotB /Orange] /DeviceCMYK 6 0 R] /I [/ICCBased 7 0 R] \
                     /L [/Lab << /WhitePoint [0.9505 1 1.089] >>] \
                     /X [/Indexed /DeviceRGB 2 <FF0000 00FF00 0000FF>] \
                     /T [/Separation /Non /DeviceRGB 8 0 R] /P [/ICCBased 9 0 R] \
                     /R [/ICCBased 7 0 R] >> \
                     /ExtGState << /OP << /OP true /op true /OPM 1 >> >>"
        .to_string();
    pdf.objects = vec![
        K_FN.as_bytes().to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0.5 mul exch 0.3 mul exch 0 0 }",
        ),
        stream("/N 3", SRGB),
        stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [3] /BitsPerSample 8",
            &[0, 255, 40, 128, 0, 200, 255, 10, 0],
        ),
        stream("/N 4", PSO),
    ];
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let options = means(150);
    let once = |doc: &ifpdf_model::Document| {
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(doc, &page, &options).expect("Ok");
        (hash(&rendered), rendered.spent)
    };
    let one = once(&doc);
    assert_eq!(one, once(&doc), "two renders");
    assert!(
        one.1.color.links > 0 && one.1.color.function_ops > 0,
        "{:?}",
        one.1.color
    );
    let all: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4).map(|_| scope.spawn(|| once(&doc))).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(all.iter().all(|x| *x == one), "{all:?} against {one:?}");
}

/// gs fits the page to the format of its table if f32((Pw − mw)² + (Ph − mh)²) ≤ f32(0.001), and
/// shifts the content to the centre of the format; the engine by ISO 32000-1 (Table 30, §14.11.2)
/// does not: the raster from the MediaBox, the content in place, an entry `pdf.by_standard` with
/// the format. The cases — the boundaries of measurement e20 (§24.6): 0.01 pt from A4 in width and
/// 595.02 × 842.02 (d = 0.0008) — in the rule; 0.04 pt and 595.02 × 842.025 (d = 0.001025),
/// landscape near A4 — outside. Relation: the render of a page in the rule equals the render of the
/// same page wider by 0.04 pt (outside the rule) where the rasters are of one size — there is no
/// fitting. The left edge of the rectangle 10.0824 pt — 42.01 px at 300 ppi: the gs shift (595 −
/// 595.01)/2 pt = −0.0208 px would paint column 41.
///
#[test]
fn gs_page_format_is_recognized_not_applied() {
    let content = "0 0 0 1 k 10.0824 20.004 30 20 re f";
    let format = |media: &str, ppi: u32| {
        let pdf = Pdf::new(media, content);
        let bytes = pdf.bytes();
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let read = ifpdf_render::geometry(&page, &Options::new(ppi)).unwrap();
        (read.value, read.warnings)
    };
    for (media, name) in [
        ("0 0 595.01 842", Some("a4")),
        ("0 0 594.99 841.99", Some("a4")),
        ("0 0 595.02 842.02", Some("a4")),
        ("0 0 612.03 792", Some("letter")),
        ("0 0 595.04 842", None),
        ("0 0 595.02 842.025", None),
        ("0 0 842.01 595", None),
        ("0 0 595 842", None),
    ] {
        let (geometry, warnings) = format(media, 300);
        assert_eq!(geometry.gs_media.map(|m| m.name), name, "{media}");
        let said: Vec<_> = warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .collect();
        assert_eq!(said.len(), usize::from(name.is_some()), "{media}: {said:?}");
        if let Some(name) = name {
            assert!(said[0].text.contains("§14.11.2"), "{}", said[0].text);
            assert!(said[0].text.contains(name), "{}", said[0].text);
        }
    }
    // The raster — from the MediaBox: at 600 ppi 595.02 × 841.98 — 4959 × 7016 (the A4 format would
    // be 4958 × 7017, §24.6 e20).
    let (geometry, _) = format("0 0 595.02 841.98", 600);
    assert_eq!((geometry.width, geometry.height), (4959, 7016));
    // The content in place: at 300 ppi for 595.01 × 842 and 595.04 × 842 the raster is 2479 × 3508.
    let near = run(&Pdf::new("0 0 595.01 842", content), &Options::new(300)).unwrap();
    let off = run(&Pdf::new("0 0 595.04 842", content), &Options::new(300)).unwrap();
    assert_eq!(hash(&near), hash(&off));
    // The first painted column — 42; the content shifted as gs would shift it — 41: the check above
    // catches the shift.
    let first = |r: &Rendered| {
        let width = r.plates.width as usize;
        painted_plane(r, 3)
            .iter()
            .enumerate()
            .filter(|&(_, &p)| p)
            .map(|(i, _)| i % width)
            .min()
    };
    assert_eq!(first(&near), Some(42));
    let shifted = format!("1 0 0 1 -0.005 0 cm {content}");
    let moved = run(&Pdf::new("0 0 595.01 842", &shifted), &Options::new(300)).unwrap();
    assert_eq!(first(&moved), Some(41));
    assert_ne!(hash(&moved), hash(&near));
    assert!(
        near.warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard" && w.text.contains("a4"))
    );
    assert!(!off.warnings.iter().any(|w| w.code == "pdf.by_standard"));
}

//
//
fn means(ppi: u32) -> Options {
    let mut options = Options::new(ppi);
    options.unavailable = common::names_means();
    options
}

/// A tint function that faults in evaluation: on a target that converts through the alternate
/// (the process RGB), gs paints nothing of the fill, image or `sh`; the engine leaves the object
/// out whole at its first faulting sample, with one `pdf.gs_repair` note and one `colour` record,
/// never refusing. The stop variant (`Document::open_gs_reading_stop`): the fill refuses with
/// `GS_STOP` (gs exits 1), the image and the `sh` as by default (gs exits 0). A magenta square
/// lies under each object, yellow is set before it: where the object is left out, its probes show
/// the magenta of the square outside the object.
///
#[test]
fn tint_error() {
    let fault = "{ 0 div 0 0 0 }";
    let half = "{ dup 0.5 gt { 0 div } if 0 0 0 }";
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /B /BitsPerComponent 8",
        b"\xff\x80\x40\xff",
    );
    let shading = "/Shading << /S << /ShadingType 2 /ColorSpace /B /Coords [10 0 30 0] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>";
    // Pages: name, function, the object's content, extra resources, the image, the probes (pixels
    // at 72 ppi on the 40 × 40 pt page; for `fn_half_image` each quadrant, the lower left one of
    // the sample 0x40, which does not fault).
    let quadrants = vec![(15, 15), (25, 15), (15, 25), (25, 25)];
    let pages = [
        (
            "fn_err_fill",
            fault,
            "/B cs 1 scn 10 10 20 20 re f",
            "",
            false,
            vec![(20, 20)],
        ),
        (
            "fn_err_sh",
            fault,
            "q 10 10 20 20 re W n /S sh Q",
            shading,
            false,
            vec![(20, 20)],
        ),
        (
            "fn_half_image",
            half,
            "q 20 0 0 20 10 10 cm /Im Do Q",
            "/XObject << /Im 6 0 R >>",
            true,
            quadrants,
        ),
    ];
    let mut options = Options::new(72);
    options.profiles = ifpdf_render::Profiles::new(
        std::sync::Arc::from(GREY),
        std::sync::Arc::from(SRGB),
        std::sync::Arc::from(ISOCOATED),
        std::sync::Arc::from(SRGB),
    );
    options.process = ifpdf_render::Process::Rgb;
    for (name, function, object, resources, with_image, probes) in pages {
        let mut pdf = Pdf::new(
            "0 0 40 40",
            &format!("0 1 0 0 k 5 5 30 30 re f 0 0 1 0 k {object}"),
        );
        pdf.resources =
            format!("/ColorSpace << /B [/Separation /Bad /DeviceCMYK 5 0 R] >> {resources}");
        pdf.objects.push(stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            function.as_bytes(),
        ));
        if with_image {
            pdf.objects.push(image.clone());
        }
        let bytes = pdf.bytes();
        let rendered = run(&pdf, &options).unwrap_or_else(|e| panic!("{name}: {e}"));
        let width = rendered.plates.width as usize;
        let at = |x: usize, y: usize| -> Vec<u16> {
            rendered
                .plates
                .planes
                .iter()
                .map(|plane| samples(&plane.samples)[y * width + x])
                .collect()
        };
        // The magenta square outside the object, and the paper.
        let (magenta, paper) = (at(7, 33), at(2, 2));
        assert_ne!(magenta, paper, "{name}");
        for (x, y) in probes {
            assert_eq!(at(x, y), magenta, "{name}: ({x}, {y})");
        }
        let notes: Vec<_> = rendered
            .warnings
            .iter()
            .chain(&rendered.repairs)
            .filter(|w| w.code == "pdf.gs_repair")
            .collect();
        assert_eq!(notes.len(), 1, "{name}: {notes:#?}");
        let [record] = &rendered.omitted.list[..] else {
            panic!("{name}: {:#?}", rendered.omitted);
        };
        assert_eq!(
            (record.reason, record.whole, record.code, &record.text),
            ("colour", true, "pdf.gs_repair", &notes[0].text),
            "{name}"
        );
        // The stop variant: the fill refuses with `GS_STOP`, the image and the `sh` as by default.
        let doc = ifpdf_model::Document::open_gs_reading_stop(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
            ifpdf_model::Repair::off(),
        )
        .expect("the file opens");
        let page = doc.page(1).expect("page 1").expect("page");
        let stopped = render(&doc, &page, &options);
        if name == "fn_err_fill" {
            let error = stopped
                .map(|_| ())
                .expect_err("the fill refuses under the stop variant");
            assert!(error.to_string().contains(ifpdf_model::GS_STOP), "{error}");
        } else {
            let stopped = stopped.unwrap_or_else(|e| panic!("{name}, stop: {e}"));
            assert_eq!(hash(&stopped), hash(&rendered), "{name}, stop");
            assert_eq!(stopped.omitted, rendered.omitted, "{name}, stop");
        }
    }
}

/// On the `Rgb` target a fill in an NChannel DeviceN whose `/Colorants` Separation has a tint
/// function that parses but fails at every tint (the `evaluate_mix` refusal): the page is drawn,
/// the fill left out with one `colour` record (no test or measurement shows the draft's drawing
/// equal to gs).
#[test]
fn nchannel_mix_fault_leaves_the_fill_out() {
    let mut pdf = Pdf::new("0 0 20 20", "/N cs 1 scn 2 2 16 16 re f");
    pdf.resources = "/ColorSpace << /N [/DeviceN [/SpotA] /DeviceCMYK 5 0 R << /Subtype \
                     /NChannel /Colorants << /SpotA [/Separation /SpotA /DeviceCMYK 6 0 R] >> \
                     >>] >>"
        .into();
    let good = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let failing = b"<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Length 15 >>\nstream\n{ 0 div 0 0 0 }\nendstream";
    pdf.objects = vec![good.to_vec(), failing.to_vec()];
    let mut options = Options::new(72);
    options.profiles = ifpdf_render::Profiles::new(
        std::sync::Arc::from(GREY),
        std::sync::Arc::from(SRGB),
        std::sync::Arc::from(ISOCOATED),
        std::sync::Arc::from(SRGB),
    );
    options.process = ifpdf_render::Process::Rgb;
    let rendered = run(&pdf, &options).expect("the page is drawn");
    let records: Vec<_> = rendered.omitted.list.iter().collect();
    assert_eq!(records.len(), 1, "{records:#?}");
    assert_eq!(records[0].reason, "colour", "{records:#?}");
    let blank = run(&Pdf::new("0 0 20 20", ""), &options).unwrap();
    assert_eq!(hash(&rendered), hash(&blank));
}
