//! Nested PDF (part 2, 6.8-5). Relations:
//!
//! - the verdict of the outer file follows the verdict of the nested one checked alone (`Conforms`
//!   — 6.8-5 holds, `Fails` — violated, the rules of the nested file named);
//! - depth: a chain of depth 3 is judged as its leaf, deeper is "unchecked" (`Engine`);
//! - limits: the 64 openings are one count for all depths; a decoding bomb inside a nested document
//!   leaves 6.8-5 "unchecked" (`Engine`), never a violation or a panic;
//! - the same nested files in another object order give the same report;
//! - with veraPDF (`PDFE_VERAPDF`): the same verdict on 6.8-5 for the judged cases.
mod common;

use std::collections::BTreeSet;

use common::verapdf::verapdf_utc;
use common::{ID, claim_elements, metadata, packet, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Cause, Level, Options, Report, Verdict};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, check_bytes};

const RULE: &str = "pdfa2:6.8-5";

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// A one-page file claiming part `number`, level B, with the files `nested` embedded
/// (`/EmbeddedFiles` name tree; specification `5 + 2i`, stream `6 + 2i`); `trailer` — the
/// trailer entries (`ID` for a conforming file).
fn file(number: u8, nested: &[&[u8]], dict: &str, trailer: &str) -> Vec<u8> {
    let mut names = String::new();
    let mut extra = Vec::new();
    for (index, data) in nested.iter().enumerate() {
        let spec = 5 + 2 * index;
        names.push_str(&format!("(a{index:03}) {spec} 0 R "));
        extra.push(
            format!(
                "<< /Type /Filespec /F (a{index}.pdf) /UF (a{index}.pdf) /EF << /F {} 0 R >> >>",
                spec + 1
            )
            .into_bytes(),
        );
        extra.push(stream(&format!("/Type /EmbeddedFile {dict}"), data));
    }
    let catalog = if nested.is_empty() {
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_owned()
    } else {
        format!(
            "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R \
             /Names << /EmbeddedFiles << /Names [{names}] >> >> >>"
        )
    };
    let mut objects = vec![
        catalog.into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
        metadata(&packet(&claim_elements(&number.to_string(), "B"))),
    ];
    objects.extend(extra);
    pdf(&objects, trailer)
}

const PDF: &str = "/Subtype /application#2Fpdf";

/// A conforming file of part `number` with `nested` embedded.
fn good(number: u8, nested: &[&[u8]]) -> Vec<u8> {
    file(number, nested, PDF, ID)
}

/// A file that claims part `number` and has no `/ID` in the trailer (6.1.3-1).
fn bad(number: u8) -> Vec<u8> {
    file(number, &[], PDF, "")
}

/// A conforming part 2 leaf wrapped `depth` times: the leaf lies at depth `depth`.
fn chain(depth: usize) -> Vec<u8> {
    let mut bytes = good(2, &[]);
    for _ in 0..depth {
        bytes = good(2, &[&bytes]);
    }
    bytes
}

fn limited(bytes: &[u8], decoded: u64) -> Report {
    let mut options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    options.limits.ceiling.decoded = decoded;
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check")
}

fn report(bytes: &[u8]) -> Report {
    limited(bytes, Options::default().limits.ceiling.decoded)
}

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error)
        .map(|finding| finding.rule)
        .collect()
}

/// 6.8-5 is "unchecked" (`Engine`) and nothing is violated.
fn assert_undecided(report: &Report, what: &str) {
    assert_eq!(errors(report), BTreeSet::new(), "{what}");
    assert_eq!(report.verdict, Verdict::Undetermined, "{what}");
    assert!(
        report
            .unchecked
            .iter()
            .all(|item| item.rule == RULE && item.cause == Cause::Engine),
        "{what}: {:?}",
        report.unchecked
    );
}

/// The cases veraPDF is asked about: name, file, whether 6.8-5 is violated.
fn judged() -> Vec<(&'static str, Vec<u8>, bool)> {
    vec![
        ("nested_part2_good", good(2, &[&good(2, &[])]), false),
        ("nested_part1_good", good(2, &[&good(1, &[])]), false),
        ("nested_part2_bad", good(2, &[&bad(2)]), true),
        ("nested_part1_bad", good(2, &[&bad(1)]), true),
        ("nested_twice_good", chain(2), false),
        ("nested_twice_bad", good(2, &[&good(2, &[&bad(2)])]), true),
    ]
}

