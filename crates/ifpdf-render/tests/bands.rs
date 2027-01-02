//! Painting by bands (device II) — the limits for all bands.

mod common;

use std::sync::Arc;

use common::*;
use ifpdf_render::{Bits, Error, KeptDocument, Options};

/// The compositor stacks of all bands live through the whole pass, and the compositor memory
/// budget is for all bands (the sum of peaks), not for each: a page whose buffer does not fit the
/// limit is refused with `memory` by bands as well, although the buffer of each band fits.
///
#[test]
fn compose_memory_is_for_all_bands() {
    let mut pdf = Pdf::new("0 0 200 200", "/G gs 0 0 1 0 k 10 10 180 180 re f");
    pdf.resources = "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into();
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    // Plates of 200 × 200 × 4 = 160,000 bytes are within the limit 180,000; the compositor page
    // buffer 200 × 200 × (4 + 1) = 200,000 is not; bands of 8 rows — 8,000 per band (the rollback
    // of the sum of peaks — the bands draw, the test fails).
    for (memory, fits) in [(180_000, false), (1 << 20, true)] {
        let mut options = Options::new(72);
        options.limits.memory = memory;
        let one = ifpdf_render::render(&doc, &page, &options);
        assert_eq!(
            one.is_ok(),
            fits,
            "one band, memory {memory}: {:?}",
            one.err()
        );
        for threads in [1, 4] {
            let mut banded = options.clone();
            banded.band_rows = 8;
            banded.threads = threads;
            match ifpdf_render::render(&doc, &page, &banded) {
                Ok(_) => assert!(fits, "bands, threads {threads}: draws beyond memory"),
                Err(Error::Limit {
                    what: "memory",
                    limit,
                    ..
                }) => {
                    assert!(!fits, "bands, threads {threads}: refusal at the limit");
                    assert_eq!(limit, memory);
                }
                Err(e) => panic!("bands, threads {threads}: {e:?}"),
            }
        }
    }
}

/// R4 'first event flags': the mark of the base buffer (the first event is painting) is decided by
/// the page — phase A, not by a band. The mark is in the top rows, an isolated group (`Normal`, no
/// spot colourants, with a mask and without — the compositor fast path §19.7) below, twice, between
/// them a fill under the second group: a band without the mark rows would itself decide 'the first
/// event is a group' and composite the second group over the fill by the slow path (the rollback:
/// `Recorder::first_event` does not write the command — the test fails).
#[test]
fn first_event_is_decided_by_page() {
    let group = "/A gs 0.2 0.7 0.1 0.05 k 0 0 100 60 re f /B gs 0.6 0.1 0.3 0.2 k 10 20 80 70 re f";
    let mask = "0.8 g 0 0 100 50 re f 0.3 g 0 50 100 40 re f";
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        for masked in [false, true] {
            let mut pdf = Pdf::new(
                "0 0 100 100",
                &format!(
                    "0 0 0 1 k 0 96 100 4 re f q /{x} gs /G Do Q \
                     0.1 0.25 0.35 0.4 k 0 0 100 90 re f q /{x} gs /G Do Q",
                    x = if masked { "M" } else { "N" }
                ),
            );
            pdf.resources = "/ExtGState << /N << /ca 0.6 >> /M << /ca 0.6 /SMask << /S \
                             /Luminosity /G 6 0 R >> >> >> /XObject << /G 5 0 R >>"
                .into();
            pdf.objects = vec![
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /I true >> /Resources << /ExtGState << /A << /ca 0.45 >> \
                     /B << /ca 0.7 >> >> >>",
                    group.as_bytes(),
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /CS /DeviceGray >>",
                    mask.as_bytes(),
                ),
            ];
            let doc = open(&pdf.bytes());
            let page = doc.page(1).expect("page 1").expect("page");
            let mut options = Options::new(72);
            options.bits = bits;
            let one = ifpdf_render::render(&doc, &page, &options).expect("one band");
            for threads in [1, 4] {
                for rows in [1, 3, 8] {
                    let mut banded = options.clone();
                    banded.band_rows = rows;
                    banded.threads = threads;
                    let got = ifpdf_render::render(&doc, &page, &banded).expect("bands");
                    assert!(
                        got.plates == one.plates && got.spent.pixels == one.spent.pixels,
                        "{bits:?}, mask {masked}, bands of {rows}, threads {threads}: plates or pixels ≠ one band"
                    );
                }
            }
        }
    }
}

/// A refusal by the limit A (`function_ops`) in the middle of a page with transparency — the
/// visible error as a whole (code, text, limit, `need`) is the same for one band and for bands at T =
/// 1 and 18, a band by the plan (0) and an explicit one, in memory and by passes, in three repeats.
/// `pixels` (the additive counter B) at the moment of the refusal depends on how much painting
/// managed to pass, and is not compared (R4, extended to any refusal).
///
#[test]
fn refusal_by_function_ops_is_same_in_bands() {
    // Eight luminosity masks from top to bottom, each with its own `/TR` function (type 4), between
    // them `Multiply` fills: compositing before the refusal and after it.
    let mut content = String::new();
    let mut gstates = String::from("/T << /ca 0.5 /BM /Multiply >> ");
    let mut objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency \
         /CS /DeviceGray >>",
        b"0.8 g 0 0 200 120 re f 0.3 g 0 120 200 80 re f",
    )];
    for i in 0..8u32 {
        let y = 180 - 25 * i;
        gstates.push_str(&format!(
            "/M{i} << /SMask << /S /Luminosity /G 5 0 R /TR {} 0 R >> >> ",
            6 + i
        ));
        content.push_str(&format!(
            "q /T gs 0 0.4 0.6 0 k 0 {y} 200 25 re f Q q /M{i} gs 0.2 0.5 0.1 0 k 10 {y} 180 \
             20 re f Q "
        ));
        objects.push(stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1]",
            format!("{{ 0.{} mul }}", 9 - i).as_bytes(),
        ));
    }
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = format!("/ExtGState << {gstates}>>");
    pdf.objects = objects;
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(150);
    let full = ifpdf_render::render(&doc, &page, &options).expect("without a limit");
    // The limit is half the work of the page functions: a refusal in the middle of the page, after
    // compositing.
    options.color.function_ops = full.spent.color.function_ops / 2;
    let mut one = options.clone();
    (one.band_rows, one.threads) = (u32::MAX, 1);
    let want = ifpdf_render::render(&doc, &page, &one).expect_err("refusal with one band");
    match &want {
        Error::Limit {
            what: "function_ops",
            limit,
            ..
        } => assert_eq!(*limit, options.color.function_ops),
        other => panic!("one band: {other:?}"),
    }
    for turn in 0..3 {
        for threads in [1, 18] {
            for rows in [0, 7] {
                for whole in [true, false] {
                    let mut o = options.clone();
                    (o.band_rows, o.threads) = (rows, threads);
                    let got = if whole {
                        ifpdf_render::render(&doc, &page, &o)
                    } else {
                        o.pass_rows = 50;
                        ifpdf_render::render_rows(&doc, &page, &o, &mut |_, _| Ok(()))
                    }
                    .expect_err("refusal with bands");
                    assert_eq!(
                        got.to_string(),
                        want.to_string(),
                        "repeat {turn}, threads {threads}, bands {rows}, in memory {whole}"
                    );
                }
            }
        }
    }
}

/// The additive limit B — the `pixels` work of the compositor — is common to the page, not to a
/// band. A page with transparency and a limit of half its work is refused by `pixels` with one
/// band — and with bands of 7 rows at T = 1 and 4, in memory and by passes, although the work of
/// each band is within the limit.
#[test]
fn compose_pixels_limit_is_for_page_not_band() {
    let mut content = String::new();
    for i in 0..6u32 {
        content.push_str(&format!(
            "q /T gs 0.{} 0.3 0 0 k 0 0 200 200 re f Q ",
            i + 2
        ));
    }
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = "/ExtGState << /T << /ca 0.5 /BM /Multiply >> >>".into();
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(150);
    let full = ifpdf_render::render(&doc, &page, &options).expect("without a limit");
    options.limits.pixels = full.spent.pixels / 2;
    let mut one = options.clone();
    (one.band_rows, one.threads) = (u32::MAX, 1);
    let want = ifpdf_render::render(&doc, &page, &one).expect_err("refusal with one band");
    for threads in [1, 4] {
        for whole in [true, false] {
            let mut o = options.clone();
            (o.band_rows, o.threads) = (7, threads);
            let got = if whole {
                ifpdf_render::render(&doc, &page, &o)
            } else {
                o.pass_rows = 150;
                ifpdf_render::render_rows(&doc, &page, &o, &mut |_, _| Ok(()))
            }
            .expect_err("refusal with bands");
            for error in [&want, &got] {
                match error {
                    Error::Limit {
                        what: "pixels",
                        limit,
                        ..
                    } => assert_eq!(*limit, options.limits.pixels),
                    other => panic!("threads {threads}, in memory {whole}: {other:?}"),
                }
            }
        }
    }
}

/// In more nested knockout groups than the price of a row covers, the levels that a row looks at
/// for its backdrop count by rows, so `Spent` but for its memory, and the plates, are those of one
/// band at any number of them.
#[test]
fn levels_of_nested_groups_count_the_same_in_bands() {
    const LEVELS: usize = 80;
    let doc = {
        let mut pdf = Pdf::new("0 0 60 60", "/F0 Do");
        pdf.resources = "/XObject << /F0 5 0 R >> /ExtGState << /T << /ca 0.5 >> >>".into();
        for k in 1..=LEVELS {
            let (next, call) = match k < LEVELS {
                true => (format!("/XObject << /F {} 0 R >>", 5 + k), " /F Do"),
                false => (String::new(), ""),
            };
            let paint = format!("/T gs 0 0.5 0 0 k {0} {0} 30 30 re f{call}", k % 30);
            pdf.objects.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Group << /S /Transparency \
                     /K true >> /Resources << {next} /ExtGState << /T << /ca 0.5 >> >> >>"
                ),
                paint.as_bytes(),
            ));
        }
        open(&pdf.bytes())
    };
    let run = |doc: &ifpdf_model::Document, rows: u32, threads: usize| {
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        (options.band_rows, options.threads) = (rows, threads);
        let rendered = ifpdf_render::render(doc, &page, &options).expect("drawn");
        let mut spent = rendered.spent;
        spent.memory = 0;
        (rendered.plates, spent)
    };
    let (plates, spent) = run(&doc, u32::MAX, 1);
    for (rows, threads) in [(7, 1), (7, 4), (25, 4)] {
        let (banded, counted) = run(&doc, rows, threads);
        assert!(banded == plates, "rows {rows}: other plates");
        assert_eq!(format!("{counted:?}"), format!("{spent:?}"), "rows {rows}");
    }
}

