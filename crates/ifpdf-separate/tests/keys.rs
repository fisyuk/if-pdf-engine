//! Printer's keys through the separation API (brief S1-78-P3, item 9): `Options::keys` reaches the
//! census and the render — the files of a page under a rule are the files of its twin page, byte
//! for byte, names included, at 8 and 16 bit. The rules themselves are checked in
//! `ifpdf-content/tests/force.rs` and `ifpdf-render/tests/keys.rs`.
mod util;

use ifpdf_content::Force;
use ifpdf_render::Keys;
use util::{Ink, Output, PageSpec, assemble, engine, error_code, names, pdf, run, sep, tiff_ink};

const MEDIA: &str = "0 0 240 100";
const SPOT: &str = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
     /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >>";

fn files(resources: &str, content: &str, force: Force, bits: sep::Bits) -> Vec<Output> {
    let bytes = pdf(&[PageSpec {
        media: MEDIA,
        resources,
        content,
    }]);
    files_of(&bytes, force, bits)
}

fn options(force: Force, bits: sep::Bits) -> sep::Options {
    sep::Options {
        ppi: 72,
        bits,
        // The 16-bit composite goes without plates: plates alone.
        composite: bits == sep::Bits::Eight,
        keys: Keys {
            force,
            ..Keys::default()
        },
        ..sep::Options::default()
    }
}

fn files_of(bytes: &[u8], force: Force, bits: sep::Bits) -> Vec<Output> {
    let run = run(&engine(), options(force, bits), bytes);
    assert!(
        !run.outputs.is_empty(),
        "no files: {:?}",
        run.outcome.messages
    );
    assert_eq!(
        names(&run),
        run.outputs
            .iter()
            .map(|o| o.name.clone())
            .collect::<Vec<_>>()
    );
    run.outputs
}

/// `page` under `force` = `twin` without keys; `page` without keys ≠ `twin`.
#[track_caller]
fn equal(what: &str, resources: [&str; 2], content: [&str; 2], force: Force) {
    for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
        let forced = files(resources[0], content[0], force, bits);
        let twin = files(resources[1], content[1], Force::default(), bits);
        assert!(
            forced == twin,
            "{what}, {bits:?}: files under the rule ≠ the twin's"
        );
        assert!(
            files(resources[0], content[0], Force::default(), bits) != twin,
            "{what}, {bits:?}: without keys the page equals the twin — nothing is checked"
        );
        // Principle 5: the same input and keys — the same bytes.
        assert!(
            forced == files(resources[0], content[0], force, bits),
            "{what}, {bits:?}"
        );
    }
}

/// `drop_vector`: the fills are gone, the Spot plate file stays (the census drops
/// nothing), the image stays.
#[test]
fn drop_vector_keeps_the_plate_files() {
    const IMAGE: &str = "q 20 0 0 70 64 15 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI Q";
    let page = format!("0 1 0 0 k 4 15 20 70 re f\n{IMAGE}\n/CS0 cs 1 scn 94 15 20 70 re f");
    let twin = format!("0 1 0 0 k 4 15 20 70 re n\n{IMAGE}\n/CS0 cs 1 scn 94 15 20 70 re n");
    let force = Force {
        drop_vector: true,
        ..Force::default()
    };
    equal("drop_vector", [SPOT, SPOT], [&page, &twin], force);
    for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
        let plain: Vec<String> = files(SPOT, &page, Force::default(), bits)
            .into_iter()
            .map(|o| o.name)
            .collect();
        let forced: Vec<String> = files(SPOT, &page, force, bits)
            .into_iter()
            .map(|o| o.name)
            .collect();
        assert_eq!(plain, forced);
        assert!(
            forced.iter().any(|name| name.contains("Spot")),
            "{forced:?}"
        );
    }
}

