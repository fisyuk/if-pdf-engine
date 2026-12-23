//! The isolation of the original page content: a plan without an edit (`plan_pages`) and the edit
//! `isolate` by the scanner. Overlay above and below the page is the product
//! (`pdfe-overlay/tests/place.rs`).
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, open, stream};
use ifpdf_content::edit::{isolate, plan_pages};
use ifpdf_model::{Document, EditOptions, ErrorKind};

/// Pages 10, 11, … under the root 2 with the content 100, 101, … (`contents[i]`), the MediaBox
/// `media[i]`, an added dictionary `extra[i]`; `objects` are the rest.
fn pages(list: &[(&[u8], &str, &str)], objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..list.len()).map(|i| format!("{} 0 R", 10 + i)).collect();
    all.insert(
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            list.len()
        )
        .into_bytes(),
    );
    for (i, (content, media, extra)) in list.iter().enumerate() {
        let number = 10 + i as u32;
        all.insert(
            number,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox {media} /Contents {} 0 R {extra} >>",
                100 + i
            )
            .into_bytes(),
        );
        all.insert(100 + number - 10, stream(b"", content));
    }
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    build(&all, b"")
}

fn one(content: &[u8], extra: &str) -> Vec<u8> {
    pages(&[(content, "[0 0 100 100]", extra)], &[])
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// The parts of the page `/Contents` and their unpacked bytes.
fn parts(doc: &Document, page: usize) -> Vec<(u32, Vec<u8>)> {
    let page = doc.page(page).unwrap().unwrap();
    page.contents()
        .unwrap()
        .value
        .iter()
        .map(|value| {
            let id = value.id().unwrap();
            let stream = value.stream().unwrap();
            let mut bytes = Vec::new();
            let mut work = ifpdf_model::filter::Work::new(1 << 20);
            doc.decode(stream, 1 << 20, &mut work, |block| {
                bytes.extend_from_slice(block)
            })
            .unwrap();
            (id.num, bytes)
        })
        .collect()
}

fn texts(parts: &[(u32, Vec<u8>)]) -> Vec<String> {
    parts
        .iter()
        .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
        .collect()
}

/// Isolation by the scanner (R11): the prefix, the tail and the warnings by the classes of the
/// content end; a refusal is an extra Q, BMC without EMC, a cut-off string; BX without EX and
/// operands at the end are no refusal. The cases are those of the overlay test `isolation_by_scan`
/// (the product, `pdfe-overlay/tests/place.rs`), rewritten onto `isolate`.
#[test]
fn isolation_by_scan() {
    let cases: [(&[u8], Option<&str>, &str, usize); 8] = [
        (b"q 2 0 0 2 0 0 cm 0 g Q", None, "", 0),
        (b"2 0 0 2 0 0 cm 1 w", Some("q\n"), "Q\n", 0),
        (b"0 0 10 10 re W n", Some("q\n"), "Q\n", 0),
        (b"q 2 0 0 2 0 0 cm", None, "Q\n", 1),
        (b"q q q 0 g", None, "Q\nQ\nQ\n", 1),
        (b"1 0 0 RG q", Some("q\n"), "Q\nQ\n", 1),
        (b"BT 0 0 Td", None, "ET\n", 1),
        (b"0 0 m 5 5 l", None, "n\n", 0),
    ];
    for (content, prefix, tail, warnings) in cases {
        let label = String::from_utf8_lossy(content);
        let mut doc = open(&one(content, ""));
        let plans = plan_pages(&doc, &[1], true, false).unwrap();
        let isolated = isolate(&mut doc, &[1], &EditOptions::default()).unwrap();
        let page = &isolated[0];
        assert_eq!(page.prefix, prefix.is_some(), "{label}");
        assert_eq!(page.tail, tail.as_bytes(), "{label}");
        let codes: Vec<&str> = page.warnings.iter().map(|w| w.code).collect();
        assert_eq!(codes, vec!["edit.isolate"; warnings], "{label}");
        // A plan without an edit is the same as the edit; taken names were not asked for.
        assert_eq!(
            (plans[0].prefix, &plans[0].tail, &plans[0].warnings),
            (page.prefix, &page.tail, &page.warnings),
            "{label}"
        );
        assert!(plans[0].taken.is_empty(), "{label}");
        let mut expected: Vec<String> = prefix.map(str::to_string).into_iter().collect();
        expected.push(label.to_string());
        if !tail.is_empty() {
            expected.push(format!("\n{tail}"));
        }
        assert_eq!(texts(&parts(&doc, 1)), expected, "{label}");
        if prefix.is_none() && tail.is_empty() {
            assert!(changed(&doc).is_empty(), "{label}");
        }
    }
    // Refusals: an extra Q, BMC without EMC, a cut-off string.
    for content in [&b"q Q Q"[..], b"/A BMC 0 g", b"BT (abc"] {
        let mut doc = open(&one(content, ""));
        let error = isolate(&mut doc, &[1], &EditOptions::default()).unwrap_err();
        assert_eq!(
            error.kind,
            ErrorKind::Unsupported,
            "{}",
            String::from_utf8_lossy(content)
        );
        assert!(changed(&doc).is_empty());
    }
    // BX without EX and operands at the end: no refusal.
    for content in [&b"BX 0 g"[..], b"0 g 1 2"] {
        let mut doc = open(&one(content, ""));
        isolate(&mut doc, &[1], &EditOptions::default()).unwrap();
    }
}