/// Limits with a small phase A memory (R3: an estimate by the caps of caches and buffers), so that
/// the pass plan is visible on a small page.
fn small_a(options: &mut Options) {
    options.limits.image_cache = 1 << 10;
    options.limits.image_bytes = 1 << 10;
    options.limits.codec_memory = 1 << 10;
    options.fonts.cache = 1 << 10;
    options.fonts.memory = 1 << 10;
    options.color.cache = 1 << 10;
    options.limits.clip_cache = 1 << 10;
}

/// A3 (R3): a streaming render with memory from the least to the whole page — the same rows as the
/// in-memory render, at any number of threads; a `memory` refusal — only below the least memory
/// (the A memory and two rows), before a pass; with more memory — no more passes. A dense path over
/// the whole height — the fill working memory is live: a pass that lacks it is repeated with R / 2.
#[test]
fn passes_by_memory_give_same_rows() {
    let mut content = String::from("/G gs 0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k ");
    // A dense path: teeth over the whole height.
    content.push_str("5 2 m ");
    for i in 0..300 {
        let x = if i % 2 == 0 { 195 } else { 5 };
        content.push_str(&format!("{x} {} l ", 2 + i));
    }
    content.push_str("h f");
    for composing in [false, true] {
        let mut pdf = Pdf::new("0 0 200 300", &content);
        pdf.resources = if composing {
            "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into()
        } else {
            "/ExtGState << /G << >> >>".into()
        };
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        small_a(&mut options);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        let page_bytes = 200 * 300 * 4u64;
        // The phase A working memory beyond the plates (the dense path fill, caches) is live.
        let live = whole.spent.memory.saturating_sub(page_bytes);
        // The least memory (R3): the A memory (here — 7 caps of 1 KiB) and two rows of a pass. A
        // pass row — plates with a double reserve (4 plates of a byte each, 8) and a compositor
        // buffer without a reserve (`device::compose::pixel_bytes`: 4 process colourant channels
        // and an alpha of a byte each, 5 bytes per pixel).
        let row = 200 * (2 * 4 + if composing { 5 } else { 0 });
        let least = 7 * 1024 + 2 * row;
        let mut refused_below = 0u64;
        let mut drawn_from = u64::MAX;
        let mut last_passes = u32::MAX;
        let mut most_passes = 0u32;
        let mut levels = vec![4_000u64, least - 1, least, least + live];
        levels.extend([
            least + live + 2 * row,
            least + live + 50 * row,
            200_000,
            page_bytes,
        ]);
        levels.push(1 << 20);
        // Ascending: the compositor row by `pixel_bytes` is longer than the former one, and
        // `least + live + 50 * row` with it is above 200,000.
        levels.sort_unstable();
        for memory in levels {
            for threads in [1, 4] {
                let mut o = options.clone();
                o.limits.memory = memory;
                o.threads = threads;
                let mut passes = 0u32;
                let (result, _, _) = {
                    let mut count = |_: u32, _: ifpdf_render::Plates| {
                        passes += 1;
                        Ok(())
                    };
                    ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
                };
                match result {
                    Ok(_) => {
                        let (got, _, _) = rows_measured(&doc, &page, &o);
                        let got = got.expect("rows");
                        assert!(
                            got.plates == whole.plates,
                            "compositor {composing}, memory {memory}, threads {threads}: rows ≠ the render in memory"
                        );
                        assert!(
                            passes <= last_passes || threads == 4,
                            "memory {memory}: passes {passes} > {last_passes}"
                        );
                        if threads == 1 {
                            last_passes = passes;
                        }
                        drawn_from = drawn_from.min(memory);
                        most_passes = most_passes.max(passes);
                    }
                    Err(Error::Limit { what: "memory", .. }) => {
                        assert_eq!(passes, 0, "memory refusal after the rows");
                        refused_below = refused_below.max(memory);
                    }
                    Err(e) => panic!("memory {memory}: {e:?}"),
                }
            }
        }
        assert!(
            refused_below < drawn_from && refused_below < least + live,
            "compositor {composing}: memory refusal at {refused_below}, draws from {drawn_from}; the least memory {least}, working A {live}"
        );
        assert!(
            refused_below >= least - 1,
            "below the least memory — a refusal"
        );
        assert!(
            last_passes == 1,
            "the whole page within the limit — one pass"
        );
        assert!(most_passes >= 3, "no more than {most_passes} passes");
    }
}

/// One pass — only if `memory` holds the plates twice (the bands and their joined copy), the
/// compositor page buffer (when present) and the A memory. A limit between '2 × plates + A' and '2
/// × plates + compositor + A' (with a transparency group) and between '2 × plates' and '2 × plates +
/// A' (without it): more than one pass, as many as in the `passes` plan (no R / 2 repeats), the
/// rows as in the in-memory render; 4 threads. The rollback O3 (the one-pass check lacks the
/// compositor and A) — one pass, the test fails. The case without the compositor has A caps of its
/// own (64 KiB): a pass of the plan leaves the fills about A beside the pass plates twice, and 1
/// KiB caps leave them too little — R / 2 repeats. A page that only the content census composes (a
/// state after a missing entry) is one that composes to the plan, to
/// [`ifpdf_render::compositor_enabled`] and to the render: catches a decider left on its old
/// condition.
#[test]
fn plan_counts_compositor_and_a() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    // Plates of 200 × 300 × 4 = 240,000 bytes; the compositor page buffer — 4 process colourant
    // channels and an alpha of a byte each: 200 × 300 × 5 = 300,000; the A memory — 7 caps of 1 KiB
    // (`small_a`) with the compositor, of 64 KiB without it.
    let (plates, compositor) = (240_000u64, 300_000u64);
    for (composing, states) in [
        (true, "/G << /ca 0.5 /BM /Multiply >>"),
        (true, "/M 99 0 R /G << /ca 0.5 >>"),
        (false, "/G << >>"),
    ] {
        let shift = if composing { 10 } else { 16 };
        let a = 7 * (1u64 << shift);
        let memory = if composing {
            2 * plates + a + compositor / 2
        } else {
            2 * plates + a / 2
        };
        assert!(memory > 2 * plates + if composing { a } else { 0 });
        assert!(memory < 2 * plates + a + if composing { compositor } else { 0 });
        let mut pdf = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
        pdf.resources = format!("/ExtGState << {states} >>");
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        options.limits.image_cache = 1 << shift;
        options.limits.image_bytes = 1 << shift;
        options.limits.codec_memory = 1 << shift;
        options.fonts.cache = 1 << shift;
        options.fonts.memory = 1 << shift;
        options.color.cache = 1 << shift;
        options.limits.clip_cache = 1 << shift;
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        options.limits.memory = memory;
        options.threads = 4;
        let outcome = census(&doc, &page, &options);
        assert_eq!(
            ifpdf_render::compositor_enabled(
                &doc,
                &page,
                ifpdf_model::AnnotationChoice::Print,
                &outcome.features
            )
            .expect("signs"),
            composing,
            "{states}"
        );
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan");
        let mut passes = 0u32;
        let (result, _, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
        };
        result.expect("in passes");
        assert!(passes > 1, "compositor {composing}, {states}: one pass");
        assert_eq!(
            passes, plan,
            "compositor {composing}: passes not by the plan"
        );
        let (got, _, _) = rows_measured(&doc, &page, &options);
        assert!(
            got.expect("rows").plates == whole.plates,
            "compositor {composing}: rows ≠ the render in memory"
        );
    }
}

/// `passes` is the count of passes the render makes where the options of the page are not the
/// caller's or its planes not those of the census: a page composed for gs under
/// [`Options::screen`] is drawn at 8 bits, not 16, and a colourant of [`Options::unavailable`] has
/// no plane. Catches an estimate with 16 bits or with 14 planes, twice the passes and more.
#[test]
fn passes_are_those_of_the_drawn_page() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    let mut composed = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
    composed.resources = "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into();
    let names: Vec<String> = (0..10).map(|i| format!("Ink{i}")).collect();
    let mut inks = String::from(body);
    let mut spaces = String::new();
    for (i, name) in names.iter().enumerate() {
        inks.push_str(&format!(
            " /{name} cs 0.5 scn {} 40 9 200 re f",
            10 + 15 * i
        ));
        spaces.push_str(&format!(
            "/{name} [/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 1 0 0] >>] "
        ));
    }
    let mut spots = Pdf::new("0 0 200 300", &inks);
    spots.resources = format!("/ColorSpace << {spaces}>>");
    for (name, pdf, screen, unavailable) in [
        ("composed for gs with a screen", composed, true, vec![]),
        (
            "ten inks without a plate",
            spots,
            false,
            names.iter().map(|name| name.as_bytes().to_vec()).collect(),
        ),
    ] {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        small_a(&mut options);
        options.threads = 1;
        options.unavailable = unavailable;
        if screen {
            options.bits = Bits::Sixteen;
            options.screen = true;
        }
        // The plates of the drawn page are 200 × 300 × 4 bytes, twice that in a pass: some passes.
        options.limits.memory = 240_000;
        let outcome = census(&doc, &page, &options);
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan");
        let mut passes = 0u32;
        let mut count = |_: u32, _: ifpdf_render::Plates| {
            passes += 1;
            Ok(())
        };
        ifpdf_render::render_rows(&doc, &page, &options, &mut count).expect("in passes");
        assert!(passes > 1, "{name}: one pass");
        assert_eq!(plan, passes, "{name}");
    }
}

/// A dense path (teeth over the whole height) and `n` rectangles — the work of the interpreter and
/// the fill on every pass.
fn heavy_content(n: usize) -> String {
    let mut content = String::from("0 0 1 0 k 5 2 m ");
    for i in 0..300 {
        let x = if i % 2 == 0 { 195 } else { 5 };
        content.push_str(&format!("{x} {} l ", 2 + i));
    }
    content.push_str("h f 0.2 0.5 0 0.1 k ");
    for i in 0..n {
        content.push_str(&format!("{} {} 3 3 re f ", i % 190, (i * 7) % 290));
    }
    content
}

/// The work of the streaming render: phase A is repeated on every pass, and the work of the
/// interpreter and phase A is the sum over the passes, while the band work (`pixels`) is once per
/// page; the `Rendered` result is as with a render in one pass.
#[test]
fn passes_spend_work_of_every_pass() {
    let pdf = Pdf::new("0 0 200 300", &heavy_content(50));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let options = Options::new(72);
    let (one, spent, content) = ifpdf_render::render_measured(&doc, &page, &options);
    let one = one.expect("in one pass");
    assert!(spent.work > 0 && content.operators > 0 && spent.pixels > 0);
    for parts in [2u32, 3, 7] {
        let mut o = options.clone();
        o.pass_rows = 300u32.div_ceil(parts);
        let mut passes = 0u64;
        let (rows, total, total_content) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
        };
        let rows = rows.expect("in passes");
        assert_eq!(passes, u64::from(parts));
        let mut page_spent = rows.spent;
        page_spent.memory = one.spent.memory;
        assert_eq!(page_spent, one.spent, "{parts}: the page total");
        assert_eq!(rows.content, one.content, "{parts}: the page total");
        let p = u64::from(parts);
        assert_eq!(total_content.operators, p * content.operators, "{parts}");
        assert_eq!(total_content.bytes, p * content.bytes, "{parts}");
        assert_eq!(total.work, p * spent.work, "{parts}");
        assert_eq!(total.pixels, spent.pixels, "{parts}: bands — once per page");
    }
}