/// The outer verdict follows the nested file checked alone; a violation names the rules
/// of the nested file.
#[test]
fn outer_verdict_follows_the_nested_check() {
    for (number, part) in [(1u8, &A1B), (2, &A2B)] {
        let options = Options {
            part: Some(part),
            ..Options::default()
        };
        let alone = |bytes: Vec<u8>| check_bytes(Bytes::from(bytes), &options).expect("check");
        assert_eq!(alone(good(number, &[])).verdict, Verdict::Conforms);
        let broken = alone(bad(number));
        assert_eq!(broken.verdict, Verdict::Fails);
        let outer = report(&good(2, &[&good(number, &[])]));
        assert_eq!(outer.verdict, Verdict::Conforms, "part {number}");
        assert!(outer.unchecked.is_empty(), "{:?}", outer.unchecked);
        let outer = report(&good(2, &[&bad(number)]));
        assert_eq!(errors(&outer), BTreeSet::from([RULE]), "part {number}");
        let text = &outer.findings[0].text;
        for rule in errors(&broken) {
            assert!(text.contains(rule), "part {number}: {rule} not in {text:?}");
        }
    }
    for (name, bytes, violated) in judged() {
        assert_eq!(errors(&report(&bytes)).contains(RULE), violated, "{name}");
    }
}

/// K6: a chain of depth 3 is judged as its leaf; depth 4 and 5 — "unchecked" (`Engine`).
#[test]
fn depth_three_is_judged_and_deeper_is_not() {
    for depth in 0..=3 {
        let report = report(&chain(depth));
        assert_eq!(report.verdict, Verdict::Conforms, "depth {depth}");
    }
    let mut bytes = bad(2);
    for _ in 0..3 {
        bytes = good(2, &[&bytes]);
    }
    assert_eq!(errors(&report(&bytes)), BTreeSet::from([RULE]));
    for depth in [4, 5] {
        assert_undecided(&report(&chain(depth)), &format!("depth {depth}"));
    }
    // A violating leaf below the judged depth is not seen: no violation is invented.
    let deep = good(2, &[&bytes]);
    assert_undecided(&report(&deep), "violating leaf at depth 4");
}

/// K6: N nested files with N nested each; the 64 openings are one count for all depths:
/// 7 + 49 files are all judged, 8 + 64 are not; a tree 8 × 8 × 8 ends "unchecked".
#[test]
fn openings_are_shared_by_all_depths() {
    let leaf = good(2, &[]);
    let level = |inner: &[u8], count: usize| {
        let nested: Vec<&[u8]> = std::iter::repeat_n(inner, count).collect();
        good(2, &nested)
    };
    let seven = level(&level(&leaf, 7), 7);
    assert_eq!(report(&seven).verdict, Verdict::Conforms);
    let eight = level(&level(&leaf, 8), 8);
    assert_undecided(&report(&eight), "8 by 8");
    let tree = level(&level(&level(&leaf, 8), 8), 8);
    assert_undecided(&report(&tree), "8 by 8 by 8");
    // The files past the count are not opened: violating leaves there are not reported,
    // and the report says so instead of `Conforms`.
    let broken = level(&level(&bad(2), 8), 9);
    let report = report(&broken);
    assert!(
        report
            .unchecked
            .iter()
            .any(|item| item.rule == RULE && item.cause == Cause::Engine)
    );
}

/// K6: a decoding bomb inside a nested document (its own embedded stream, 4 MiB of
/// spaces under a 1 MiB ceiling): 6.8-5 "unchecked" (`Engine`), no violation; with the
/// ceiling lifted the stream is read and is no PDF — a violation.
#[test]
fn bomb_inside_a_nested_document_is_unchecked() {
    let bomb = ifpdf_cos::testing::zlib(&vec![b' '; 4 << 20]);
    let inner = file(
        2,
        &[&bomb],
        "/Subtype /application#2Fpdf /Filter /FlateDecode",
        ID,
    );
    let outer = good(2, &[&inner]);
    assert_undecided(&limited(&outer, 1 << 20), "bomb");
    let free = limited(&outer, u64::MAX);
    assert_eq!(errors(&free), BTreeSet::from([RULE]));
}

/// A part 2 check under the ceilings `decoded` (bytes) and `items` (steps).
fn within(bytes: &[u8], decoded: u64, items: u64) -> Report {
    let mut options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    options.limits.ceiling.decoded = decoded;
    options.limits.ceiling.items = items;
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check")
}

/// The nested checks share one budget of decoded bytes. Each of 8 nested files holds the
/// same compressed PDF and decodes `size` bytes when checked; under a ceiling of 4 ×
/// `size` every level conforms alone and the nest is "unchecked" (`Engine`); under 16 ×
/// `size` the nest conforms.
#[test]
fn nested_checks_share_the_decoding_budget() {
    let leaf = good(2, &[]);
    let size = leaf.len() as u64;
    let packed = ifpdf_cos::testing::zlib(&leaf);
    let inner = file(
        2,
        &[&packed],
        "/Subtype /application#2Fpdf /Filter /FlateDecode",
        ID,
    );
    let outer = good(2, &[inner.as_slice(); 8]);
    let items = Options::default().limits.ceiling.items;
    for alone in [&leaf, &inner] {
        assert_eq!(within(alone, 4 * size, items).verdict, Verdict::Conforms);
    }
    assert_undecided(&within(&outer, 4 * size, items), "4 of 8");
    assert_eq!(within(&outer, 16 * size, items).verdict, Verdict::Conforms);
}