/// `overprint_off`: the page equals its twin without the `gs` operator.
#[test]
fn overprint_off_reaches_the_render() {
    let resources = format!("{SPOT} /ExtGState << /GS0 << /OP true /op true /OPM 1 >> >>");
    let content = |gs: &str| {
        format!(
            "0 0.6 0 0 k 0 15 150 70 re f\n{gs}\n0.5 0 0 0 k 34 15 20 70 re f\n/CS0 cs 1 scn 64 \
             15 20 70 re f"
        )
    };
    let force = Force {
        overprint_off: true,
        ..Force::default()
    };
    equal(
        "overprint_off",
        [&resources, &resources],
        [&content("/GS0 gs"), &content("")],
        force,
    );
}

/// `opaque`: the page equals its twin without `/ca`, `/CA`, `/BM` — in the census (the
/// compositor is not announced) and in the render.
#[test]
fn opaque_reaches_the_census_and_the_render() {
    let content = "1 0 0 0 k 0 15 120 70 re f\nq /GS1 gs 0 1 0 0 k 4 15 20 70 re f Q\nq /GS2 gs \
                   0 0 1 0 k 34 15 20 70 re f Q\nq /GS4 gs 0 1 0 0 K 20 w 74 15 m 74 85 l S Q";
    let force = Force {
        opaque: true,
        ..Force::default()
    };
    equal(
        "opaque",
        [
            "/ExtGState << /GS1 << /ca 0.5 >> /GS2 << /BM /Multiply >> /GS4 << /CA 0.5 >> >>",
            "/ExtGState << /GS1 << >> /GS2 << >> /GS4 << >> >>",
        ],
        [content, content],
        force,
    );
}

/// A PDF 2.0 file whose page has a printed annotation; `opacity` — its `/CA`.
fn annotated(opacity: &str) -> Vec<u8> {
    let content = "0 0 1 0 k 0 15 120 70 re f";
    let form = "0 1 0 0 k 0 0 80 60 re f";
    assemble(&[
        b"<< /Type /Catalog /Pages 2 0 R /Version /2.0 >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{MEDIA}] /Resources << >> /Contents 4 0 R \
             /Annots [5 0 R] >>"
        )
        .into_bytes(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .into_bytes(),
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [20 20 100 80] /F 4 {opacity} /AP << /N 6 0 \
             R >> >>"
        )
        .into_bytes(),
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 80 60] /Length {} >>\nstream\n{form}\n\
             endstream",
            form.len()
        )
        .into_bytes(),
    ])
}

/// A PDF 2.0 annotation's `/CA` is unused since S1-263 P5-7 (ISO 32000-2 Table 166; formerly a
/// census refusal `opaque` lifted): the files of the page equal those of its twin without `/CA`,
/// with and without `opaque`.
#[test]
fn annotation_ca_unused_equals_its_twin() {
    let page = annotated("/CA 0.5");
    let twin = annotated("");
    let force = Force {
        opaque: true,
        ..Force::default()
    };
    for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
        assert!(files_of(&page, Force::default(), bits) == files_of(&twin, Force::default(), bits));
        assert!(files_of(&page, force, bits) == files_of(&twin, force, bits));
    }
}

/// T4 of S1-172 P2 (D10d): the census of the separation has the target media, so a printed
/// `Watermark` with a valid `/FixedPrint` is placed on it, not refused before the raster.
#[test]
fn fixed_print_watermark_passes_the_census() {
    let form = "0 1 0 0 k 0 0 40 40 re f";
    let page = assemble(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{MEDIA}] /Resources << >> /Annots [4 0 R] \
             >>"
        )
        .into_bytes(),
        b"<< /Type /Annot /Subtype /Watermark /Rect [20 20 60 60] /F 4 /AP << /N 5 0 R >> \
          /FixedPrint << /Type /FixedPrint /H 0.5 /V 0.25 >> >>"
            .to_vec(),
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 40 40] /Length {} >>\nstream\n{form}\n\
             endstream",
            form.len()
        )
        .into_bytes(),
    ]);
    let run = run(
        &engine(),
        options(Force::default(), sep::Bits::Eight),
        &page,
    );
    assert_eq!(error_code(&run), None, "{:?}", run.outcome.messages);
    assert!(!run.outputs.is_empty());
}

