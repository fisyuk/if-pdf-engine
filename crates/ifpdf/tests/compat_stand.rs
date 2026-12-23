//! The module of the compatibility stand: the sample selection, the output headers, the
//! drawing mark. The headers are built here by the format description and read back by the
//! module.

mod common;

#[path = "../examples/compat_stand/check.rs"]
mod check;

#[path = "../examples/compat_stand/k4.rs"]
mod k4;

use check::{
    DETAIL_MAX, GS_SPOTS, K11, Kind, Out, ROT_AUTO, ROT_INPUT, SPOTS, Set, Sheet, cov, detail,
    device_kind, drawing, error_line, frames, not_ready_causes, outcome, render_gap, rotation,
    select, spots_over_ten,
};

fn list(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| (*s).to_owned()).collect()
}

/// Selection by name — before thinning; the step is every 10th from the first by path bytes.
#[test]
fn selection() {
    let all = list(&["MAP.tsv", "x/b2-01.pdf", "y/A.PDF", "y/b2-01.pdf.bak"]);
    assert_eq!(select(Set::Web, &all, 1), list(&["x/b2-01.pdf", "y/A.PDF"]));
    assert_eq!(select(Set::Prod, &all, 1), list(&["x/b2-01.pdf"]));
    let names: Vec<String> = (0..25).rev().map(|i| format!("f{i:02}.pdf")).collect();
    let mut noisy = names.clone();
    noisy.extend(list(&["a.txt", "b.pdf.bak", "c/d.tsv"]));
    assert_eq!(
        select(Set::Web, &noisy, 10),
        list(&["f00.pdf", "f10.pdf", "f20.pdf"])
    );
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn jpeg(w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xDB, 0, 3, 0];
    b.extend([0xFF, 0xC0, 0, 11, 8]);
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend([1, 1, 0x11, 0, 0xFF, 0xD9]);
    b
}

/// A `MM` TIFF of IFDs with tags 256 (SHORT), 257 (LONG), one per frame.
fn tiff(sizes: &[(u16, u32)]) -> Vec<u8> {
    let mut b = b"MM\0*".to_vec();
    b.extend(8u32.to_be_bytes());
    for (k, (w, h)) in sizes.iter().enumerate() {
        b.extend(2u16.to_be_bytes());
        b.extend([1, 0, 0, 3, 0, 0, 0, 1]);
        b.extend(w.to_be_bytes());
        b.extend([0, 0]);
        b.extend([1, 1, 0, 4, 0, 0, 0, 1]);
        b.extend(h.to_be_bytes());
        let next = if k + 1 < sizes.len() {
            b.len() as u32 + 4
        } else {
            0
        };
        b.extend(next.to_be_bytes());
    }
    b
}

fn pam(w: usize, h: usize) -> Vec<u8> {
    let mut b = format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n")
        .into_bytes();
    b.extend(vec![0u8; w * h * 4]);
    b
}

fn psd(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"8BPS\0\x01\0\0\0\0\0\0\0\x04".to_vec();
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend([0, 8, 0, 4]);
    b
}