/// A bomb page at small memory: each pass spends the interpreter work from the page budget — the
/// work of one pass is within the limit, but there are many passes: a refusal by the work limit
/// before the pass that would exceed it, not work N times longer; the sum of the work is no more
/// than the limit.
#[test]
fn pass_bomb_refuses_by_work() {
    let pdf = Pdf::new("0 0 200 300", &heavy_content(2000));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    let (_, _, content) = ifpdf_render::render_measured(&doc, &page, &options);
    let spare = options.content.operators;
    // The limit is two and a half passes: of the operators, then of the interpreter's work with
    // the operators at their default.
    options.content.operators = content.operators * 5 / 2;
    let mut by_work = options.clone();
    by_work.content.operators = spare;
    by_work.content.work = content.work * 5 / 2;
    ifpdf_render::render(&doc, &page, &options).expect("in one pass — within the limit");
    ifpdf_render::render(&doc, &page, &by_work).expect("in one pass — within the limit");
    let (operators, work) = (options.content.operators, by_work.content.work);
    for (options, name, one, most, rows) in [
        (&options, "operators", content.operators, operators, 1u32),
        (&options, "operators", content.operators, operators, 10),
        (&options, "operators", content.operators, operators, 100),
        (&by_work, "content_work", content.work, work, 100),
    ] {
        let mut o = options.clone();
        o.pass_rows = rows;
        let mut passes = 0u32;
        let (result, _, total) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
        };
        match result {
            Err(Error::Limit { what, need, limit }) => {
                assert_eq!((what, limit), (name, most), "passes of {rows}");
                assert_eq!(need, 3 * one, "{name}, passes of {rows}");
            }
            other => panic!("{name}, passes of {rows}: {other:?}"),
        }
        assert_eq!(passes, 2, "{name}, passes of {rows}");
        assert!(total.operators <= o.content.operators, "passes of {rows}");
        assert!(total.work <= o.content.work, "passes of {rows}");
    }
}

/// The passes of a page together may spend four times `work`, one pass `work` itself. A page whose
/// one pass spends the limit exactly draws in four passes and is refused before the fifth, with the
/// need and the limit of the total. Catches the total held to `work` alone: a production sheet that
/// draws in passes on a small machine would be refused.
#[test]
fn passes_spend_four_times_work() {
    let pdf = Pdf::new("0 0 200 300", &heavy_content(50));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut o = Options::new(72);
    let (_, one, _) = ifpdf_render::render_measured(&doc, &page, &o);
    o.limits.work = one.work;
    for (rows, passes, refused) in [(75, 4, None), (60, 4, Some((5 * one.work, 4 * one.work)))] {
        o.pass_rows = rows;
        let mut drawn = 0u32;
        let (result, total, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                drawn += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
        };
        let got = match result {
            Ok(_) => None,
            Err(Error::Limit {
                what: "work",
                need,
                limit,
            }) => Some((need, limit)),
            Err(other) => panic!("passes of {rows}: {other}"),
        };
        assert_eq!(
            (drawn, total.work, got),
            (passes, 4 * one.work, refused),
            "passes of {rows}"
        );
    }
}

/// The pass plan without a render: a 14,400 × 14,400 pt page at 300 ppi (60,000² px, plates over 4
/// GiB) with `memory` of 4 GiB — passes, not a refusal; with memory for the whole page — one pass.
///
#[test]
fn plan_of_large_page_is_passes() {
    let pdf = Pdf::new("0 0 14400 14400", "");
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(300);
    let outcome = census(&doc, &page, &options);
    let geometry = ifpdf_render::geometry(&page, &options)
        .expect("geometry")
        .value;
    assert_eq!((geometry.width, geometry.height), (60_000, 60_000));
    let plates = 4 * u64::from(geometry.width) * u64::from(geometry.height);
    assert!(plates > 4 << 30);
    let passes = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan");
    assert!(passes > 1, "{passes}");
    let rows = geometry.height.div_ceil(passes);
    assert!(
        2 * u64::from(rows) * 4 * u64::from(geometry.width) <= options.limits.memory,
        "{passes} passes of {rows} rows"
    );
    // One pass — when `memory` holds the plates twice (the bands and their joined copy) and the
    // phase A reserve a (as `a_memory`); a byte less is passes.
    //
    options.limits.memory = 2 * plates + phase_a(&mut options);
    assert_eq!(
        ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan"),
        1
    );
    options.limits.memory -= 1;
    let passes = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan");
    assert!(passes > 1, "a byte below twice the plates: {passes}");
    // Below phase A the plan takes the rows that `memory` holds: a row is 60,000 × 4 × 2 =
    // 480,000 bytes, so 1 MiB is two rows, and a byte below two rows refuses.
    let row = 2 * 4 * u64::from(geometry.width);
    assert_eq!(row, 480_000);
    options.limits.memory = 1 << 20;
    assert_eq!(
        ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan at 1 MiB"),
        geometry.height.div_ceil(2)
    );
    options.limits.memory = 2 * row - 1;
    assert!(matches!(
        ifpdf_render::passes(&doc, &page, &options, &outcome),
        Err(Error::Limit { what: "memory", .. })
    ));
}

/// A `memory` limit below phase A (the sum of its ceilings — here of the default limits, over 2
/// GiB) plans the rows that `memory` holds, R′ = ⌊memory / row⌋, a row being the plates twice
/// and the compositor row. A page whose rows fit is one pass, by the plan and by the render,
/// rows as in memory; a byte below the page buffers (plates and, with the compositor, its page
/// buffer) — passes by the plan and by the render, rows as in memory; a byte below two rows — a
/// `memory` refusal before the pass, `need` = two rows, the plan and the render alike. Rollback
/// (the base rule below phase A: one pass when the buffers fit, else a refusal) — a refusal a
/// byte below the buffers.
#[test]
fn plan_below_a_draws_page_buffers() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    for composing in [false, true] {
        let mut pdf = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
        pdf.resources = if composing {
            "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into()
        } else {
            "/ExtGState << /G << >> >>".into()
        };
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        // Plates 200 × 300 × 4 bytes; the compositor page buffer: 4 process channels and
        // alpha, a byte each (`device::compose::pixel_bytes`), 200 × 300 × 5. A row: the plates
        // twice, 200 × 4 × 2 = 1 600 bytes, and the compositor row 200 × 5 = 1 000.
        let buffers = 240_000u64 + if composing { 300_000 } else { 0 };
        let row = 1_600u64 + if composing { 1_000 } else { 0 };
        // 1 MiB holds the rows of the page and the live memory of the page with room (the peak
        // in memory is below it; the stream may ask more than the peak — a retry with R / 2);
        // phase A holds `image_bytes` and more.
        let (peak, room) = (whole.spent.memory, 1u64 << 20);
        assert!(
            300 * row < room && peak < room && room < options.limits.image_bytes,
            "compositor {composing}: peak {peak}"
        );
        for (memory, fits) in [
            (room, Some(true)),
            (buffers - 1, Some(false)),
            (2 * row - 1, None),
        ] {
            options.limits.memory = memory;
            let outcome = census(&doc, &page, &options);
            let plan = ifpdf_render::passes(&doc, &page, &options, &outcome);
            let mut passes = 0u32;
            let (result, _, _) = {
                let mut count = |_: u32, _: ifpdf_render::Plates| {
                    passes += 1;
                    Ok(())
                };
                ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
            };
            if let Some(one) = fits {
                result.unwrap_or_else(|e| panic!("compositor {composing}, memory {memory}: {e:?}"));
                let plan = plan.expect("plan");
                if one {
                    assert_eq!(
                        (plan, passes),
                        (1, 1),
                        "compositor {composing}: plan and passes"
                    );
                } else {
                    assert!(
                        plan >= 2 && passes >= 2,
                        "compositor {composing}, a byte below the buffers: plan {plan}, passes {passes}"
                    );
                }
                let (got, _, _) = rows_measured(&doc, &page, &options);
                assert!(
                    got.expect("rows").plates == whole.plates,
                    "compositor {composing}, memory {memory}: rows ≠ render in memory"
                );
                continue;
            }
            assert_eq!(passes, 0, "compositor {composing}: rows before the refusal");
            for (side, got) in [("plan", plan.map(|_| ())), ("render", result.map(|_| ()))] {
                assert!(
                    matches!(
                        got,
                        Err(Error::Limit {
                            what: "memory",
                            need,
                            limit,
                        }) if need == 2 * row && limit == memory
                    ),
                    "compositor {composing}, {side}: {got:?}"
                );
            }
        }
        // The ceilings C and two plate rows fit, two rows with the compositor row do not: a
        // plate row is 200 × 4 × 2 = 1 600 bytes (twofold margin), a compositor row 200 × 5 = 1
        // 000, so a + 4 000 lies in [C + 3 200, C + 5 200) with C − a = 768 (`phase_a`). Without
        // the compositor the render plans R = 2 rows; with it no pass plan fits and the buffers
        // do — one pass. The plan counts the render's passes either way. Rollback (the early
        // one-pass check of `passes` with the compositor row only) — the plan is one pass
        // without the compositor.
        //
        options.limits.memory = phase_a(&mut options) + 4_000;
        let outcome = census(&doc, &page, &options);
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome);
        let mut passes = 0u32;
        let (result, _, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
        };
        result.expect("render at A + 4 000");
        assert_eq!(
            (passes > 1, plan.expect("plan at A + 4 000")),
            (!composing, passes),
            "compositor {composing}: render passes {passes} and the plan at A + 4 000"
        );
    }
}

/// The phase A reserve a of the plan: the glyph cache, FreeType, the colour caches and
/// `image_bytes`, as `a_memory` of `ifpdf-render`. The main rule takes R = ⌊(memory − a) / row⌋
/// only from the ceilings C and two rows (decision 2), C adding the clip cache, the image colour
/// cache and codec memory, 1.4 GB at the defaults. Those three are set to 256 bytes here (C − a =
/// 768, below two rows of every page that calls this), so a memory of a and R rows plans R rows as
/// before.
fn phase_a(options: &mut Options) -> u64 {
    options.limits.clip_cache = 256;
    options.limits.image_cache = 256;
    options.limits.codec_memory = 256;
    [
        options.fonts.cache as u64,
        options.fonts.memory as u64,
        options.color.cache as u64,
        options.limits.image_bytes,
    ]
    .iter()
    .fold(0u64, |a, b| a.saturating_add(*b))
}