/// T6 of S1-96 (QUEUE line 1032), since S1-263 P5: the gs repair kind that refused the page in
/// the separation's census (an invalid operand type for `re`) is drawn with its note, as the form
/// `Do` of itself is. Catches the CLI raster path keeping the census refusal.
#[test]
fn census_repair_kind_draws_with_its_note() {
    let content = "10 10 (x) 10 re 0 0 0 1 k /X1 Do";
    let form = "10 10 20 20 re f 1 0 0 1 40 0 cm /X1 Do";
    let page = assemble(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{MEDIA}] /Resources << /XObject << /X1 5 \
             0 R >> >> /Contents 4 0 R >>"
        )
        .into_bytes(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .into_bytes(),
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /X1 \
             5 0 R >> >> /Length {} >>\nstream\n{form}\nendstream",
            form.len()
        )
        .into_bytes(),
    ]);
    let drawn = run(
        &engine(),
        options(Force::default(), sep::Bits::Eight),
        &page,
    );
    let messages = &drawn.outcome.messages;
    assert_eq!(error_code(&drawn), None, "{messages:?}");
    assert!(
        messages.iter().any(|m| m.code == "pdf.gs_repair"
            && m.text
                .contains("invalid operand type for re: operator skipped")),
        "{messages:?}"
    );
}

// ---- K7: the device link (brief S1-78-P3, item 7) ---------------------------------

/// A page gs was measured on: the case `name` of the request `request` in
/// `docs/tasks/S1-78-P3/method/` (media 240 × 100; objects 1–4 are the catalog, the page
/// tree, the page and its content, the `extra` bodies follow from 5).
fn case(request: &str, name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/tasks/S1-78-P3/method")
        .join(format!("{request}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let request: serde_json::Value = serde_json::from_str(&text).expect("request");
    let case = request["cases"]
        .as_array()
        .and_then(|cases| cases.iter().find(|case| case["name"] == name))
        .unwrap_or_else(|| panic!("no case {name}"));
    assert_eq!(case["media"], serde_json::json!([0, 0, 240, 100]), "{name}");
    let content = case["content"].as_str().expect("content");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{MEDIA}] /Resources << {} >> /Contents 4 0 R >>",
            case["resources"].as_str().unwrap_or("")
        )
        .into_bytes(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).into_bytes(),
    ];
    for body in case["extra"].as_array().into_iter().flatten() {
        objects.push(body.as_str().expect("object body").as_bytes().to_vec());
    }
    assemble(&objects)
}

fn link(name: &str) -> std::sync::Arc<[u8]> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .into()
}

/// The plate files (no composite) of `bytes` at 72 ppi, with a device link or without.
fn linked(bytes: &[u8], device_link: Option<&str>, bits: sep::Bits, downscale: u32) -> Vec<Output> {
    let options = sep::Options {
        ppi: 72,
        bits,
        composite: false,
        compression: sep::Compression::None,
        downscale,
        device_link: device_link.map(link),
        ..sep::Options::default()
    };
    let run = run(&engine(), options, bytes);
    assert!(
        !run.outputs.is_empty(),
        "no files: {:?}",
        run.outcome.messages
    );
    run.outputs
}

fn plate<'a>(files: &'a [Output], ink: &str) -> &'a Output {
    files
        .iter()
        .find(|o| o.name.contains(ink))
        .unwrap_or_else(|| panic!("no plate {ink}"))
}

fn ink(files: &[Output], name: &str) -> Ink {
    tiff_ink(&plate(files, name).bytes)
}