#[test]
fn headers() {
    assert_eq!(frames(Kind::Png, &png(300, 7)), Some(vec![(300, 7)]));
    assert_eq!(frames(Kind::Jpeg, &jpeg(513, 2)), Some(vec![(513, 2)]));
    assert_eq!(
        frames(Kind::Tiff, &tiff(&[(72, 36), (144, 70_000)])),
        Some(vec![(72, 36), (144, 70_000)])
    );
    // `tiff64nc`: 16 bit per channel, W × H — the same tags.
    assert_eq!(device_kind("tiff64nc"), Some(("tif", Kind::Tiff)));
    let mut b16 = b"II*\0".to_vec();
    b16.extend(8u32.to_le_bytes());
    b16.extend(3u16.to_le_bytes());
    for (tag, typ, value) in [(256u16, 4u16, 4099u32), (257, 4, 65_537), (258, 3, 16)] {
        b16.extend(tag.to_le_bytes());
        b16.extend(typ.to_le_bytes());
        b16.extend(1u32.to_le_bytes());
        b16.extend(value.to_le_bytes());
    }
    b16.extend(0u32.to_le_bytes());
    assert_eq!(frames(Kind::Tiff, &b16), Some(vec![(4099, 65_537)]));
    // BigTIFF (signature 43; our `tiffsep` at 60, 008 × 60): 8-byte offsets, an IFD entry is
    // 20 bytes, W is LONG8 (type 16), H is LONG.
    let mut big = b"II".to_vec();
    for x in [43u16, 8, 0] {
        big.extend(x.to_le_bytes());
    }
    big.extend(16u64.to_le_bytes());
    big.extend(2u64.to_le_bytes());
    for (tag, typ, value) in [(256u16, 16u16, 60_008u64), (257, 4, 70_000)] {
        big.extend(tag.to_le_bytes());
        big.extend(typ.to_le_bytes());
        big.extend(1u64.to_le_bytes());
        big.extend(value.to_le_bytes());
    }
    big.extend(0u64.to_le_bytes());
    assert_eq!(frames(Kind::Tiff, &big), Some(vec![(60_008, 70_000)]));
    big[4] = 4;
    assert_eq!(
        frames(Kind::Tiff, &big),
        None,
        "BigTIFF with an offset that is not 8 bytes"
    );
    let mut two = pam(3, 2);
    two.extend(pam(5, 1));
    assert_eq!(frames(Kind::Pam, &two), Some(vec![(3, 2), (5, 1)]));
    assert_eq!(frames(Kind::Psd, &psd(640, 480)), Some(vec![(640, 480)]));
    // Unreadable output — 'unreadable', without a panic.
    for kind in [
        Kind::Png,
        Kind::Jpeg,
        Kind::Tiff,
        Kind::Pam,
        Kind::Psd,
        Kind::Pbm,
    ] {
        assert_eq!(frames(kind, b"junk"), None, "{kind:?}");
        assert_eq!(frames(kind, &two[..20]), None, "{kind:?}");
    }
}

/// Only `q`, `Q`, `cm` — not drawing (measurement G).
#[test]
fn drawing_flag() {
    let pdf = common::pdf(&["q 0.1 0 0 0.1 0 0 cm Q", "0 0 m 1 1 l S"]);
    assert_eq!(drawing(&pdf), Some(vec![false, true]));
    assert_eq!(drawing(b"%PDF-1.7 junk"), None);
}

/// The `tiffsep` output of page `page` (`o<page>.tif`): the page file, four process
/// plates and spot ink plates `S<k>` for `k` of `spots`; the frame of each is `size`.
fn sep(page: u32, spots: std::ops::Range<usize>, size: (u32, u32)) -> Vec<Out> {
    let mut v: Vec<String> = vec![format!("o{page}.tif")];
    for ink in ["Cyan", "Magenta", "Yellow", "Black"] {
        v.push(format!("o{page}({ink}).tif"));
    }
    v.extend(spots.map(|k| format!("o{page}(S{k}).tif")));
    v.into_iter().map(|n| (n, Some(vec![size]))).collect()
}

/// 'Spot inks over 10': gs gives exactly 10 spot ink plates on a page, we give all; the extra at
/// ours is only the spot ink plates of such a page, the common files are equal by frames and W × H.
/// Every violation of the condition is not this class.
#[test]
fn spots_over_ten_class() {
    let a = (72, 36);
    let gs = sep(1, 0..GS_SPOTS, a);
    let ours = sep(1, 0..GS_SPOTS + 3, a);
    assert!(spots_over_ten(&gs, &ours));
    // Two pages, gs hit the limit on both.
    let two = |n: usize| [sep(1, 0..n, a), sep(2, 0..n, a)].concat();
    assert!(spots_over_ten(&two(GS_SPOTS), &two(GS_SPOTS + 1)));
    // No extra files — not this class.
    assert!(!spots_over_ten(&gs, &gs));
    // gs has fewer than 10 spot inks on the page — gs did not hit the limit.
    let nine = sep(1, 0..GS_SPOTS - 1, a);
    assert!(!spots_over_ten(&nine, &sep(1, 0..GS_SPOTS, a)));
    // gs did not hit the limit on the second page, the extra plate is on it.
    let gs2 = [sep(1, 0..GS_SPOTS, a), sep(2, 0..3, a)].concat();
    let ours2 = [sep(1, 0..GS_SPOTS, a), sep(2, 0..4, a)].concat();
    assert!(!spots_over_ten(&gs2, &ours2));
    // The extra file is not a plate (a page beyond gs).
    let mut page = gs.clone();
    page.push(("o2.tif".to_owned(), Some(vec![a])));
    assert!(!spots_over_ten(&gs, &page));
    // The extra file is a process plate.
    let no_black: Vec<Out> = gs
        .iter()
        .filter(|f| f.0 != "o1(Black).tif")
        .cloned()
        .collect();
    assert!(!spots_over_ten(&no_black, &gs));
    // A common file of another size.
    let mut big = ours.clone();
    big[0].1 = Some(vec![(144, 72)]);
    assert!(!spots_over_ten(&gs, &big));
    // We have no gs plate — the gs names are not a subset of ours.
    let lost: Vec<Out> = ours
        .iter()
        .filter(|f| f.0 != "o1(S0).tif")
        .cloned()
        .collect();
    assert!(!spots_over_ten(&gs, &lost));
}