/// The page census for the pass plan — as in the caller [`ifpdf_render::passes`]
/// (`Interpreter::inks` with the same limits and the device matrix).
fn census(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    options: &Options,
) -> ifpdf_content::Outcome {
    let geometry = ifpdf_render::geometry(page, options)
        .expect("geometry")
        .value;
    ifpdf_content::Interpreter::new(
        doc,
        ifpdf_content::Options {
            limits: options.content,
            annotations: options.annotations,
            device: geometry.device,
        },
    )
    .expect("interpreter")
    .value
    .inks(page)
    .expect("census")
}

// One image decompression per page ----------

/// zlib without compression (RFC 1950; 'stored' blocks of RFC 1951, §3.2.4).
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

/// A DeviceCMYK 8-bit 50 × 60 image in FlateDecode; the data for `rows` rows.
fn flate_image(rows: u32, seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..50 * rows * 4).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// [`flate_image`] of 60 rows with the colour key `/Mask [0 127 0 255 0 255 0 255]`: about half of
/// the random samples are hidden.
fn keyed_image(seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..50 * 60 * 4).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /Mask [0 127 0 255 0 255 0 255] /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// An image of [`flate_image`]'s size over a `/DeviceN` space of the page's spot `/Spot`, its tint
/// function object 8.
fn spot_image(seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..50 * 60).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace [/DeviceN [/Spot] \
         /DeviceCMYK 8 0 R] /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// A 200 × 300 page with the images `/A` (object 5) and `/B` (object 6).
fn image_doc(content: &str, a: &[u8], b: &[u8]) -> ifpdf_model::Document {
    let mut pdf = Pdf::new("0 0 200 300", content);
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
    pdf.objects = vec![a.to_vec(), b.to_vec()];
    open(&pdf.bytes())
}

const WHOLE_A: &str = "q 200 0 0 300 0 0 cm /A Do Q ";
const SMALL_A: &str = "q 100 0 0 150 50 70 cm /A Do Q ";
const WHOLE_B: &str = "q 0 -300 200 0 0 300 cm /B Do Q ";

/// The `image_work` of a page in one pass.
fn image_work(doc: &ifpdf_model::Document, options: &Options) -> u64 {
    let page = doc.page(1).expect("page 1").expect("page");
    let (rendered, spent, _) = ifpdf_render::render_measured(doc, &page, options);
    rendered.expect("in one pass");
    spent.image_work
}

/// Ch1 (R2): a Flate image over the whole page and the same stream by a second `Do`. By passes of 7
/// and 64 rows — the rows, `Rendered::spent` (except `memory`), the warnings and the repairs as in
/// one pass; the `image_work` of the sum of the passes — one decompression of the stream (a page
/// with one `Do`). An image larger than the remainder of `image_bytes` is not taken by the cache:
/// it is decompressed on every pass. Short Flate data: the notes — as in one pass. The rollback O1
/// (the cache is off) — more than one decompression.
#[test]
fn image_cache_decodes_once() {
    let (a, b) = (flate_image(60, 7501), flate_image(60, 7502));
    let short = flate_image(30, 7503);
    let options = Options::new(72);
    let one_a = image_work(&image_doc(WHOLE_A, &a, &b), &options);
    let one_b = image_work(&image_doc(WHOLE_B, &a, &b), &options);
    assert!(one_a > 0 && one_b > 0);
    // An image of 50 × 60 × 4 = 12,000 bytes: `image_bytes` takes one into the cache, not the
    // second.
    let mut tight = options.clone();
    tight.limits.image_bytes = 18_000;
    // Short data — kind G: the page is drawn as a draft, the repairs are in the result.
    let mut draft = options.clone();
    draft.draft = true;
    // The name, the content, the `/A` stream, the limits, the `Do` of the `/A` stream, the `Do` of
    // the `/B` stream.
    let cases = [
        (
            "two Do of one stream",
            format!("{WHOLE_A}{SMALL_A}"),
            &a,
            &options,
            2,
            0,
        ),
        (
            "the second is larger than the remainder",
            format!("{WHOLE_A}{WHOLE_B}"),
            &a,
            &tight,
            1,
            1,
        ),
        (
            "короткие данные",
            format!("{WHOLE_A}{SMALL_A}"),
            &short,
            &draft,
            2,
            0,
        ),
    ];
    for (name, content, a, options, a_dos, b_every) in cases {
        let doc = image_doc(&content, a, &b);
        let page = doc.page(1).expect("page 1").expect("page");
        let (one, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        let one = one.expect("in one pass");
        let first = image_work(&image_doc(WHOLE_A, a, &b), options);
        if name == "короткие данные" {
            assert!(!one.repairs.is_empty(), "{name}: no repair of short data");
        } else {
            assert_eq!(spent.image_work, a_dos * first + b_every * one_b, "{name}");
        }
        for rows in [7u32, 64] {
            let mut o = options.clone();
            o.pass_rows = rows;
            let (got, total, _) = rows_measured(&doc, &page, &o);
            let got = got.expect("in passes");
            assert!(got.plates == one.plates, "{name}, {rows}: rows ≠ one pass");
            let mut page_spent = got.spent;
            page_spent.memory = one.spent.memory;
            assert_eq!(page_spent, one.spent, "{name}, {rows}: the page total");
            assert_eq!(got.warnings, one.warnings, "{name}, {rows}");
            assert_eq!(got.repairs, one.repairs, "{name}, {rows}");
            let passes = u64::from(300u32.div_ceil(rows));
            assert_eq!(
                total.image_work,
                first + b_every * passes * one_b,
                "{name}, {rows}: not one decompression per stream in the cache"
            );
        }
    }
}

/// Ch1 (R2): Flate in the cache, then a dense fill whose memory suffices only without the cache:
/// the cache is dropped, the pass is repeated with the same R (no R / 2) — the row ranges by the
/// plan, the output the same. The rollback O4 (the cache is not dropped) — a repeat with R / 2,
/// more ranges.
#[test]
fn image_cache_yields_to_memory() {
    let a = flate_image(60, 7504);
    let mut content = format!("{WHOLE_A}0 0 1 0 k 5 2 m ");
    for i in 0..300 {
        let x = if i % 2 == 0 { 195 } else { 5 };
        content.push_str(&format!("{x} {} l ", 2 + i));
    }
    content.push_str("h f");
    let doc = image_doc(&content, &a, &a);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    small_a(&mut options);
    options.limits.image_bytes = 1 << 20;
    let (one, _, one_content) = ifpdf_render::render_measured(&doc, &page, &options);
    let one = one.expect("in one pass");
    options.pass_rows = 100;
    let (got, with_cache, _) = rows_measured(&doc, &page, &options);
    assert!(got.expect("in passes").plates == one.plates);
    // The peak with the cache (12,000 bytes of the image) is at the fill; one byte lower — only
    // without the cache.
    options.limits.memory = with_cache.memory - 1;
    let mut ranges = Vec::new();
    let (result, _, content) = {
        let mut sink = |y0: u32, rows: ifpdf_render::Plates| {
            ranges.push((y0, rows.height));
            Ok(())
        };
        ifpdf_render::render_rows_measured(&doc, &page, &options, &mut sink)
    };
    result.expect("in passes without the cache");
    assert_eq!(
        ranges,
        [(0, 100), (100, 100), (200, 100)],
        "the ranges are not by the plan"
    );
    assert_eq!(
        content.operators,
        4 * one_content.operators,
        "three passes and one repeat"
    );
    let (got, _, _) = rows_measured(&doc, &page, &options);
    assert!(got.expect("rows").plates == one.plates, "rows ≠ one pass");
}

/// An `/ImageMask` stencil 1 bit 50 × 60 in FlateDecode.
fn flate_mask(seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..7 * 60).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ImageMask true \
         /BitsPerComponent 1 /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// Ch1: an image opened without reading rows (an early exit: a stencil in the colour `Separation
/// /None` has nothing to draw with — ISO 32000-2 §8.6.6.4) is not taken by the cache; the same
/// stream, visible later — over the whole page in the same pass or in the bottom band, that is in
/// the following passes — by passes of 7 and 100 rows is drawn as by one pass without a cache. The
/// rollback (an entry without reading rows also goes into the cache) — the second `Do` is empty.
///
#[test]
fn image_cache_skips_unread_image() {
    let a = flate_mask(7505);
    let none = "/NN cs 1 scn q 200 0 0 300 0 0 cm /A Do Q ";
    let cases = [
        ("over the whole page", "q 200 0 0 300 0 0 cm /A Do Q"),
        ("in the bottom band", "q 100 0 0 50 50 10 cm /A Do Q"),
    ];
    let options = Options::new(72);
    let doc_of = |content: &str| {
        let mut pdf = Pdf::new("0 0 200 300", content);
        pdf.resources = "/XObject << /A 5 0 R >> /ColorSpace << /NN [/Separation /None \
             /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>"
            .into();
        pdf.objects = vec![a.clone()];
        open(&pdf.bytes())
    };
    let render = |doc: &ifpdf_model::Document| {
        let page = doc.page(1).expect("page 1").expect("page");
        let (one, _, _) = ifpdf_render::render_measured(doc, &page, &options);
        one.expect("in one pass")
    };
    let blank = render(&doc_of(none));
    for (name, visible) in cases {
        let doc = doc_of(&format!("{none}0 g {visible}"));
        let one = render(&doc);
        assert!(
            one.plates != blank.plates,
            "{name}: the stencil is not visible"
        );
        let page = doc.page(1).expect("page 1").expect("page");
        for rows in [7u32, 100] {
            let mut o = options.clone();
            o.pass_rows = rows;
            let (got, _, _) = rows_measured(&doc, &page, &o);
            assert!(
                got.expect("in passes").plates == one.plates,
                "{name}, {rows}: rows ≠ one pass"
            );
        }
    }
}

/// Ch2 (R3): gray and RGB devices, a page with the group `/CS /DeviceCMYK` — the compositor buffer
/// by the group channels (4 and alpha), not the output's. The limit — plates + a buffer by the
/// output planes (they and alpha) + A with a reserve of 20,000: the group buffer does not fit into
/// it — the plan is more than one pass, and the render goes the same number of passes, without a
/// `memory` refusal and an R / 2 repeat; the rows as in the in-memory render. The rollback (the
/// compositor in the plan by the output planes) — the plan is one pass, the render — more.
///
#[test]
fn plan_counts_page_group_channels() {
    let body = "0 0 1 0 k 0 0 200 300 re f 0.2 0.5 0 0.1 k 20 20 100 250 re f";
    for (process, planes) in [
        (ifpdf_render::Process::Gray, 1u64),
        (ifpdf_render::Process::Rgb, 3),
    ] {
        let mut pdf = Pdf::new("0 0 200 300", &format!("/G gs {body}"));
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        pdf.resources = "/ExtGState << /G << /ca 0.5 /BM /Multiply >> >>".into();
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = common::robust::on_device(&Options::new(72), process);
        small_a(&mut options);
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        // Plates of 200 × 300 × `planes`; the buffer by the output planes — they and alpha of a
        // byte each: 200 × 300 × (`planes` + 1), the group buffer — 200 × 300 × 5; the A memory — 7
        // caps of 1 KiB (`small_a`).
        let (plates, output, group, a) = (
            60_000 * planes,
            60_000 * (planes + 1),
            300_000u64,
            7 * 1024u64,
        );
        options.limits.memory = plates + output + a + 20_000;
        assert!(options.limits.memory < plates + group + a);
        let outcome = census(&doc, &page, &options);
        let plan = ifpdf_render::passes(&doc, &page, &options, &outcome).expect("plan");
        let mut passes = 0u32;
        let (result, _, _) = {
            let mut count = |_: u32, _: ifpdf_render::Plates| {
                passes += 1;
                Ok(())
            };
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut count)
        };
        result.expect("in passes");
        assert!(plan > 1, "{process:?}: the plan — one pass");
        assert_eq!(passes, plan, "{process:?}: passes not by the plan");
        let (got, _, _) = rows_measured(&doc, &page, &options);
        assert!(
            got.expect("rows").plates == whole.plates,
            "{process:?}: rows ≠ the render in memory"
        );
    }
}