/// The swap link (`link_swap.icc`: C and M exchanged): the Cyan plate is the Magenta
/// plate of the run without the link and back; the Yellow and Black plates and the spot
/// plate are the same files. On a page of object kinds, a page with overprint and a spot
/// ink, a page with transparency; 8 and 16 bit; without a downscale and with one (the
/// link runs on render rows, before the reducer: the mean of exchanged planes is the
/// exchange of the means).
#[test]
fn k7_swap_link_exchanges_cyan_and_magenta() {
    if closed_absent("docs/tasks/S1-78-P3/method") {
        return;
    }
    let pages = [
        ("p3_link2", "kinds"),
        ("p3_over_transp", "over"),
        ("p3_over_transp", "transp"),
    ];
    for (request, name) in pages {
        let bytes = case(request, name);
        for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
            for downscale in [1, 2] {
                let what = format!("{name}, {bits:?}, downscale {downscale}");
                let plain = linked(&bytes, None, bits, downscale);
                let swap = linked(&bytes, Some("link_swap.icc"), bits, downscale);
                let names = |files: &[Output]| -> Vec<String> {
                    files.iter().map(|o| o.name.clone()).collect()
                };
                assert_eq!(names(&plain), names(&swap), "{what}");
                assert!(ink(&plain, "Cyan") != ink(&plain, "Magenta"), "{what}");
                assert!(ink(&swap, "Cyan") == ink(&plain, "Magenta"), "{what}: Cyan");
                assert!(
                    ink(&swap, "Magenta") == ink(&plain, "Cyan"),
                    "{what}: Magenta"
                );
                for (a, b) in plain.iter().zip(&swap) {
                    if !a.name.contains("Cyan") && !a.name.contains("Magenta") {
                        assert!(a.bytes == b.bytes, "{what}: {}", a.name);
                    }
                }
                // Principle 5: the same input and options — the same bytes.
                assert!(swap == linked(&bytes, Some("link_swap.icc"), bits, downscale));
            }
        }
        if name == "over" {
            let plain = linked(&bytes, None, sep::Bits::Eight, 1);
            assert!(plain.iter().any(|o| o.name.contains("Spot")), "{name}");
        }
    }
}

/// The tint link (`link_tint.icc`) maps no ink to Y 51 of 255, and a pixel without
/// process ink is left as it is: the empty page keeps its files; on `flat` every pixel
/// that has no ink without the link has none with it (unpainted paper, `0 0 0 0 k`,
/// `1 g`, `1 1 1 rg`), and the `1 0 0 0 k` fill of slot 0 becomes 255, 0, 51, 0 at 8 bit
/// (C squared, Y = 51 + 0.8 y).
#[test]
fn k7_tint_link_leaves_pixels_without_ink() {
    if closed_absent("docs/tasks/S1-78-P3/method") {
        return;
    }
    let empty = case("p3_link2", "empty");
    let flat = case("p3_link2", "flat");
    const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];
    for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
        assert!(
            linked(&empty, None, bits, 1) == linked(&empty, Some("link_tint.icc"), bits, 1),
            "empty, {bits:?}"
        );
        let wide = |files: &[Output]| -> Vec<Vec<u16>> {
            PROCESS
                .iter()
                .map(|name| match ink(files, name) {
                    Ink::U8(values) => values.into_iter().map(u16::from).collect(),
                    Ink::U16(values) => values,
                })
                .collect()
        };
        let plain = wide(&linked(&flat, None, bits, 1));
        let tint = wide(&linked(&flat, Some("link_tint.icc"), bits, 1));
        let pixels = plain[0].len();
        assert_eq!(pixels, 240 * 100);
        let at = |planes: &[Vec<u16>], i: usize| -> [u16; 4] {
            [planes[0][i], planes[1][i], planes[2][i], planes[3][i]]
        };
        let (mut blank, mut changed) = (0, 0);
        for i in 0..pixels {
            if at(&plain, i) == [0; 4] {
                assert_eq!(at(&tint, i), [0; 4], "flat, {bits:?}, pixel {i}");
                blank += 1;
            } else if at(&plain, i) != at(&tint, i) {
                changed += 1;
            }
        }
        // Slots 3–5 (fills without ink) and the paper are blank; slots 0 and 1 change.
        assert!(blank > 240 * 100 - 2 * 20 * 70 - 1, "{blank}");
        assert_eq!(changed, 2 * 20 * 70, "flat, {bits:?}");
        // Slot 0, the probe pixel (14, 50) of the requests.
        let probe = 50 * 240 + 14;
        if bits == sep::Bits::Eight {
            assert_eq!(at(&plain, probe), [255, 0, 0, 0]);
            assert_eq!(at(&tint, probe), [255, 0, 51, 0]);
        }
    }
}