/// T137: the same for steps. `need` is the least step ceiling under which a nested file
/// conforms alone (found by halving; a larger ceiling conforms too). Under 4 × `need`
/// every level conforms alone and a nest of 8 such files is "unchecked" (`Engine`):
/// 6.8-5 only, the outer file judges its own rules within its own budget. Under
/// 16 × `need` the nest conforms.
#[test]
fn nested_checks_share_the_step_budget() {
    let decoded = Options::default().limits.ceiling.decoded;
    let conforms =
        |bytes: &[u8], items: u64| within(bytes, decoded, items).verdict == Verdict::Conforms;
    let leaf = good(2, &[]);
    let inner = good(2, &[&leaf]);
    let (mut low, mut high) = (0_u64, Options::default().limits.ceiling.items);
    assert!(conforms(&inner, high) && !conforms(&inner, low));
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if conforms(&inner, middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    let need = high;
    let outer = good(2, &[inner.as_slice(); 8]);
    for alone in [&leaf, &inner] {
        assert!(conforms(alone, 4 * need));
    }
    assert_undecided(&within(&outer, decoded, 4 * need), "4 of 8");
    assert!(conforms(&outer, 16 * need));
}

/// K6, K7: the same nested files in another object order give the same report (rules and
/// texts; the places name the objects), and a second run gives the same bytes of report.
#[test]
fn object_order_does_not_change_the_report() {
    let (fine, broken) = (good(2, &[&good(1, &[])]), bad(2));
    let first = report(&good(2, &[&fine, &broken]));
    let second = report(&good(2, &[&broken, &fine]));
    let lines = |report: &Report| -> Vec<(&'static str, String)> {
        report
            .findings
            .iter()
            .map(|finding| (finding.rule, finding.text.clone()))
            .collect()
    };
    assert_eq!(first.verdict, second.verdict);
    assert_eq!(lines(&first), lines(&second));
    assert_eq!(errors(&first), BTreeSet::from([RULE]));
    assert_eq!(first.unchecked, second.unchecked);
    let again = report(&good(2, &[&fine, &broken]));
    assert_eq!(format!("{first:?}"), format!("{again:?}"));
}

/// Relation 2 (K1): veraPDF 1.30.4 gives the same verdict on 6.8-5 for the judged cases.
#[test]
fn verapdf_agrees_on_nested_files() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-nested-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let dir = root.join("part2");
    std::fs::create_dir_all(&dir).expect("folder");
    let cases = judged();
    for (name, bytes, _) in &cases {
        std::fs::write(dir.join(format!("{name}.pdf")), bytes).expect("file");
    }
    let run = vera.validate(&dir, Flavour::A2b);
    let mut mismatches = Vec::new();
    for (name, _, violated) in &cases {
        let outcome = run.files.get(&format!("{name}.pdf")).expect("outcome");
        let measured = match outcome {
            Outcome::Validated { rules, .. } => rules
                .iter()
                .any(|rule| rule.status == "failed" && rule.clause == "6.8" && rule.test == "5"),
            other => panic!("{name}: {other:?}"),
        };
        if measured != *violated {
            mismatches.push(format!("{name}: veraPDF {measured}, ours {violated}"));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

/// The nested file is opened with the limits of the outer one: a value nested deeper than the outer
/// `depth` allows leaves 6.8-5 undecided, and the default depth reads it. Catches the default limits
/// at the nested open.
#[test]
fn the_nested_open_takes_the_limits_of_the_outer() {
    let deep = format!("/X {}{}", "[".repeat(30), "]".repeat(30));
    let bytes = good(2, &[&file(2, &[], PDF, &format!("{ID} {deep}"))]);
    let options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    let check = |depth| {
        let limits = ifpdf_model::Limits {
            depth,
            ..ifpdf_model::Limits::default()
        };
        ifpdf_pdfa::check_bytes_with(Bytes::from(bytes.clone()), &limits, &options).expect("check")
    };
    assert_undecided(&check(20), "a nested file deeper than the limit");
    let whole = check(ifpdf_model::Limits::default().depth);
    assert!(
        errors(&whole).is_empty() && whole.unchecked.is_empty(),
        "{whole:?}"
    );
}