/// The K11 column 'render not ready / limit': only our code 1 with `render.not_ready` or
/// `pdf.limit` at a gs output and a code outside the column 'Expectation'; any other code 1
/// stays 'red', a code from the column is (b).
#[test]
fn render_gap_class() {
    let none: &[&str] = &[];
    assert_eq!(
        render_gap(true, Some(1), "render.not_ready", none),
        Some("render.not_ready")
    );
    assert_eq!(
        render_gap(true, Some(1), "pdf.limit", none),
        Some("pdf.limit")
    );
    // Another code 1 at a gs output — 'red', not a column.
    assert_eq!(render_gap(true, Some(1), "pdf.malformed", none), None);
    assert_eq!(render_gap(true, Some(1), "render.limit", none), None);
    assert_eq!(render_gap(true, Some(1), "", none), None);
    // A code from the column is outcome (b).
    assert_eq!(
        render_gap(true, Some(1), "render.not_ready", &["render.not_ready"]),
        None
    );
    // gs gave no output — outcome (v); our code 0 or a crash — not a refusal.
    assert_eq!(render_gap(false, Some(1), "render.not_ready", none), None);
    assert_eq!(render_gap(true, Some(0), "render.not_ready", none), None);
    assert_eq!(render_gap(true, None, "pdf.limit", none), None);
}

/// Outcome of a caller pair in K11: a crash and our code 1 without `Error:` — red also when gs gave
/// no output; otherwise without a gs output — (v). At a gs output code 1 is (b) only with a code of
/// the 'Expectation' column, `render.not_ready` outside the column — the column, any other code —
/// red; code 0 is (a), with 'spot inks over 10' — their column, with another divergence — red.
///
#[test]
fn k11_outcome() {
    let col: &[&str] = &["switch.unsupported"];
    let none: &[&str] = &[];
    for gave in [false, true] {
        assert_eq!(outcome(gave, None, false, "", none, None), K11::Red);
        assert_eq!(outcome(gave, Some(1), false, "", col, None), K11::Red);
    }
    assert_eq!(outcome(false, Some(0), false, "", none, None), K11::GsNone);
    assert_eq!(
        outcome(false, Some(1), false, "pdf.malformed", none, None),
        K11::GsNone
    );
    assert_eq!(outcome(false, None, true, "", none, None), K11::GsNone);
    assert_eq!(outcome(true, Some(0), false, "", none, None), K11::Same);
    assert_eq!(
        outcome(true, Some(0), false, "", none, Some(SPOTS)),
        K11::Spots
    );
    assert_eq!(
        outcome(true, Some(0), false, "", none, Some("размер")),
        K11::Red
    );
    assert_eq!(
        outcome(true, Some(1), false, "switch.unsupported", col, None),
        K11::Refused
    );
    assert_eq!(
        outcome(true, Some(1), false, "switch.unsupported", none, None),
        K11::Red
    );
    assert_eq!(
        outcome(true, Some(1), false, "render.not_ready", none, None),
        K11::Gap("render.not_ready")
    );
    assert_eq!(outcome(true, None, true, "", none, None), K11::Red);
    // A reader refusal on the input and the gs rotation — their own columns at a gs output;
    // without a gs output — (v), in the column — (b).
    assert_eq!(
        outcome(true, Some(1), false, "pdf.unsupported", none, None),
        K11::Reader("pdf.unsupported")
    );
    assert_eq!(
        outcome(false, Some(1), false, "pdf.unsupported", none, None),
        K11::GsNone
    );
    assert_eq!(
        outcome(
            true,
            Some(1),
            false,
            "pdf.unsupported",
            &["pdf.unsupported"],
            None
        ),
        K11::Refused
    );
    assert_eq!(
        outcome(true, Some(1), false, "pdf.malformed", none, None),
        K11::Red
    );
    for (class, graph) in [(ROT_AUTO, K11::Rotation), (ROT_INPUT, K11::RotateInput)] {
        assert_eq!(outcome(true, Some(0), false, "", none, Some(class)), graph);
    }
    assert_eq!(
        outcome(true, Some(0), false, "", none, Some("боксы")),
        K11::Red
    );
}

