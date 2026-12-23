//! The records of what a page leaves out on the command line: a raster run of page 2 only
//! writes one line of `-sifPDFOmitted`, for page 2, whose records are `Rendered::omitted` of
//! that page, and one `render.omitted` stderr line with their total.

mod common;

use common::{bin, call, dir, open, pdf};

/// Page 1 draws a square; page 2 asks for an XObject and a shading its resources do not hold:
/// two records (`resource_missing`), the square drawn.
fn two_pages() -> Vec<u8> {
    pdf(&[
        "0 0 0 1 k 10 10 20 20 re f",
        "/Nope Do /Nope sh 0 0 0 1 k 10 10 20 20 re f",
    ])
}

#[test]
fn page_two_line_is_its_set() {
    let d = dir("s1254_omitted_cli");
    std::fs::write(d.join("in.pdf"), two_pages()).expect("the input");
    let done = call(
        &bin(),
        &[
            "-r72",
            "-sDEVICE=png16m",
            "-dFirstPage=2",
            "-sifPDFOmitted=omitted.jsonl",
            "-o",
            "out.png",
            "in.pdf",
        ],
        &d,
    );
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{stderr}");

    let doc = open(&two_pages());
    let page = doc.page(2).expect("page 2").expect("page 2 reads");
    let rendered =
        ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).expect("page 2 renders");
    let set = &rendered.omitted;
    assert!(!set.list.is_empty(), "page 2 has records");

    let file = std::fs::read_to_string(d.join("omitted.jsonl")).expect("the records file");
    let lines: Vec<&str> = file.lines().collect();
    assert_eq!(lines.len(), 1, "{file}");
    let line: serde_json::Value = serde_json::from_str(lines[0]).expect("a JSON line");
    assert_eq!(line["input"], 1, "{line}");
    assert_eq!(line["page"], 2, "{line}");
    let records = line["omitted"].as_array().expect("the records");
    assert_eq!(records.len(), set.list.len(), "{line}");
    for (got, want) in records.iter().zip(&set.list) {
        let id = |id: Option<ifpdf_model::ObjId>| {
            id.map_or(serde_json::Value::Null, |id| {
                serde_json::json!([id.num, id.r#gen])
            })
        };
        let bounds = want.bounds.map_or(serde_json::Value::Null, |b| {
            serde_json::json!([b.left, b.bottom, b.right, b.top])
        });
        let expected = serde_json::json!({
            "kind": format!("{:?}", want.kind),
            "reason": want.reason,
            "clause": want.clause,
            "code": want.code,
            "text": want.text,
            "bounds": bounds,
            "object": id(want.object),
            "stream": id(want.stream),
            "offset": want.offset,
            "whole": want.whole,
        });
        assert_eq!(*got, expected);
    }
    assert_eq!(line["more"], serde_json::json!({}), "{line}");

    let total = set.total();
    let warned: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("Warning: render.omitted:"))
        .collect();
    assert_eq!(warned.len(), 1, "{stderr}");
    assert!(
        warned[0].ends_with(&format!(": page 2: {total} objects left out")),
        "{stderr}"
    );
}

/// A run of a device that draws no page (`pdfwrite`) after a raster run with the same
/// `-sifPDFOmitted` file: the file is emptied at the start of the run, so the earlier run's lines
/// never read as this run's, and one warning says the switch writes nothing for the device.
#[test]
fn pdfwrite_run_empties_the_file() {
    let d = dir("s1254_omitted_pdfwrite");
    std::fs::write(d.join("in.pdf"), two_pages()).expect("the input");
    let raster = call(
        &bin(),
        &[
            "-r72",
            "-sDEVICE=png16m",
            "-sifPDFOmitted=omitted.jsonl",
            "-o",
            "out.png",
            "in.pdf",
        ],
        &d,
    );
    assert!(
        raster.status.success(),
        "{}",
        String::from_utf8_lossy(&raster.stderr)
    );
    let before = std::fs::read_to_string(d.join("omitted.jsonl")).expect("the records file");
    assert!(
        !before.is_empty(),
        "the raster run writes the line of page 2"
    );
    let done = call(
        &bin(),
        &[
            "-sDEVICE=pdfwrite",
            "-sifPDFOmitted=omitted.jsonl",
            "-o",
            "out.pdf",
            "in.pdf",
        ],
        &d,
    );
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{stderr}");
    let after = std::fs::read_to_string(d.join("omitted.jsonl")).expect("the records file");
    assert_eq!(after, "", "the file of the earlier run is kept");
    let warned: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("Warning: render.omitted:"))
        .collect();
    assert_eq!(
        warned,
        ["Warning: render.omitted: -sifPDFOmitted writes nothing for pdfwrite: it draws no page"],
        "{stderr}"
    );
}