/// The link runs on render rows, before the reducer (brief item 7): at downscale 2 the linked
/// plates are the reducer applied to the linked plates at downscale 1. The tint link is not linear
/// (C squared, Y = 51 where there is ink), so the two orders differ wherever a 2 × 2 block mixes
/// ink and paper; on `flat` the fill `4 15 20 70 re` covers render rows 15–84 of a media 100 high,
/// so the block of output row 7 holds row 14 (paper) and row 15 (ink). The reducer of the test,
/// (Σ + ⌊N²/2⌋) div N² per plate (brief S1-78 P2b, `src/downscale.rs`), is first held against the
/// run without the link.
#[test]
fn k7_link_runs_before_the_reducer() {
    if closed_absent("docs/tasks/S1-78-P3/method") {
        return;
    }
    const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];
    const N: usize = 2;
    let (width, height) = (240, 100);
    let flat = case("p3_link2", "flat");
    let planes = |files: &[Output]| -> Vec<Vec<u32>> {
        PROCESS
            .iter()
            .map(|name| match ink(files, name) {
                Ink::U8(values) => values.into_iter().map(u32::from).collect(),
                Ink::U16(values) => values.into_iter().map(u32::from).collect(),
            })
            .collect()
    };
    let reduce = |planes: &[Vec<u32>]| -> Vec<Vec<u32>> {
        let area = u32::try_from(N * N).expect("area");
        planes
            .iter()
            .map(|plane| {
                assert_eq!(plane.len(), width * height);
                let mut out = Vec::with_capacity((width / N) * (height / N));
                for y in 0..height / N {
                    for x in 0..width / N {
                        let sum: u32 = (0..N)
                            .flat_map(|dy| (0..N).map(move |dx| (dy, dx)))
                            .map(|(dy, dx)| plane[(y * N + dy) * width + x * N + dx])
                            .sum();
                        out.push((sum + area / 2) / area);
                    }
                }
                out
            })
            .collect()
    };
    for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
        let plain = planes(&linked(&flat, None, bits, 1));
        assert!(
            reduce(&plain) == planes(&linked(&flat, None, bits, 2)),
            "the reducer of the test, {bits:?}"
        );
        // The block of output pixel (7, 7): paper above, the fill of slot 0 below.
        assert_eq!(plain[0][14 * width + 14], 0, "{bits:?}");
        assert!(plain[0][15 * width + 14] > 0, "{bits:?}");
        let tint = planes(&linked(&flat, Some("link_tint.icc"), bits, 1));
        assert!(
            reduce(&tint) == planes(&linked(&flat, Some("link_tint.icc"), bits, 2)),
            "link before the reducer, {bits:?}"
        );
    }
}

/// `Options::check`: a profile that is no CMYK → CMYK link — an output profile, broken
/// bytes — is `separate.ticket`, and no file is written.
#[test]
fn k7_a_profile_that_is_no_link_is_refused() {
    if closed_absent("docs/tasks/S1-78-P3/method") {
        return;
    }
    let bytes = case("p3_link2", "flat");
    let output = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"),
    )
    .expect("output profile");
    for wrong in [output, b"not a profile".to_vec(), Vec::new()] {
        let options = sep::Options {
            ppi: 72,
            device_link: Some(wrong.into()),
            ..sep::Options::default()
        };
        assert!(options.check().is_err());
        let run = run(&engine(), options, &bytes);
        assert_eq!(error_code(&run).as_deref(), Some("separate.ticket"));
        assert!(run.outputs.is_empty());
    }
}

/// Whether the closed directory `path` starts with (`docs/tasks/` or `docs/research/`) is
/// absent, as in the public tree; if so, prints the skip line.
fn closed_absent(path: &str) -> bool {
    let dir: String = path.split_inclusive('/').take(2).collect();
    let absent = !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .is_dir();
    if absent {
        eprintln!("skipped: {path} is not in this tree");
    }
    absent
}