fn sheet(size: [f64; 2], trim: [f64; 4], rotate: u16) -> Sheet {
    let media = [0.0, 0.0, size[0], size[1]];
    Sheet {
        boxes: [media, media, media, trim, media],
        rotate,
        unit: 1.0,
    }
}

/// The `pdfwrite` rotation class: a different `/Rotate` with equal boxes is a gs heuristic, only
/// without `-dAutoRotatePages`; the boxes of gs are rotated by the `/Rotate` of the input — gs has
/// `/Rotate` 0 (with the key) or any (without the key).
///
#[test]
fn rotation_class() {
    let one = |s: &Sheet| vec![s.clone()];
    let page = sheet([200.0, 300.0], [10.0, 20.0, 190.0, 260.0], 0);
    let turned_in = sheet([200.0, 300.0], [10.0, 20.0, 190.0, 260.0], 90);
    // The same boxes in gs after moving a rotation of 90 into the page: W and H swapped.
    let turned_gs = |r| sheet([300.0, 200.0], [40.0, 10.0, 280.0, 190.0], r);
    let auto = Sheet {
        rotate: 90,
        ..page.clone()
    };
    assert_eq!(rotation(&one(&page), &one(&page), false), None);
    assert_eq!(rotation(&one(&page), &one(&auto), false), Some(ROT_AUTO));
    assert_eq!(rotation(&one(&page), &one(&auto), true), None);
    // Our `/Rotate` is not 0 with equal boxes — our error, not a class.
    assert_eq!(rotation(&one(&auto), &one(&page), false), None);
    for explicit in [false, true] {
        assert_eq!(
            rotation(&one(&turned_in), &[turned_gs(0)], explicit),
            Some(ROT_INPUT)
        );
    }
    assert_eq!(
        rotation(&one(&turned_in), &[turned_gs(270)], false),
        Some(ROT_INPUT)
    );
    assert_eq!(rotation(&one(&turned_in), &[turned_gs(270)], true), None);
    assert_eq!(
        rotation(
            &[page.clone(), turned_in.clone()],
            &[auto.clone(), turned_gs(0)],
            false
        ),
        Some(ROT_INPUT)
    );
    // Other boxes — not a rotation; a different number of pages — not a rotation.
    let trim = sheet([200.0, 300.0], [0.0, 0.0, 200.0, 300.0], 0);
    assert_eq!(rotation(&one(&page), &one(&trim), false), None);
    assert_eq!(
        rotation(&one(&turned_in), &[turned_gs(0), trim], false),
        None
    );
    let unit = Sheet { unit: 2.0, ..auto };
    assert_eq!(rotation(&[page], &[unit], false), None);
}