/// Ch1 (R2): a gray Flate image 50 × 60 with an `/SMask` of the same size and other data — the mask
/// has its own cache key (its stream): by passes of 7 and 64 rows the rows are as in one pass, the
/// `image_work` of the sum of the passes — as in one pass. The rollback 'the mask key = the image
/// key' — the rows ≠ one pass.
#[test]
fn image_cache_keys_mask_apart() {
    let mut lcg = Lcg(7505);
    let mut gray = |extra: &str| {
        let data: Vec<u8> = (0..50 * 60).map(|_| lcg.below(256) as u8).collect();
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /FlateDecode{extra}"
            ),
            &zlib(&data),
        )
    };
    let image = gray(" /SMask 6 0 R");
    let mask = gray("");
    let doc = image_doc(WHOLE_A, &image, &mask);
    let page = doc.page(1).expect("page 1").expect("page");
    let options = Options::new(72);
    let (one, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
    let one = one.expect("in one pass");
    for rows in [7u32, 64] {
        let mut o = options.clone();
        o.pass_rows = rows;
        let (got, total, _) = rows_measured(&doc, &page, &o);
        let got = got.expect("in passes");
        assert!(got.plates == one.plates, "{rows}: rows ≠ one pass");
        assert_eq!(
            total.image_work, spent.image_work,
            "{rows}: not one decompression per stream"
        );
    }
}

// The mask of "smooth colour" by passes ----------

/// A page 60 × 48 with the three sources of the mask: a function shading (type 1) drawn
/// plainly, a Coons patch (type 6) and an image with `/Interpolate true` drawn larger than its
/// samples. With `group` the same shading is drawn once more under a transparency group with
/// `ca` 0.5: the page then has a compositor (also when the group is only in its resources),
/// and a composed object gives no source to the mask, so that page is a second fixture, not a
/// part of the first.
fn smooth_doc(group: bool) -> ifpdf_model::Document {
    let (content, resources) = if group {
        (
            "q 0 0 30 24 re W n /Sh1 sh Q \
             /G gs q 1 0 0 1 30 0 cm /Fm Do Q /G0 gs",
            "/ExtGState << /G << /ca 0.5 >> /G0 << /ca 1 >> >> \
             /Shading << /Sh1 5 0 R >> /XObject << /Fm 7 0 R >>",
        )
    } else {
        (
            "q 0 0 30 24 re W n /Sh1 sh Q \
             /Sh2 sh \
             q 24 0 0 20 32 26 cm /Im Do Q",
            "/Shading << /Sh1 5 0 R /Sh2 6 0 R >> /XObject << /Im 8 0 R >>",
        )
    };
    let mut pdf = Pdf::new("0 0 60 48", content);
    pdf.resources = resources.into();
    // A Coons patch (ISO 32000-2, 8.7.4.5.7, shading type 6): flag 0, 12 points round the
    // square 0–255 from its lower left corner, four corner colours.
    let mut patch = vec![0u8];
    for (x, y) in [
        (0u8, 0u8),
        (0, 85),
        (0, 170),
        (0, 255),
        (85, 255),
        (170, 255),
        (255, 255),
        (255, 170),
        (255, 85),
        (255, 0),
        (170, 0),
        (85, 0),
    ] {
        patch.extend([x, y]);
    }
    patch.extend([0u8, 80, 160, 255]);
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0 0 }",
    );
    pdf.objects = vec![
        // 5: function shading over the left part of the page.
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] /Matrix [30 0 0 24 0 0] \
           /Function 9 0 R >>"
            .to_vec(),
        // 6: Coons patch in the upper left part.
        stream(
            "/ShadingType 6 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /BitsPerFlag 8 /Decode [2 28 26 46 0 1]",
            &patch,
        ),
        // 7: transparency group with the function shading.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 30 24] \
             /Group << /S /Transparency /CS /DeviceCMYK >> \
             /Resources << /Shading << /Sh1 5 0 R >> >>",
            b"/Sh1 sh",
        ),
        // 8: image 3 × 2, interpolated.
        stream(
            "/Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 255, 128, 0],
        ),
        function,
    ];
    open(&pdf.bytes())
}

/// The rows and masks of `render_rows_masked_measured`, joined: plates with samples, the
/// mask, sink calls.
fn masked(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    options: &Options,
) -> (ifpdf_render::Rendered, u32) {
    let mut calls = 0u32;
    let mut parts: Vec<(ifpdf_render::Plates, Option<ifpdf_render::SmoothMask>)> = Vec::new();
    let (result, _, _) = {
        let mut sink =
            |y0: u32, rows: ifpdf_render::Plates, mask: Option<ifpdf_render::SmoothMask>| {
                assert_eq!(
                    y0,
                    parts.iter().map(|(rows, _)| rows.height).sum::<u32>(),
                    "rows in order"
                );
                if let Some(mask) = &mask {
                    assert_eq!(
                        (mask.width, mask.height, mask.sources.len()),
                        (rows.width, rows.height, (rows.width * rows.height) as usize),
                        "the mask of a call has the height of its rows"
                    );
                }
                calls += 1;
                parts.push((rows, mask));
                Ok(())
            };
        ifpdf_render::render_rows_masked_measured(doc, page, options, &mut sink)
    };
    let mut rendered = result.expect("by passes");
    assert!(rendered.smooth.is_none(), "the outcome keeps no mask");
    for (index, plane) in rendered.plates.planes.iter_mut().enumerate() {
        for (part, _) in &parts {
            match (&mut plane.samples, &part.planes[index].samples) {
                (ifpdf_render::Samples::U8(all), ifpdf_render::Samples::U8(rows)) => {
                    all.extend_from_slice(rows)
                }
                (ifpdf_render::Samples::U16(all), ifpdf_render::Samples::U16(rows)) => {
                    all.extend_from_slice(rows)
                }
                _ => panic!("bit depth of the passes"),
            }
        }
    }
    if parts.iter().any(|(_, mask)| mask.is_some()) {
        assert!(
            parts.iter().all(|(_, mask)| mask.is_some()),
            "a mask per call"
        );
        rendered.smooth = Some(ifpdf_render::SmoothMask {
            width: rendered.plates.width,
            height: parts.iter().map(|(rows, _)| rows.height).sum(),
            sources: parts
                .iter()
                .flat_map(|(_, mask)| mask.iter().flat_map(|mask| mask.sources.clone()))
                .collect(),
        });
    }
    (rendered, calls)
}

/// C15: `render` against `render_rows_masked` at pass rows 1 and ⌈H / 3⌉, band rows 1 and 7,
/// threads 1 and 4: plates, joined mask, warnings, repairs and `Spent` are equal; the sink is
/// called ⌈H / pass rows⌉ times, each mask of its call's height. Rollback R10 (the sink
/// gets no mask): the joined mask is `None`. Rollback R11 (the plan keeps the whole height
/// under `smooth_mask`): one sink call. Both fixtures of [`smooth_doc`]: the three sources,
/// and the shading under a transparency group.
#[test]
fn mask_by_passes_is_mask_of_render() {
    for group in [false, true] {
        let doc = smooth_doc(group);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        options.smooth_mask = true;
        let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
        let mask = whole.smooth.as_ref().expect("the mask of render");
        let height = whole.plates.height;
        assert_eq!((mask.width, mask.height), (whole.plates.width, height));
        if !group {
            // The fixture holds what it says: every source is in the mask, and pixels
            // outside it.
            for source in [
                Some(ifpdf_render::Smooth::Shade),
                Some(ifpdf_render::Smooth::Patch),
                Some(ifpdf_render::Smooth::Interpolate),
                None,
            ] {
                assert!(mask.sources.contains(&source), "no pixel of {source:?}");
            }
        }
        let view = |r: &ifpdf_render::Rendered| {
            let mut spent = r.spent;
            spent.memory = 0;
            format!("{:?} {:?} {:?} {spent:?}", r.warnings, r.repairs, r.skipped)
        };
        for pass_rows in [1, height.div_ceil(3)] {
            for band_rows in [1, 7] {
                for threads in [1, 4] {
                    let mut o = options.clone();
                    o.pass_rows = pass_rows;
                    o.band_rows = band_rows;
                    o.threads = threads;
                    let (got, calls) = masked(&doc, &page, &o);
                    let case = format!(
                        "group {group}, pass rows {pass_rows}, band rows {band_rows}, \
                         threads {threads}"
                    );
                    assert_eq!(calls, height.div_ceil(pass_rows), "{case}: sink calls");
                    assert!(got.plates == whole.plates, "{case}: plates");
                    assert!(got.smooth == whole.smooth, "{case}: the joined mask");
                    assert_eq!(view(&got), view(&whole), "{case}");
                }
            }
        }
    }
}

