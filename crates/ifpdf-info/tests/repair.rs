//! `file.repairs` — the repair codes that `info` received.
//!
mod common;

use common::{Doc, Page};
use ifpdf_cos::testing::broken::cases;
use ifpdf_info::info;
use ifpdf_model::{Bytes, Document, Limits, Repair};

fn open(name: &str, repair: Repair) -> Option<Document> {
    let (_, data) = [cases::all(), cases::save_p2()]
        .concat()
        .into_iter()
        .find(|(case, _)| *case == name)?;
    Document::open_with(Bytes::from(data), &Limits::default(), repair).ok()
}

fn repairs(doc: &Document) -> Vec<String> {
    info(doc, &ifpdf_info::Limits::default())
        .expect("info")
        .data
        .file
        .repairs
}

#[test]
fn repairs_of_cases() {
    let doc = open("xref_zero_off", Repair::gs()).expect("xref_zero_off");
    assert_eq!(repairs(&doc), ["pdf.repair_xref_zero"]);
    // The code comes only from reading a page: it is not there at open.
    assert!(
        doc.warnings()
            .iter()
            .all(|warning| warning.code != "pdf.repair_xref_zero")
    );
    let doc = open("zero_lenbad", Repair::gs()).expect("zero_lenbad");
    assert_eq!(repairs(&doc), ["pdf.repair_length", "pdf.repair_xref_zero"]);
    let doc = open("gen_mismatch", Repair::gs()).expect("gen_mismatch");
    assert_eq!(repairs(&doc), ["pdf.repair_generation"]);
    // With `off()` `ok` and `xref_zero_off` open; `gen_mismatch` — a refusal (table P1).
    for name in ["ok", "xref_zero_off"] {
        let doc = open(name, Repair::off()).unwrap_or_else(|| panic!("{name} off: did not open"));
        assert!(repairs(&doc).is_empty(), "{name} off");
    }
    assert!(
        open("gen_mismatch", Repair::off()).is_none(),
        "gen_mismatch off"
    );
}

/// A repair both the document and page 1 meet is told once, without a page; one only page 1
/// meets keeps its page. `repairs` names the code of both.
#[test]
fn repair_of_document_and_page_told_once() {
    let page = |media: &str, content: &[u8], resources: &str| {
        Doc::new(vec![Page::new(content, resources).extra(media)])
            .obj(100, b"<</LW 1e1>>")
            .bytes()
    };
    let both = page(" /MediaBox [0 0 1e2 100]", b"", "<<>>");
    let inside = page(
        " /MediaBox [0 0 100 100]",
        b"/G gs 0 0 m 9 9 l S",
        "<</ExtGState <</G 100 0 R>>>>",
    );
    for (bytes, expected) in [(both, None), (inside, Some(1))] {
        let doc = Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::gs())
            .expect("the file opens");
        let report = info(&doc, &ifpdf_info::Limits::default()).expect("info");
        let pages: Vec<Option<u32>> = report
            .notes
            .iter()
            .filter(|note| note.code == "pdf.repair_number")
            .map(|note| note.page)
            .collect();
        assert_eq!(pages, [expected], "{:?}", report.notes);
        assert_eq!(report.data.file.repairs, ["pdf.repair_number"]);
    }
}

/// All cases with `gs()`: no panic, codes ascending without repeats; the JSON of two calls on
/// freshly opened documents is equal (R7).
#[test]
fn repairs_sorted_and_deterministic() {
    for (name, data) in cases::all() {
        let json = || {
            let doc = Document::open_with(Bytes::from(data.clone()), &Limits::default(), {
                Repair::gs()
            })
            .ok()?;
            let report = info(&doc, &ifpdf_info::Limits::default()).ok()?;
            Some((
                report.data.file.repairs.clone(),
                serde_json::to_string(&report.data).expect("JSON"),
            ))
        };
        let (first, second) = (json(), json());
        assert_eq!(first, second, "{name}");
        if let Some((codes, _)) = first {
            assert!(codes.windows(2).all(|pair| pair[0] < pair[1]), "{name}");
            assert!(codes.iter().all(|code| code.starts_with("pdf.repair_")));
        }
    }
}