/// The `render.not_ready` features by the `Error:` line of our stderr: groups via `; `,
/// features via `, `, kinds in brackets (also with brackets inside) are skipped, the draft words
/// at the end are not a group.
#[test]
fn not_ready_causes_parse() {
    let causes = |s: &str| {
        not_ready_causes(s).map(|v| {
            v.into_iter()
                .map(|(_, name)| name)
                .filter(|name| !name.starts_with('('))
                .fold(Vec::<String>::new(), |mut a, n| {
                    if !a.contains(&n) {
                        a.push(n);
                    }
                    a
                })
                .join(" ")
        })
    };
    let draft = ifpdf_render::DRAFT_HINT;
    let one = format!(
        "Error: render.not_ready: /x/a b.pdf: page 1: not supported yet: annotation_synth{draft}\n"
    );
    assert_eq!(causes(&one).as_deref(), Some("annotation_synth"));
    let kinds = format!(
        "Warning: w: x\nError: render.not_ready: /x/a.pdf: page 2: \
        not supported yet: transfer; not repaired: (изображение: DCT: поток (1) не разжат; ещё); \
        font not drawn: text_unembedded (шрифт вне карты /ZapfDingbats){draft}"
    );
    assert_eq!(causes(&kinds).as_deref(), Some("transfer text_unembedded"));
    // Without the place of the input and page (`Display` of the render error).
    let bare = format!("Error: render.not_ready: not supported yet: transfer{draft}");
    assert_eq!(causes(&bare).as_deref(), Some("transfer"));
    // No render refusal line, an unclosed bracket, a feature not from `[a-z0-9_]`, a group with
    // neither features nor kinds.
    assert_eq!(causes("Error: pdf.limit: x"), None);
    assert_eq!(
        causes("Error: render.not_ready: not supported yet: transfer (вид"),
        None
    );
    assert_eq!(
        causes("Error: render.not_ready: not supported yet: Перенос"),
        None
    );
    assert_eq!(
        causes("Error: render.not_ready: not supported yet: ; not repaired: (x)"),
        None
    );
}

//
//
//
#[test]
fn not_ready_pairs() {
    let pairs = |s: &str| not_ready_causes(s).expect("parse");
    let line = "Error: render.not_ready: <in>: page 3: R5+: transfer; Ilya: gs_repair (…); \
        R10 (S1-20, шаг 5): x; not supported yet: tiling pattern: shading_2 (LW: 1); \
        not repaired: (a (b); c)";
    let want = [
        ("R5+", "transfer"),
        ("Ilya", "gs_repair"),
        ("R10 (S1-20, шаг 5)", "x"),
        ("not supported yet: tiling pattern", "shading_2"),
        ("not repaired", "(a (b); c)"),
    ];
    let want: Vec<(String, String)> = want
        .iter()
        .map(|(t, n)| ((*t).to_owned(), (*n).to_owned()))
        .collect();
    assert_eq!(pairs(line), want);
}

/// The `error` record and `detail`: the input path is replaced, the place removed, Cyrillic
/// longer than 200 bytes is cut at a character boundary without a panic.
#[test]
fn error_detail() {
    let input = "/корпус/web/файл.pdf";
    let long = "щ".repeat(150);
    let stderr = format!("Warning: x\nError: pdf.limit: {input}: page 12: {long} {input}\n");
    let error = error_line(&stderr, input).expect("row");
    assert!(!error.contains(input) && error.contains("<in>"), "{error}");
    let d = detail(&error);
    assert!(
        d.len() <= DETAIL_MAX && d.len() >= DETAIL_MAX - 1,
        "{}",
        d.len()
    );
    assert!(d.starts_with('щ'), "{d}");
    assert_eq!(detail("Error: pdf.limit: <in>: глубина 65"), "глубина 65");
    assert_eq!(detail("Error: pdf.limit: глубина 65"), "глубина 65");
    // Both forms of the place in `REC` 2 records give one cause (P6b, the column 'reader refusal').
    assert_eq!(
        detail("Error: pdf.unsupported: <in>: page 1: внешний поток"),
        detail("Error: pdf.unsupported: <in>: стр. 1: внешний поток")
    );
    assert_eq!(error_line("Warning: x", input), None);
}

/// `cov` of a `%8.5f` line — as integers in units of 10⁻⁵ without `f64`.
#[test]
fn cov_parse() {
    let out = " 0.00007  0.12351  0.00000 99.99999 CMYK OK\nPage 2\n";
    assert_eq!(cov(out), vec![[7, 12_351, 0, 9_999_999]]);
    assert_eq!(cov("1.5 2 3 4 CMYK OK"), Vec::<[i64; 4]>::new());
}

