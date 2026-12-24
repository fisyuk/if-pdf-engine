//! Printer's keys through the separation API: `Options::keys` reaches the census and the render —
//! the files of a page under a rule are the files of its twin page, byte for byte, names included,
//! at 8 and 16 bit. The rules themselves are checked in `ifpdf-content/tests/force.rs` and
//! `ifpdf-render/tests/keys.rs`.
mod util;

use ifpdf_content::Force;
use ifpdf_render::Keys;
use util::{Output, PageSpec, assemble, engine, error_code, names, pdf, run, sep};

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

//
//
//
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

/// The census of the separation has the target media, so a printed `Watermark` with a
/// valid `/FixedPrint` is placed on it, not refused before the raster.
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

/// The gs repair kind that refused the page in the separation's census (an invalid operand type
/// for `re`) is drawn with its note, as the form `Do` of itself is. Catches the CLI raster path
/// keeping the census refusal.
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