/// C15: with `pass_rows` 0 and `limits.memory` holding the page without the mask (the plates
/// twice and phase A) and not with it, the plan gives passes: R = ⌊(memory − phase A) / (row + ⌊row
/// / 3⌋)⌋ (a pass row and its resident share), a row being the plates twice and the mask's byte per
/// pixel. Without `smooth_mask` the same limit is one pass. Rollback R15 (mask bytes left out of
/// the row bytes): R is larger and the calls are fewer.
///
#[test]
fn plan_counts_mask_bytes() {
    let doc = smooth_doc_plain();
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    small_a(&mut options);
    let whole = ifpdf_render::render(&doc, &page, &options).expect("in memory");
    let (width, height) = (u64::from(whole.plates.width), whole.plates.height);
    let planes = whole.plates.planes.len() as u64;
    // The page without the mask fits exactly: the plates twice and phase A.
    options.limits.memory = width * u64::from(height) * 2 * planes + phase_a(&mut options);
    let (plain, calls) = masked(&doc, &page, &options);
    assert_eq!(calls, 1, "without the mask the page is one pass");
    assert!(plain.smooth.is_none() && plain.plates == whole.plates);
    options.smooth_mask = true;
    let (got, calls) = masked(&doc, &page, &options);
    let row = width * (planes * 2 + 1);
    let rows = (options.limits.memory - phase_a(&mut options)) / (row + row / 3);
    assert!(calls >= 2, "the mask does not fit: passes, got {calls}");
    assert_eq!(
        calls,
        height.div_ceil(rows as u32),
        "passes by the plan with the mask byte in the row"
    );
    assert!(got.plates == whole.plates, "the rows of render");
    options.limits.memory = u64::MAX;
    let mask = ifpdf_render::render(&doc, &page, &options)
        .expect("with the mask")
        .smooth;
    assert!(mask.is_some() && got.smooth == mask, "the mask of render");
}

/// A page 40 × 36 with one function shading and no transparency: the plan has no
/// compositor term.
fn smooth_doc_plain() -> ifpdf_model::Document {
    let mut pdf = Pdf::new("0 0 40 36", "/Sh1 sh");
    pdf.resources = "/Shading << /Sh1 5 0 R >>".into();
    pdf.objects = vec![
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] /Matrix [40 0 0 36 0 0] \
           /Function 6 0 R >>"
            .to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 0 }",
        ),
    ];
    open(&pdf.bytes())
}

/// C15: `render_rows` with `smooth_mask` runs the planned passes and returns no mask (the
/// mask goes out only through `render_rows_masked`).
#[test]
fn render_rows_drops_the_mask() {
    let doc = smooth_doc(false);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    options.smooth_mask = true;
    options.pass_rows = 5;
    let mut calls = 0u32;
    let rendered = ifpdf_render::render_rows(&doc, &page, &options, &mut |_, _| {
        calls += 1;
        Ok(())
    })
    .expect("by passes");
    assert!(rendered.smooth.is_none(), "render_rows keeps no mask");
    assert_eq!(
        calls,
        rendered.plates.height.div_ceil(5),
        "the planned passes"
    );
}

// Image rows in phase B ----------

/// A `/Separation /Non` 8-bit 50 × 60 image in FlateDecode with the alternate `/DeviceGray` and the
/// tint transform of object 7; random samples.
fn separation_image(seed: u64) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let data: Vec<u8> = (0..50 * 60).map(|_| lcg.below(256) as u8).collect();
    stream(
        "/Type /XObject /Subtype /Image /Width 50 /Height 60 /ColorSpace [/Separation /Non \
         /DeviceGray 7 0 R] /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&data),
    )
}

/// The page rendered with one band (one thread, `band_rows` 0: the image rows painted by span) and
/// in bands (4 threads, `band_rows` 7: the image rows in phase B): the same plates or the same
/// error with its `need`, and the same `Spent` except `memory`. The result: refused, and the `Spent`
/// of one band.
fn same_in_bands(
    doc: &ifpdf_model::Document,
    options: &Options,
    name: &str,
) -> (bool, ifpdf_render::Spent) {
    in_bands(doc, options, name, true)
}

/// [`same_in_bands`] for a refusal under the compositor: `pixels` is not compared at a refusal.
/// One band composes on the stack while the content runs and counts the pixels there; in bands
/// phase A only records, and the pixels are counted in phase B, which a refusal in phase A never
/// reaches.
fn same_refusal_in_bands(
    doc: &ifpdf_model::Document,
    options: &Options,
    name: &str,
) -> (bool, ifpdf_render::Spent) {
    in_bands(doc, options, name, false)
}

/// [`same_in_bands`], with the `pixels` of a refusal compared when `refusal_pixels`.
fn in_bands(
    doc: &ifpdf_model::Document,
    options: &Options,
    name: &str,
    refusal_pixels: bool,
) -> (bool, ifpdf_render::Spent) {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut one = options.clone();
    (one.threads, one.band_rows) = (1, 0);
    let mut bands = options.clone();
    (bands.threads, bands.band_rows) = (4, 7);
    let (want, want_spent, _) = ifpdf_render::render_measured(doc, &page, &one);
    let (got, mut got_spent, _) = ifpdf_render::render_measured(doc, &page, &bands);
    match (&want, &got) {
        (Ok(w), Ok(g)) => assert!(w.plates == g.plates, "{name}: plates"),
        (Err(w), Err(g)) => assert_eq!(format!("{g:?}"), format!("{w:?}"), "{name}: error"),
        _ => panic!(
            "{name}: one band {:?}, bands {:?}",
            want.as_ref().err(),
            got.as_ref().err()
        ),
    }
    got_spent.memory = want_spent.memory;
    if want.is_err() && !refusal_pixels {
        got_spent.pixels = want_spent.pixels;
    }
    assert_eq!(got_spent, want_spent, "{name}: spent");
    (want.is_err(), want_spent)
}

/// `/B` placed `Portrait` as [`WHOLE_A`] places `/A`: about 5 device rows per image row at 72
/// ppi.
const PORTRAIT_B: &str = "q 200 0 0 300 0 0 cm /B Do Q ";

/// The image rows that phase B paints refuse and count as one band does, for `/B` placed
/// `Landscape` ([`WHOLE_B`]) and `Portrait` ([`PORTRAIT_B`]). The image `/B` under a clip rectangle
/// (every clip row full) and under a pentagon (clip runs: full rows below 200 pt, partial ones
/// above), each unlimited, under half the page `work` and under half its `pixels`; a `/Separation`
/// image whose tint transform goes through the alternate, under half its `function_ops` (a colour
/// error inside an image row); a colour-keyed `/B` unlimited under both clips. Catches a taken row
/// that charges its total across a limit, pixels counted without the clip pieces or with the hidden
/// samples, phase B painting without the clip, a colour error returned without the paints before
/// the failing sample, and the per-span path reusing a palette past its image row.
///
///
/// T-slots: the `Portrait` plain image under the rectangle, one band, with one colour slot
/// (`limits.image_cache` 1: every new colour overwrites it) gives the plates, warnings, repairs
/// and skips of the default cache (`Spent` differs by design: the repeats). Catches a row palette
/// that keeps a slot index instead of the slot's values.
#[test]
fn image_rows_refuse_as_one_band() {
    let (a, b) = (flate_image(60, 8701), flate_image(60, 8702));
    let keyed = keyed_image(8704);
    for (placed, place) in [("landscape", WHOLE_B), ("portrait", PORTRAIT_B)] {
        let rect = format!("20 30 150 240 re W n {place}");
        let pentagon = format!("20 30 m 170 30 l 170 200 l 120 270 l 20 270 l h W n {place}");
        for (clip, content) in [("rectangle", &rect), ("pentagon", &pentagon)] {
            let name = format!("{placed}, {clip}");
            let doc = image_doc(content, &a, &b);
            let options = Options::new(72);
            let (refused, full) = same_in_bands(&doc, &options, &name);
            assert!(!refused && full.work > 1 && full.pixels > 1, "{name}");
            let (refused, hidden) = same_in_bands(
                &image_doc(content, &a, &keyed),
                &options,
                &format!("{name}, colour key"),
            );
            assert!(
                !refused && hidden.pixels < full.pixels,
                "{name}: the key hides"
            );
            let mut work = options.clone();
            work.limits.work = full.work / 2;
            let (refused, _) = same_in_bands(&doc, &work, &format!("{name}, work"));
            assert!(refused, "{name}: half the work refuses");
            let mut pixels = options.clone();
            pixels.limits.pixels = full.pixels / 2;
            let (refused, _) = same_in_bands(&doc, &pixels, &format!("{name}, pixels"));
            assert!(refused, "{name}: half the pixels refuses");
        }
        let mut pdf = Pdf::new("0 0 200 300", &pentagon);
        pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
        pdf.objects = vec![
            a.clone(),
            separation_image(8703),
            stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{ 0.5 mul }"),
        ];
        let doc = open(&pdf.bytes());
        let mut options = Options::new(72);
        options.unavailable = names_means();
        let (refused, full) = same_in_bands(&doc, &options, &format!("{placed}, separation"));
        let ops = full.color.function_ops;
        assert!(
            !refused && ops > 0,
            "{placed}: the tint transform runs: the setup"
        );
        options.color.function_ops = ops / 2;
        let (refused, _) = same_in_bands(&doc, &options, &format!("{placed}, function_ops"));
        assert!(refused, "{placed}: half the function_ops refuses");
    }
    let doc = image_doc(&format!("20 30 150 240 re W n {PORTRAIT_B}"), &a, &b);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    (options.threads, options.band_rows) = (1, 0);
    let want = ifpdf_render::render(&doc, &page, &options).expect("default cache");
    options.limits.image_cache = 1;
    let got = ifpdf_render::render(&doc, &page, &options).expect("one slot");
    assert!(got.plates == want.plates, "one slot: plates");
    assert_eq!(got.warnings, want.warnings, "one slot: warnings");
    assert_eq!(got.repairs, want.repairs, "one slot: repairs");
    assert_eq!(got.skipped, want.skipped, "one slot: skipped");
}

/// The page of [`image_rows_composed_as_one_band`]: a spot backdrop, the pentagon clip with three
/// slits (a row of the image pays for each piece of the clip beyond the first) and the form `/F`
/// with `/Group << /S /Transparency {group}>>` drawing `/B` by the matrix `cm` with the state
/// `state` of its own `gs` right before `Do` (ISO 32000-2 §8.4.1, Table 51: a transparency group
/// XObject resets the blend mode and the soft mask at its start).
fn composed_doc(cm: &str, state: &str, group: &str, b: &[u8]) -> ifpdf_model::Document {
    let mut pdf = Pdf::new(
        "0 0 200 300",
        "/Sp cs 1 scn 0 0 200 300 re f 20 30 m 170 30 l 170 200 l 120 270 l 20 270 l h \
         40 20 7 260 re 80 20 7 260 re 125 20 7 260 re W* n /F Do",
    );
    pdf.resources =
        "/ColorSpace << /Sp [/Separation /Spot /DeviceCMYK 8 0 R] >> /XObject << /F 5 0 R >>"
            .into();
    pdf.objects = vec![
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 300] /Group << /S /Transparency \
                 {group}>> /Resources << /XObject << /B 6 0 R >> /ExtGState << /S << {state} >> >> \
                 >>"
            ),
            format!("q {cm} cm /S gs /B Do Q").as_bytes(),
        ),
        b.to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 300] /Group << /S /Transparency /CS \
             /DeviceGray >>",
            b"0.8 g 0 0 200 150 re f 0.3 g 0 150 200 150 re f",
        ),
        stream(
            "/FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1",
            b"",
        ),
    ];
    open(&pdf.bytes())
}