/// The number of non-zero, the sums and `z` per channel on 2 × 2 planes: `z` is the pixels where
/// one side has 0 and the other 1, in any order of the sides.
#[test]
fn k4_stats_z() {
    let a = [0, 1, 255, 7, 1, 0, 0, 7, 0, 0, 1, 0, 2, 1, 0, 0];
    let b = [1, 1, 255, 0, 0, 0, 0, 7, 0, 1, 0, 0, 2, 0, 0, 1];
    assert_eq!(k4::stats(&a), ([2, 2, 2, 2], [3, 2, 256, 14]));
    assert_eq!(k4::stats(&b), ([2, 2, 1, 2], [3, 2, 255, 8]));
    assert_eq!(k4::zero_one(&a, &b), [2, 2, 1, 1]);
    assert_eq!(k4::zero_one(&b, &a), [2, 2, 1, 1]);
}

fn k4_side(w: u32, h: u32, nonzero: u64, sum: u64) -> k4::Side {
    k4::Side {
        w,
        h,
        stats: Some(([nonzero, 0, 0, 0], [sum, 0, 0, 0])),
    }
}

/// K4 tolerance on a 10 × 10 page, k = 0: `inkcov` with Δ = 1 pixel of 100 passes only with `z` =
/// 1; `ink_cov` with Δ = 1/255 of the tone of one pixel — only with 1/255; 'size', 'large', the
/// formula check on ours and on gs.
#[test]
fn k4_tolerance() {
    use k4::{Dev, Page, page};
    let cls = [[0u64; 3]; 4];
    let (gs, ours) = (k4_side(10, 10, 10, 10), k4_side(10, 10, 11, 11));
    // 10/100 = 0,10000; 11/100 = 0,11000.
    let (gc, oc) = ([10_000, 0, 0, 0], [11_000, 0, 0, 0]);
    let share = |z: u64| {
        page(
            Dev::Share,
            &gs,
            &ours,
            gc,
            oc,
            Some(&cls),
            Some(&[z, 0, 0, 0]),
        )
    };
    assert_eq!(share(1), Page::Within { slack: true });
    assert_eq!(share(0), Page::Outside);
    // 255 · 100 / (100 · 255) = 1,00000; 256 · 100 / 25 500 = 1,00392.
    let (gs, ours) = (k4_side(10, 10, 1, 255), k4_side(10, 10, 2, 256));
    let (gc, oc) = ([100_000, 0, 0, 0], [100_392, 0, 0, 0]);
    let z = [0u64; 4];
    let tone = |o: &k4::Side, oc| page(Dev::Tone, &gs, o, gc, oc, Some(&cls), Some(&z));
    assert_eq!(tone(&ours, oc), Page::Within { slack: true });
    // 12 750 · 100 / 25 500 = 50,00000.
    assert_eq!(
        tone(&k4_side(10, 10, 50, 12_750), [5_000_000, 0, 0, 0]),
        Page::Outside
    );
    assert_eq!(tone(&ours, [100_394, 0, 0, 0]), Page::OurFormula);
    assert_eq!(
        page(
            Dev::Tone,
            &gs,
            &ours,
            [100_002, 0, 0, 0],
            oc,
            Some(&cls),
            Some(&z)
        ),
        Page::GsFormula
    );
    assert_eq!(tone(&k4_side(10, 11, 2, 256), oc), Page::Size);
    let big = k4::Side {
        w: 10_000,
        h: 5_001,
        stats: None,
    };
    assert_eq!(page(Dev::Tone, &big, &big, gc, oc, None, None), Page::Big);
}

/// The 'pages' file: a side has not as many device lines as frames, or the sides have a
/// different number of pages — on 2 and 3 frames.
#[test]
fn k4_pages() {
    assert!(!k4::pages_differ(2, 2, 2, 2));
    assert!(!k4::pages_differ(3, 3, 3, 3));
    assert!(k4::pages_differ(3, 3, 2, 3));
    assert!(k4::pages_differ(3, 3, 3, 2));
    assert!(k4::pages_differ(2, 3, 2, 3));
}