/// The image rows under the compositor's recorder refuse and count as one band does. `/B` placed
/// `Portrait` under the pentagon clip inside a transparency group form; a base case (Normal, no
/// soft mask, `op` false, 8-bit, no limit), then one axis at a time: the `Landscape` placement,
/// `/BM /Multiply`, `/OP true` with a luminosity `/SMask` (the drawn set of an overprinted image
/// under a mask), a 16-bit stack, half the base case's work (its refusal compared by
/// [`same_refusal_in_bands`]). The 16-bit case draws `/B` under a luminosity soft mask in an
/// isolated knockout form: the image group's coverage over the page acts there only. And the first
/// event of the page: [`first_event_is_decided_by_page`]'s pages (its `bits` × `masked` loop) with
/// the top fill replaced by `/B` placed `Portrait` over the fill's rows at the base level. Catches
/// a row command that replays other marks than the per-span path or leaves other recorder state.
///
///
/// Beside each `Portrait` case of the base, `op`, `sixteen` and `work`, and of the first event,
/// `/B` placed `Skew` (rotated by 30°); the skew base case with a colour-keyed `/B`; and the skew
/// base case with a window over half of its rows (the uncut warm rows, then the held area), whose
/// work stays below the uncut base case's: its one-band render takes the skew command too, so only
/// that relation sees the handover. Catches a skew row command routed to other bands or marking
/// other pieces than the per-span path, the drawn-set fallback left out, a frame other than the
/// hull of the marking pieces, the work charged at another row, the first event left unset where a
/// paint marks, hidden samples given an entry, and a command over the uncut area instead of the
/// held one.
///
/// `/B` smaller than its samples (pieces of a pixel, samples without one), a colour-keyed `/B`
/// (gaps in a row) and a `/B` of a spot, `Portrait`. One thread marks them span by span, the
/// bands join the pieces of a device row. Catches a replay that marks another ink than the row's.
/// A wrong channel count stays unseen: the walk then marks piece by piece, and the plates are
/// equal.
#[test]
fn image_rows_composed_as_one_band() {
    let b = flate_image(60, 8702);
    let base = Options::new(72);
    let group = "/A gs 0.2 0.7 0.1 0.05 k 0 0 100 60 re f /B gs 0.6 0.1 0.3 0.2 k 10 20 80 70 re f";
    let mask = "0.8 g 0 0 100 50 re f 0.3 g 0 50 100 40 re f";
    for (bits, masked, top) in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen]
        .into_iter()
        .flat_map(|bits| [false, true].map(|masked| (bits, masked)))
        .flat_map(|(bits, masked)| {
            ["100 0 0 4 0 96", "96 8 -2 4 2 88"].map(|top| (bits, masked, top))
        })
    {
        {
            let mut pdf = Pdf::new(
                "0 0 100 100",
                &format!(
                    "q {top} cm /B Do Q q /{x} gs /G Do Q 0.1 0.25 0.35 0.4 k 0 0 100 \
                     90 re f q /{x} gs /G Do Q",
                    x = if masked { "M" } else { "N" }
                ),
            );
            pdf.resources = "/ExtGState << /N << /ca 0.6 >> /M << /ca 0.6 /SMask << /S \
                             /Luminosity /G 7 0 R >> >> >> /XObject << /G 5 0 R /B 6 0 R >>"
                .into();
            pdf.objects = vec![
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /I true >> /Resources << /ExtGState << /A << /ca 0.45 >> \
                     /B << /ca 0.7 >> >> >>",
                    group.as_bytes(),
                ),
                b.clone(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /CS /DeviceGray >>",
                    mask.as_bytes(),
                ),
            ];
            let mut options = base.clone();
            options.bits = bits;
            let name = format!("first event {bits:?} masked {masked} /B by {top}");
            let (refused, _) = same_in_bands(&open(&pdf.bytes()), &options, &name);
            assert!(!refused, "{name}");
        }
    }
    let (portrait, landscape) = ("200 0 0 300 0 0", "0 -300 200 0 0 300");
    // `/B` rotated by 30°, corners (95, 30), (199, 90), (109, 246), (5, 186).
    let skew = "104 60 -90 156 95 30";
    let mut sixteen = base.clone();
    sixteen.bits = ifpdf_render::Bits::Sixteen;
    let small = "40 0 0 50 60 100";
    for (name, cm, b, options) in [
        ("small", small, &b, &base),
        ("small sixteen", small, &b, &sixteen),
        ("keyed", portrait, &keyed_image(8702), &base),
        ("spot", portrait, &spot_image(8702), &base),
    ] {
        let doc = composed_doc(cm, "/ca 0.6", "", b);
        let (refused, _) = same_in_bands(&doc, options, name);
        assert!(!refused, "{name}: refused");
    }
    let masked = "/SMask << /S /Luminosity /G 7 0 R >>";
    for (placed, cm) in [("portrait", portrait), ("skew", skew)] {
        let (refused, full) = same_in_bands(
            &composed_doc(cm, "", "", &b),
            &base,
            &format!("{placed} base"),
        );
        assert!(
            !refused && full.work > 1 && full.pixels > 1,
            "{placed} base"
        );
        let cases: &[(&str, &str, &str, &str, &Options)] = match placed {
            "portrait" => &[
                ("landscape", landscape, "", "", &base),
                ("multiply", portrait, "/BM /Multiply", "", &base),
                (
                    "op",
                    portrait,
                    "/OP true /SMask << /S /Luminosity /G 7 0 R >>",
                    "",
                    &base,
                ),
                ("sixteen", portrait, masked, "/I true /K true ", &sixteen),
            ],
            _ => &[
                (
                    "skew op",
                    skew,
                    "/OP true /SMask << /S /Luminosity /G 7 0 R >>",
                    "",
                    &base,
                ),
                ("skew sixteen", skew, masked, "/I true /K true ", &sixteen),
            ],
        };
        for &(name, cm, state, group, options) in cases {
            let (refused, _) = same_in_bands(&composed_doc(cm, state, group, &b), options, name);
            assert!(!refused, "{name}: refused");
        }
        let mut work = base.clone();
        work.limits.work = full.work / 2;
        let name = format!("{placed} work");
        let (refused, _) = same_refusal_in_bands(&composed_doc(cm, "", "", &b), &work, &name);
        assert!(refused, "{name}: half the base case's work refuses");
        if placed != "skew" {
            continue;
        }
        let keyed = composed_doc(skew, "", "", &keyed_image(8702));
        let (refused, _) = same_in_bands(&keyed, &base, "skew keyed");
        assert!(!refused, "skew keyed: refused");
        // The skew base case under a window over the upper half of its device rows (54 to 270).
        let mut window = base.clone();
        window.window = Some(ifpdf_render::Window {
            x: 0,
            y: 0,
            width: 200,
            height: 162,
        });
        let (refused, cut) = same_in_bands(&composed_doc(skew, "", "", &b), &window, "skew window");
        assert!(!refused, "skew window: refused");
        assert!(
            cut.work < full.work,
            "skew window: work {} of the uncut area {}",
            cut.work,
            full.work
        );
    }
}

/// The sink calls of a streaming render: the rows of each.
fn sink_rows(doc: &ifpdf_model::Document, options: &Options) -> Vec<u32> {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut calls = Vec::new();
    let mut count = |_: u32, rows: ifpdf_render::Plates| {
        calls.push(rows.height);
        Ok(())
    };
    let (result, _, _) = ifpdf_render::render_rows_measured(doc, &page, options, &mut count);
    result.expect("rows");
    calls
}

/// A render's outcome as text, `spent.memory` aside: the first value's fields, and the second
/// and third values when `work`.
fn outcome(
    doc: &ifpdf_model::Document,
    options: &Options,
    work: bool,
) -> (ifpdf_render::Plates, String) {
    let page = doc.page(1).expect("page 1").expect("page");
    let (result, mut spent, content) = rows_measured(doc, &page, options);
    let mut rendered = result.expect("rows");
    rendered.spent.memory = 0;
    spent.memory = 0;
    let mut text = format!(
        "{:?} {:?} {:?} {:?} {:?} {:?}",
        rendered.warnings,
        rendered.repairs,
        rendered.skipped,
        rendered.spent,
        rendered.content,
        rendered.smooth
    );
    if work {
        text = format!("{text} | {spent:?} | {content:?}");
    }
    (rendered.plates, text)
}

/// The render of `options` with `pass_bytes` against B = 0's: the joined rows and `Rendered`
/// field by field (`spent.memory` aside), with the second and third values when `work`.
/// Returns the rows of the sink calls with B and with B = 0.
fn budget_same(
    doc: &ifpdf_model::Document,
    options: &Options,
    pass_bytes: u64,
    work: bool,
) -> (Vec<u32>, Vec<u32>) {
    let mut budget = options.clone();
    budget.pass_bytes = pass_bytes;
    let (plan_rows, plan) = outcome(doc, options, work);
    let (budget_rows, with) = outcome(doc, &budget, work);
    assert!(budget_rows == plan_rows, "{pass_bytes}: rows ≠ B = 0's");
    assert_eq!(with, plan, "{pass_bytes}: outcome or work ≠ B = 0's");
    (sink_rows(doc, &budget), sink_rows(doc, options))
}

/// The operators of a streaming render (the third value).
fn operators(doc: &ifpdf_model::Document, options: &Options) -> u64 {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = |_: u32, _: ifpdf_render::Plates| Ok(());
    let (result, _, content) = ifpdf_render::render_rows_measured(doc, &page, options, &mut sink);
    result.expect("rows");
    content.operators
}

/// The page of T3 (a), (d), (g), (h): 400 × 899 px; fills, a stroke, and an image of 100 × 100
/// gray samples over the page height, two values a row, so its span runs cross every pass
/// border. A row is the 4 plates twice (3200 bytes), its live part 1600.
fn served_page() -> Pdf {
    let mut samples = Vec::with_capacity(100 * 100);
    for y in 0..100u32 {
        for x in 0..100u32 {
            samples.push(if x < 50 {
                (y * 2) as u8
            } else {
                255 - (y * 2) as u8
            });
        }
    }
    let content = "0 0 1 0 k 0 0 400 899 re f 0.2 0.5 0 0.1 k 20 20 160 260 re f \
                   1 0 0 0 K 4 w 10 10 m 390 890 l S 0 0 0 1 k 30 600 m 370 40 l 200 880 l f \
                   q 100 0 0 899 250 0 cm /Im Do Q";
    // Operators that paint nothing: (d)'s limit, the one-pass count, stays above the walk of
    // three served passes (D4), (n − 1) × the record's commands and runs.
    let content = format!("{content}{}", " q Q".repeat(300));
    let mut pdf = Pdf::new("0 0 400 899", &content);
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 100 /Height 100 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &samples,
    ));
    pdf
}

/// B for 4 passes of [`served_page`]: ⌊800000 / 3200⌋ = 250 rows, n = ⌈899 / 250⌉ = 4, the even
/// split 225 rows (224 the last); C = α·(899 − 225)·1600, 269,600 bytes at α = ¼.
const SERVED_B: u64 = 800_000;

/// T3 (a), (d): fills, a stroke and an image, served in four passes of the even split; the same
/// with a store, whose counters do not move; with `content.operators` at the one-pass render's
/// count, still drawn.
#[test]
fn budget_passes_are_served_fills() {
    let doc = Arc::new(open(&served_page().bytes()));
    let mut options = Options::new(72);
    options.threads = 2;
    let (with, without) = budget_same(&doc, &options, SERVED_B, true);
    assert!(
        with.len() >= 3 && without.len() == 1,
        "{with:?}, {without:?}"
    );
    let (low, high) = (with.iter().min(), with.iter().max());
    assert!(high.zip(low).is_some_and(|(h, l)| h - l <= 1), "{with:?}");
    // (a) with a store: the same rows, nothing looked up or put.
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    let mut stored = options.clone();
    stored.kept = Some(kept.clone());
    let before = kept.stats();
    stored.pass_bytes = SERVED_B;
    let page = doc.page(1).expect("page 1").expect("page");
    let (rows, _, _) = rows_measured(&doc, &page, &stored);
    let (plain, _, _) = rows_measured(&doc, &page, &options);
    assert!(rows.expect("store").plates == plain.expect("plain").plates);
    assert_eq!(kept.stats(), before, "a budget render used the store");
    // (d) the one-pass render's operators are the limit: phase A counts once.
    let (_, _, one) = ifpdf_render::render_measured(&doc, &page, &options);
    let mut tight = options.clone();
    tight.content.operators = one.operators;
    tight.pass_bytes = SERVED_B;
    let (result, _, content) = rows_measured(&doc, &page, &tight);
    result.expect("operators of one pass");
    assert_eq!(format!("{content:?}"), format!("{one:?}"));
}

/// T3 (b): a transparency group at `/ca 0.5` over half the page, served in passes: the
/// compositor's commands replay through its own sink, its page buffer per pass.
#[test]
fn budget_passes_are_served_group() {
    let mut pdf = Pdf::new("0 0 200 300", "0 0 1 0 k 0 0 200 300 re f /G gs /Fm Do");
    pdf.resources = "/ExtGState << /G << /ca 0.5 >> >> /XObject << /Fm 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 150] /Group << /S /Transparency >>",
        b"1 0 0 0 k 0 0 200 150 re f 0 1 0 0 k 50 50 100 50 re f",
    ));
    let doc = open(&pdf.bytes());
    let mut options = Options::new(72);
    options.threads = 2;
    let (with, without) = budget_same(&doc, &options, 100_000, true);
    assert!(
        with.len() >= 3 && without.len() == 1,
        "{with:?}, {without:?}"
    );
}

/// T3 (c): a record past its limit late (the dense path and 2000 small fills; three passes of
/// 100 rows leave α·160,000 bytes for the record) starts again by the memory plan: the sink is
/// called as with B = 0, and the attempt's operators are charged (D3), with `free_restart` left
/// out. A record past its limit inside a run of marks, whose parts differ in size from row to
/// row, starts again the same way: the run left open in the stopped sink is compared with no
/// later part.
#[test]
fn budget_overflow_restarts() {
    let pdf = Pdf::new("0 0 200 300", &heavy_content(2000));
    let doc = open(&pdf.bytes());
    let mut options = Options::new(72);
    options.threads = 2;
    let (with, without) = budget_same(&doc, &options, 160_000, false);
    assert_eq!(with, without, "an overflowed attempt reached the sink");
    let mut budget = options.clone();
    budget.pass_bytes = 160_000;
    let (charged, plain) = (operators(&doc, &budget), operators(&doc, &options));
    assert!(
        charged > plain,
        "the attempt is not charged: {charged} ≤ {plain}"
    );
    budget.free_restart = true;
    assert_eq!(sink_rows(&doc, &budget), without, "free_restart: sink rows");
    assert_eq!(operators(&doc, &budget), plain, "a free attempt is charged");

    let mut content = String::from("/G gs ");
    for i in 0..40 {
        content.push_str(&format!(
            "q {} 0 m 200 {} l {} 300 l h W n /Sh sh Q ",
            i % 90,
            i % 40,
            60 + i % 90
        ));
    }
    let mut pdf = Pdf::new("0 0 200 300", &content);
    pdf.resources = "/ExtGState << /G << /BM /Multiply >> >> /Shading << /Sh << /ShadingType 2 \
                     /ColorSpace /DeviceCMYK /Coords [0 0 200 300] /Extend [true true] /Function \
                     << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0 0] /N 1 >> >> >>"
        .into();
    let doc = open(&pdf.bytes());
    let (with, without) = budget_same(&doc, &options, 100_000, false);
    assert_eq!(with, without, "a run left open: sink rows");
}

/// T3 (e): a cancel set by the sink after the first pass of a budget render: `render.cancelled`
/// and no second call.
#[test]
fn budget_cancel_after_first_pass() {
    let doc = open(&served_page().bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    options.threads = 2;
    options.pass_bytes = SERVED_B;
    let cancel = options.cancel.clone();
    let mut calls = 0u32;
    let mut sink = |_: u32, _: ifpdf_render::Plates| {
        calls += 1;
        cancel.cancel();
        Ok(())
    };
    let result = ifpdf_render::render_rows(&doc, &page, &options, &mut sink);
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert_eq!(calls, 1);
}

/// T-cancel-band: [`budget_cancel_after_first_pass`] with the bands of a pass streamed, its first
/// pass painted in at least two bands: a cancel set by the sink on its first call (the first band)
/// gives `render.cancelled` and no second call.
#[test]
fn budget_cancel_after_first_band() {
    let doc = open(&served_page().bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    options.threads = 2;
    options.pass_bytes = SERVED_B;
    options.band_rows = 16;
    options.stream_bands = true;
    let cancel = options.cancel.clone();
    let mut calls = 0u32;
    let mut first = 0u32;
    let mut sink = |_: u32, rows: ifpdf_render::Plates| {
        calls += 1;
        first = rows.height;
        cancel.cancel();
        Ok(())
    };
    let result = ifpdf_render::render_rows(&doc, &page, &options, &mut sink);
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert_eq!((calls, first), (1, options.band_rows), "one band, one call");
}

/// The phase A reserve a of the plan: the glyph cache, FreeType, the colour caches and
/// `image_bytes`, as `a_memory` of `ifpdf-render`. The main rule takes R = ⌊(memory − a) / (row +
/// ⌊row / 3⌋)⌋ (a pass row and its resident share) only from the ceilings C and two rows (decision
/// 2), C adding the clip cache, the image colour cache and codec memory, 1.4 GB at the defaults.
/// Those three are set to 256 bytes here (C − a = 768, below two rows of every page that calls
/// this), so a memory of a and R such rows plans R rows as before.
///
fn a_memory(o: &mut Options) -> u64 {
    o.limits.clip_cache = 256;
    o.limits.image_cache = 256;
    o.limits.codec_memory = 256;
    [
        o.fonts.cache as u64,
        o.fonts.memory as u64,
        o.color.cache as u64,
        o.limits.image_bytes,
    ]
    .iter()
    .fold(0u64, |a, b| a.saturating_add(*b))
}

/// T3 (g): the served memory plan. [`served_page`] with `limits.memory` for four passes of 299
/// rows by today's plan, and B = `u64::MAX`: the rows of B = 0 at that memory, at least four sink
/// calls, phase A once (the one-pass render's operators), where B = 0 repeats it per pass. 299
/// rows give the largest C of four passes at α_m = ¼: 119 rows of `live`.
#[test]
fn memory_plan_is_served() {
    let doc = open(&served_page().bytes());
    let mut options = Options::new(72);
    options.threads = 2;
    let one = operators(&doc, &options);
    options.limits.memory = a_memory(&mut options) + 299 * (3200 + 3200 / 3);
    let (with, without) = budget_same(&doc, &options, u64::MAX, false);
    assert!(with.len() >= 4, "{with:?}");
    assert_eq!(without.len(), 4, "{without:?}");
    let mut served = options.clone();
    served.pass_bytes = u64::MAX;
    assert_eq!(
        operators(&doc, &served),
        one,
        "the served memory plan repeats phase A"
    );
    assert_eq!(operators(&doc, &options), 4 * one);
}

/// T3 (h): the served render's `Rendered.spent.memory` holds the record: above a `pass_rows`
/// render of the same rows per pass, which holds none.
#[test]
fn budget_memory_counts_the_record() {
    let doc = open(&served_page().bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    options.threads = 2;
    let mut budget = options.clone();
    budget.pass_bytes = SERVED_B;
    let mut rows = options.clone();
    rows.pass_rows = 225;
    let (served, _, _) = rows_measured(&doc, &page, &budget);
    let (plain, _, _) = rows_measured(&doc, &page, &rows);
    let (served, plain) = (served.expect("served"), plain.expect("pass_rows"));
    assert!(
        served.spent.memory > plain.spent.memory,
        "{} ≤ {}",
        served.spent.memory,
        plain.spent.memory
    );
}

/// T3 (i): the walk bound (D4). 500 thin full-height fills on a page 9000 × 300 px, B for
/// two-row passes (n = 150), `content.operators` at 2.5 one-pass counts: the served passes
/// would walk 149 × 500 commands, above the limit, while the whole record (about 2 MB) stays
/// within C (298 · 36000 · α, 2.68 MB at α = ¼). The capture overflows by the walk and
/// restarts: the sink is called as with B = 0, and the attempt's operators are charged.
#[test]
fn budget_walk_bound_restarts() {
    let mut content = String::from("0 0 0 1 k ");
    for i in 0..500 {
        content.push_str(&format!("{} 0 0.5 300 re f ", 5 + i * 17));
    }
    let doc = open(&Pdf::new("0 0 9000 300", &content).bytes());
    let mut options = Options::new(72);
    options.threads = 2;
    options.content.operators = operators(&doc, &options) * 5 / 2;
    let mut budget = options.clone();
    budget.pass_bytes = 2 * 9000 * 8;
    assert_eq!(sink_rows(&doc, &budget), sink_rows(&doc, &options));
    let (charged, plain) = (operators(&doc, &budget), operators(&doc, &options));
    assert!(
        charged > plain,
        "served past the walk bound: {charged} ≤ {plain}"
    );
}
