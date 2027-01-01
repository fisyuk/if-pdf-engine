//
//
//
//
//

mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;

use common::content::{report, stream, tail_of};
use common::verapdf::verapdf_utc;
use common::{ID, claim_elements, metadata, packet, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Level, Part, Report};
use ifpdf_pdfa::{A1A, A2A, A2U, A3A};

/// Tagged file: catalog (1) with `catalog` added, `/Pages` (2), page (3), metadata (4,
/// claim `part`, `level`), structure tree root (5, `/K 6 0 R` and `tree` added), elements
/// `elements` from 6.
fn tagged(part: &str, level: &str, catalog: &str, tree: &str, elements: &[&str]) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /StructParents 0 >>".to_vec(),
        metadata(&packet(&claim_elements(part, level))),
        format!("<< /Type /StructTreeRoot /K 6 0 R {tree} >>").into_bytes(),
    ];
    objects.extend(elements.iter().map(|element| element.as_bytes().to_vec()));
    pdf(&objects, ID)
}

const MARKED: &str = "/MarkInfo << /Marked true >> /StructTreeRoot 5 0 R";

/// Document element (6) over one element of type `kind` (7).
fn typed(part: &str, kind: &str, tree: &str) -> Vec<u8> {
    tagged(
        part,
        "A",
        MARKED,
        tree,
        &[
            "<< /Type /StructElem /S /Document /P 5 0 R /K [7 0 R] >>",
            &format!("<< /Type /StructElem /S /{kind} /P 6 0 R >>"),
        ],
    )
}

/// Font without a `ToUnicode` CMap and not exempt: Type 1, names outside the Adobe Glyph
/// List, the standard Latin set and the Symbol set.
const OWN_FONT: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Own /FirstChar 65 \
     /LastChar 66 /Widths [500 500] /Encoding << /Type /Encoding /Differences [65 /g65 /g66] >>";

/// A `ToUnicode` CMap with the `bfchar` entries `entries`.
fn cmap(entries: &str) -> Vec<u8> {
    let count = entries.matches('<').count() / 2;
    stream(
        "",
        format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Own def \
             1 begincodespacerange <00> <FF> endcodespacerange {count} beginbfchar {entries} \
             endbfchar endcmap CMapName currentdict /CMap defineresource pop end end"
        )
        .as_bytes(),
    )
}

/// Tagged file with text: catalog (1, `catalog` added), `/Pages` (2), page (3, `/F1` the
/// font 7, `resources` added, content 8), metadata (4), structure tree root (5,
/// `/ParentTree 9 0 R`), element (6, `/MCID 0` of page 3, `element` added), font (7),
/// content (8), parent tree (9: `parents`), `extras` from 10.
#[derive(Clone, Copy)]
struct Text {
    catalog: &'static str,
    element: &'static str,
    font: &'static str,
    content: &'static str,
    resources: &'static str,
    parents: &'static str,
}

const TEXT: Text = Text {
    catalog: "",
    element: "",
    font: "",
    content: "/P << /MCID 0 >> BDC BT /F1 12 Tf 10 10 Td (A) Tj ET EMC",
    resources: "",
    parents: "<< /Nums [0 [6 0 R]] >>",
};

impl Text {
    fn file(self, part: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
        let font = if self.font.is_empty() {
            format!("{OWN_FONT} >>")
        } else {
            self.font.to_owned()
        };
        let mut objects = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R {MARKED} {} >>",
                self.catalog
            )
            .into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /StructParents 0 \
                 /Resources << /Font << /F1 7 0 R >> {} >> /Contents 8 0 R >>",
                self.resources
            )
            .into_bytes(),
            metadata(&packet(&claim_elements(part, "A"))),
            b"<< /Type /StructTreeRoot /K 6 0 R /ParentTree 9 0 R >>".to_vec(),
            format!(
                "<< /Type /StructElem /S /P /P 5 0 R /Pg 3 0 R /K 0 {} >>",
                self.element
            )
            .into_bytes(),
            font.into_bytes(),
            stream("", self.content.as_bytes()),
            self.parents.as_bytes().to_vec(),
        ];
        objects.extend(extras);
        pdf(&objects, ID)
    }
}

/// [`OWN_FONT`] with the `ToUnicode` CMap 10 of `entries`.
fn mapped(part: &str, text: Text, entries: &str) -> Vec<u8> {
    let font: &'static str = Box::leak(format!("{OWN_FONT} /ToUnicode 10 0 R >>").into_boxed_str());
    Text { font, ..text }.file(part, vec![cmap(entries)])
}

struct Case {
    name: &'static str,
    /// The file by part number.
    file: fn(&str) -> Vec<u8>,
    /// Rule tails the case violates, by part number 1, 2, 3.
    targets: [&'static [&'static str]; 3],
    /// The case also runs under level U (`2u` folder).
    u: bool,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "tagged",
            file: |part| typed(part, "P", ""),
            targets: [&[], &[], &[]],
            u: false,
        },
        Case {
            name: "no-markinfo",
            file: |part| {
                tagged(
                    part,
                    "A",
                    "/StructTreeRoot 5 0 R",
                    "",
                    &["<< /Type /StructElem /S /P /P 5 0 R >>"],
                )
            },
            targets: [&["6.8.2.2-1"], &["6.7.2.2-1"], &["6.7.2.2-1"]],
            u: false,
        },
        Case {
            name: "marked-name",
            file: |part| {
                tagged(
                    part,
                    "A",
                    "/MarkInfo << /Marked /true >> /StructTreeRoot 5 0 R",
                    "",
                    &["<< /Type /StructElem /S /P /P 5 0 R >>"],
                )
            },
            targets: [&["6.8.2.2-1"], &["6.7.2.2-1"], &["6.7.2.2-1"]],
            u: false,
        },
        Case {
            name: "no-tree",
            file: |part| {
                tagged(
                    part,
                    "A",
                    "/MarkInfo << /Marked true >>",
                    "",
                    &["<< /Type /StructElem /S /P >>"],
                )
            },
            targets: [&["6.8.3.3-1"], &["6.7.3.3-1"], &["6.7.3.3-1"]],
            u: false,
        },
        Case {
            name: "unmapped",
            file: |part| typed(part, "Own", ""),
            targets: [&["6.8.3.4-1"], &["6.7.3.4-1"], &["6.7.3.4-1"]],
            u: false,
        },
        Case {
            name: "chain",
            file: |part| typed(part, "Own", "/RoleMap << /Own /Mine /Mine /P >>"),
            targets: [&[], &[], &[]],
            u: false,
        },
        Case {
            name: "cycle",
            file: |part| typed(part, "Own", "/RoleMap << /Own /Mine /Mine /Own >>"),
            targets: [&["6.8.3.4-2"], &["6.7.3.4-2"], &["6.7.3.4-2"]],
            u: false,
        },
        Case {
            name: "remap",
            file: |part| typed(part, "P", "/RoleMap << /P /Own >>"),
            targets: [&[], &["6.7.3.4-3"], &["6.7.3.4-3"]],
            u: false,
        },
        Case {
            name: "remap-standard",
            file: |part| typed(part, "Own", "/RoleMap << /Own /P /P /Span >>"),
            targets: [&[], &[], &[]],
            u: false,
        },
        Case {
            name: "ruby",
            file: |part| typed(part, "Ruby", ""),
            targets: [&["6.8.3.4-1"], &[], &[]],
            u: false,
        },
        Case {
            name: "no-tounicode",
            file: |part| TEXT.file(part, Vec::new()),
            targets: [&["6.3.8-1"], &["6.2.11.7.2-1"], &["6.2.11.7.2-1"]],
            u: true,
        },
        Case {
            name: "tounicode",
            file: |part| mapped(part, TEXT, "<41> <0041>"),
            targets: [&[], &[], &[]],
            u: true,
        },
        Case {
            name: "tounicode-misses",
            file: |part| mapped(part, TEXT, "<42> <0042>"),
            targets: [&["6.3.8-1"], &["6.2.11.7.2-1"], &["6.2.11.7.2-1"]],
            u: true,
        },
        Case {
            name: "render-3",
            file: |part| {
                Text {
                    content: "/P << /MCID 0 >> BDC BT 3 Tr /F1 12 Tf 10 10 Td (A) Tj ET EMC",
                    ..TEXT
                }
                .file(part, Vec::new())
            },
            targets: [&["6.3.8-1"], &["6.2.11.7.2-1"], &["6.2.11.7.2-1"]],
            u: true,
        },
        Case {
            name: "winansi",
            file: |part| {
                Text {
                    font: "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                           /Encoding /WinAnsiEncoding >>",
                    ..TEXT
                }
                .file(part, Vec::new())
            },
            targets: [&[], &[], &[]],
            u: true,
        },
        Case {
            name: "identity-h",
            file: |part| {
                Text {
                    font: "<< /Type /Font /Subtype /Type0 /BaseFont /Own /Encoding /Identity-H \
                           /DescendantFonts [10 0 R] >>",
                    content: "/P << /MCID 0 >> BDC BT /F1 12 Tf 10 10 Td <0041> Tj ET EMC",
                    ..TEXT
                }
                .file(
                    part,
                    vec![
                        b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Own /CIDSystemInfo \
                          << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                          /CIDToGIDMap /Identity >>"
                            .to_vec(),
                    ],
                )
            },
            targets: [&["6.3.8-1"], &["6.2.11.7.2-1"], &["6.2.11.7.2-1"]],
            u: true,
        },
        Case {
            name: "value-zero",
            file: |part| mapped(part, TEXT, "<41> <0000>"),
            targets: [&[], &["6.2.11.7.2-2"], &["6.2.11.7.2-2"]],
            u: true,
        },
        Case {
            name: "pua",
            file: |part| mapped(part, TEXT, "<41> <E000>"),
            targets: [&[], &["6.2.11.7.3-1"], &["6.2.11.7.3-1"]],
            u: false,
        },
        Case {
            name: "pua-marked",
            file: |part| {
                let text = Text {
                    content: "/Span << /ActualText (A) >> BDC BT /F1 12 Tf 10 10 Td (A) Tj ET EMC",
                    ..TEXT
                };
                mapped(part, text, "<41> <E000>")
            },
            targets: [&[], &[], &[]],
            u: false,
        },
        Case {
            name: "pua-element",
            file: |part| {
                let text = Text {
                    element: "/ActualText (A)",
                    ..TEXT
                };
                mapped(part, text, "<41> <E000>")
            },
            targets: [&[], &[], &[]],
            u: false,
        },
        Case {
            name: "lang-catalog",
            file: |part| {
                mapped(
                    part,
                    Text {
                        catalog: "/Lang (en_US)",
                        ..TEXT
                    },
                    "<41> <0041>",
                )
            },
            targets: [&["6.8.4-1"], &["6.7.4-1"], &["6.7.4-1"]],
            u: false,
        },
        Case {
            name: "lang-digit",
            file: |part| {
                mapped(
                    part,
                    Text {
                        catalog: "/Lang (de-1996)",
                        ..TEXT
                    },
                    "<41> <0041>",
                )
            },
            targets: [&["6.8.4-1"], &[], &[]],
            u: false,
        },
        Case {
            name: "lang-element",
            file: |part| {
                mapped(
                    part,
                    Text {
                        element: "/Lang (123)",
                        ..TEXT
                    },
                    "<41> <0041>",
                )
            },
            targets: [&["6.8.4-1"], &["6.7.4-1"], &["6.7.4-1"]],
            u: false,
        },
        Case {
            name: "lang-named",
            file: |part| {
                mapped(
                    part,
                    Text {
                        resources: "/Properties << /L0 << /Lang (e!) >> >>",
                        content: "/Span /L0 BDC BT /F1 12 Tf 10 10 Td (A) Tj ET EMC",
                        ..TEXT
                    },
                    "<41> <0041>",
                )
            },
            targets: [&["6.8.4-1"], &["6.7.4-1"], &["6.7.4-1"]],
            u: false,
        },
    ]
}

/// Level rules and the identification rule of part `number`.
fn compared(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.8.2.2-1",
            "6.8.3.3-1",
            "6.8.3.4-1",
            "6.8.3.4-2",
            "6.7.11-3",
            "6.3.8-1",
            "6.8.4-1",
        ]
    } else {
        &[
            "6.7.2.2-1",
            "6.7.3.3-1",
            "6.7.3.4-1",
            "6.7.3.4-2",
            "6.7.3.4-3",
            "6.6.4-3",
            "6.2.11.7.2-1",
            "6.2.11.7.2-2",
            "6.2.11.7.3-1",
            "6.7.4-1",
        ]
    }
}

/// Rules of level U (part 2) among [`compared`].
const LEVEL_U: [&str; 3] = ["6.2.11.7.2-1", "6.2.11.7.2-2", "6.6.4-3"];

fn ours(report: &Report, number: u8) -> BTreeSet<String> {
    let rules = compared(number);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect()
}

/// Our verdicts on the compared rules of `file` under `part`: failed rules, or the message
/// of an `unchecked` compared rule.
fn verdict(file: &[u8], part: &'static Part, number: u8) -> BTreeSet<String> {
    let report = report(file, part);
    let unchecked: Vec<&str> = report
        .unchecked
        .iter()
        .map(|item| tail_of(item.rule))
        .filter(|rule| compared(number).contains(rule))
        .collect();
    assert!(
        unchecked.is_empty(),
        "{}: unchecked {unchecked:?}",
        part.name
    );
    ours(&report, number)
}

#[test]
fn our_level_a_verdicts_meet_the_targets() {
    for (number, part, claim) in [(1u8, &A1A, "1"), (2, &A2A, "2"), (3, &A3A, "3")] {
        for case in cases() {
            let mine = verdict(&(case.file)(claim), part, number);
            let target: BTreeSet<String> = case.targets[usize::from(number - 1)]
                .iter()
                .map(|rule| (*rule).to_owned())
                .collect();
            assert_eq!(mine, target, "{} {}", case.name, part.name);
        }
    }
    for case in cases().iter().filter(|case| case.u) {
        let mine = verdict(&(case.file)("2"), &A2U, 2);
        let target: BTreeSet<String> = case.targets[1]
            .iter()
            .filter(|rule| LEVEL_U.contains(rule))
            .map(|rule| (*rule).to_owned())
            .collect();
        assert_eq!(mine, target, "{} {}", case.name, A2U.name);
    }
}

/// E2 (D5, T140): a `ToUnicode` entry to U+FFFE that no shown code uses.
fn unused_fffe() -> Vec<u8> {
    mapped("2", TEXT, "<41> <0041> <42> <FFFE>")
}

#[test]
fn unused_cmap_values_are_judged() {
    for part in [&A2A, &A2U] {
        let mine = verdict(&unused_fffe(), part, 2);
        assert!(mine.contains("6.2.11.7.2-2"), "{}: {mine:?}", part.name);
    }
}

/// Identification by level (D2): a `B` claim under `A2U`, a `U` claim under `A2A`.
fn claims() -> [(&'static str, Vec<u8>, Flavour, &'static Part); 2] {
    [
        (
            "claim-b-under-2u",
            tagged("2", "B", MARKED, "", &["<< /Type /StructElem /S /P >>"]),
            Flavour::A2u,
            &A2U,
        ),
        (
            "claim-u-under-2a",
            tagged("2", "U", MARKED, "", &["<< /Type /StructElem /S /P >>"]),
            Flavour::A2a,
            &A2A,
        ),
    ]
}

#[test]
fn identification_by_level() {
    for (name, file, _, part) in claims() {
        let mine = verdict(&file, part, 2);
        assert!(mine.contains("6.6.4-3"), "{name}: {mine:?}");
    }
}

#[test]
fn verapdf_agrees_on_level_rules() {
    // The veraPDF processes load every core: the time ratios of the bomb tests are taken
    // while they do not run.
    let _serial = TIMING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-levels-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let mut mismatches = Vec::new();
    for (number, flavour, part, claim) in [
        (1u8, Flavour::A1a, &A1A, "1"),
        (2, Flavour::A2a, &A2A, "2"),
        (3, Flavour::A3a, &A3A, "3"),
    ] {
        let dir = root.join(format!("part{number}"));
        std::fs::create_dir_all(&dir).expect("folder");
        let files: Vec<(String, Vec<u8>)> = cases()
            .iter()
            .map(|case| (format!("{}.pdf", case.name), (case.file)(claim)))
            .collect();
        for (name, file) in &files {
            std::fs::write(dir.join(name), file).expect("file");
        }
        let run = vera.validate(&dir, flavour);
        for (name, file) in &files {
            let outcome = run.files.get(name).expect("file outcome");
            compare(name, file, outcome, part, compared(number), &mut mismatches);
        }
    }
    let dir = root.join("part2u");
    std::fs::create_dir_all(&dir).expect("folder");
    let files: Vec<(String, Vec<u8>)> = cases()
        .iter()
        .filter(|case| case.u)
        .map(|case| (format!("{}.pdf", case.name), (case.file)("2")))
        .collect();
    for (name, file) in &files {
        std::fs::write(dir.join(name), file).expect("file");
    }
    std::fs::write(dir.join("unused-fffe.pdf"), unused_fffe()).expect("file");
    let run = vera.validate(&dir, Flavour::A2u);
    for (name, file) in &files {
        let outcome = run.files.get(name).expect("file outcome");
        compare(name, file, outcome, &A2U, &LEVEL_U, &mut mismatches);
    }
    // E2: veraPDF judges shown codes only (T140).
    let outcome = run.files.get("unused-fffe.pdf").expect("file outcome");
    assert!(
        !outcome.failed("6.2.11.7.2", "2"),
        "unused-fffe: veraPDF fails 6.2.11.7.2-2 too: {outcome:?}"
    );
    let dir = root.join("claims");
    for (name, file, flavour, part) in claims() {
        let sub = dir.join(flavour.arg());
        std::fs::create_dir_all(&sub).expect("folder");
        std::fs::write(sub.join(format!("{name}.pdf")), &file).expect("file");
        let run = vera.validate(&sub, flavour);
        let outcome = run.files.get(&format!("{name}.pdf")).expect("outcome");
        compare(name, &file, outcome, part, compared(2), &mut mismatches);
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

fn compare(
    name: &str,
    file: &[u8],
    outcome: &Outcome,
    part: &'static Part,
    rules: &[&str],
    mismatches: &mut Vec<String>,
) {
    assert!(
        matches!(outcome, Outcome::Validated { .. }),
        "{name}: {outcome:?}"
    );
    let number = if rules.contains(&"6.7.11-3") { 1 } else { 2 };
    let mine = verdict(file, part, number);
    for rule in rules {
        let (clause, test) = rule.rsplit_once('-').expect("clause and test");
        let theirs = outcome.failed(clause, test);
        if mine.contains(*rule) != theirs {
            mismatches.push(format!(
                "{name} {} {rule}: ours {}, veraPDF {theirs}",
                part.name,
                mine.contains(*rule)
            ));
        }
    }
}

/// E3: a `/K` back to an ancestor, a 10 000-step `/RoleMap` chain — findings, no hang.
#[test]
fn structure_bombs_end() {
    let back = tagged(
        "2",
        "A",
        MARKED,
        "",
        &[
            "<< /Type /StructElem /S /Document /P 5 0 R /K [7 0 R] >>",
            "<< /Type /StructElem /S /P /P 6 0 R /K [6 0 R 5 0 R] >>",
        ],
    );
    assert!(verdict(&back, &A2A, 2).is_empty());
    let steps = 10_000;
    let mut chain = String::from("/RoleMap << ");
    for step in 0..steps {
        chain.push_str(&format!("/T{step} /T{} ", step + 1));
    }
    chain.push_str(&format!("/T{steps} /P >>"));
    let long = tagged(
        "2",
        "A",
        MARKED,
        &chain,
        &[
            "<< /Type /StructElem /S /Document /P 5 0 R /K [7 0 R] >>",
            "<< /Type /StructElem /S /T0 /P 6 0 R >>",
        ],
    );
    assert!(verdict(&long, &A2A, 2).is_empty());
    // A `/ParentTree` whose `/Kids` names itself: the owner is not found, no hang.
    let cycle = mapped(
        "2",
        Text {
            parents: "<< /Kids [9 0 R] >>",
            element: "/ActualText (A)",
            ..TEXT
        },
        "<41> <E000>",
    );
    assert!(verdict(&cycle, &A2A, 2).contains("6.2.11.7.3-1"));
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// Serializes the bomb tests and the veraPDF test of this file: a time ratio taken while
/// another test loads the machine measures that test (the full run, K9).
static TIMING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The time of our verdict at size `2n` over that at `n`, the least of `cpu_time::ROUNDS`
/// thread-CPU samples per size, the sizes taking turns. Work linear in the file gives about 2;
/// work per item over all items gives about 4. The verdict at `2n` must fail `rule` (the check
/// ran to the end, nothing `unchecked`).
fn assert_linear(
    name: &str,
    make: impl Fn(usize) -> Vec<u8>,
    n: usize,
    part: &'static Part,
    rule: &str,
) {
    let _serial = TIMING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let files = [make(n), make(2 * n)];
    let [small, large] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let (time, mine) = cpu_time::spent(|| verdict(&files[index], part, 2));
        assert!(mine.contains(rule), "{name}: {mine:?}");
        time
    })
    .map(|time| time.as_secs_f64());
    println!("{name}: {small:.3} s at {n}, {large:.3} s at {}", 2 * n);
    assert!(
        large / small < 2.5,
        "{name}: {small:.3} s at {n}, {large:.3} s at {}",
        2 * n
    );
}

/// Item 1 (`unicode.rs`): a range lookup that scans every range below the code. `n` ranges
/// `<0000> <0000>` and `n` distinct two-byte codes above them, none mapped.
fn ranges_bomb(n: usize) -> Vec<u8> {
    let ranges = "<0000> <0000> <0020> ".repeat(n);
    let codes: String = (1..=n).map(|code| format!("{code:04X} ")).collect();
    let cmap = stream(
        "",
        format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Own def \
             1 begincodespacerange <0000> <FFFF> endcodespacerange {n} beginbfrange {ranges} \
             endbfrange endcmap CMapName currentdict /CMap defineresource pop end end"
        )
        .as_bytes(),
    );
    Text {
        font: "<< /Type /Font /Subtype /Type0 /BaseFont /Own /Encoding /Identity-H \
               /DescendantFonts [10 0 R] /ToUnicode 11 0 R >>",
        content: leak(format!("BT /F1 12 Tf 10 10 Td <{codes}> Tj ET")),
        ..TEXT
    }
    .file(
        "2",
        vec![
            b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Own /CIDSystemInfo \
              << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /CIDToGIDMap /Identity >>"
                .to_vec(),
            cmap,
        ],
    )
}

#[test]
fn cmap_range_lookup_is_not_linear_per_code() {
    assert_linear("ranges", ranges_bomb, 10_000, &A2U, "6.2.11.7.2-1");
}

/// Item 2 (`marked.rs`): `/ParentTree` read and scanned again per `/StructParents` key. `n`
/// forms with keys 1..=n, each a sequence with `/MCID 0`; `/Nums` of `n + 1` pairs; the page
/// text maps into the Private Use Area without `/ActualText`.
fn parent_tree_bomb(n: usize) -> Vec<u8> {
    let nums: String = (0..=n).map(|key| format!("{key} [6 0 R] ")).collect();
    let names: String = (1..=n)
        .map(|form| format!("/X{form} {} 0 R ", form + 10))
        .collect();
    let calls: String = (1..=n).map(|form| format!("/X{form} Do ")).collect();
    let forms = (1..=n).map(|form| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /StructParents {form}"),
            b"/P << /MCID 0 >> BDC EMC",
        )
    });
    let font = leak(format!("{OWN_FONT} /ToUnicode 10 0 R >>"));
    let text = Text {
        font,
        parents: leak(format!("<< /Nums [{nums}] >>")),
        resources: leak(format!("/XObject << {names} >>")),
        content: leak(format!("{} {calls}", TEXT.content)),
        ..TEXT
    };
    let mut extras = vec![cmap("<41> <E000>")];
    extras.extend(forms);
    text.file("2", extras)
}

#[test]
fn parent_tree_is_read_once() {
    assert_linear("parent tree", parent_tree_bomb, 2_000, &A2A, "6.2.11.7.3-1");
}

/// Item 3 (`marked.rs`): a named property list copied and its `/Lang` decoded per operator.
/// `n` sequences `/P /L0 BDC … EMC` over one list with a valid `/Lang` of `2n` bytes.
fn property_list_bomb(n: usize) -> Vec<u8> {
    let lang = "a-".repeat(n - 1) + "aa";
    let mapped_font = leak(format!("{OWN_FONT} /ToUnicode 10 0 R >>"));
    Text {
        font: mapped_font,
        resources: leak(format!("/Properties << /L0 << /Lang ({lang}) >> >>")),
        content: leak(format!("{} {}", TEXT.content, "/P /L0 BDC EMC ".repeat(n))),
        ..TEXT
    }
    .file("2", vec![cmap("<41> <E000>")])
}

#[test]
fn property_lists_are_read_once() {
    assert_linear(
        "property lists",
        property_list_bomb,
        10_000,
        &A2A,
        "6.2.11.7.3-1",
    );
}

/// Visible text of a Private Use Area under `/ActualText` beside a hidden form: the text is covered
/// (ISO 19005-2, 6.2.11.7.3), without the cover it is a violation. Catches the second census of the
/// fonts of hidden content that meets the visible text without its marked content.
#[test]
fn covered_text_beside_hidden_content() {
    let font: &'static str = Box::leak(format!("{OWN_FONT} /ToUnicode 10 0 R >>").into_boxed_str());
    let found = |content: &'static str| {
        let text = Text {
            catalog: "/OCProperties << /OCGs [11 0 R] \
                      /D << /Name (d) /Order [11 0 R] /OFF [11 0 R] >> >>",
            font,
            content,
            resources: "/XObject << /X 12 0 R >>",
            ..TEXT
        };
        let hidden = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /OC 11 0 R /Resources << >>",
            b"n",
        );
        let layer = b"<< /Type /OCG /Name (l) >>".to_vec();
        let file = text.file("2", vec![cmap("<41> <E000>"), layer, hidden]);
        let found = report(&file, &A2A).findings;
        found
            .iter()
            .filter(|found| found.rule == "pdfa2:6.2.11.7.3-1")
            .count()
    };
    let covered = "/P << /MCID 0 /ActualText (x) >> BDC BT /F1 12 Tf (A) Tj ET EMC /X Do";
    let bare = "/P << /MCID 0 >> BDC BT /F1 12 Tf (A) Tj ET EMC /X Do";
    assert_eq!((found(covered), found(bare)), (0, 1));
}

/// The rules on Unicode of `file`, by part 2 at level A.
fn unicode_rules(file: &[u8]) -> BTreeSet<&'static str> {
    let findings = report(file, &A2A).findings;
    let rules = findings.iter().map(|finding| tail_of(finding.rule));
    rules.filter(|rule| rule.starts_with("6.2.11.7.")).collect()
}

/// A `ToUnicode` map with its base of `/UseCMap` (ISO 32000-1, 9.10.3). A code takes the value of
/// the map before that of the base; the base alone gives a value too, and a bad one is a violation.
/// Maps that name themselves or each other end. Catches a base that is not read, is read first or
/// is not judged, and a loop.
#[test]
fn a_map_takes_from_its_base_what_it_lacks() {
    let font: &'static str = Box::leak(format!("{OWN_FONT} /ToUnicode 10 0 R >>").into_boxed_str());
    let based = |base: u8, entries: &str| {
        let map = String::from_utf8(cmap(entries)).expect("ASCII");
        map.replacen("<<", &format!("<< /UseCMap {base} 0 R"), 1)
            .into_bytes()
    };
    let rules = |map: Vec<u8>, base: Vec<u8>| {
        unicode_rules(&Text { font, ..TEXT }.file("2", vec![map, base]))
    };
    const NONE: &str = "6.2.11.7.2-1";
    const BAD: &str = "6.2.11.7.2-2";
    const PRIVATE: &str = "6.2.11.7.3-1";
    let other = "<42> <0042>";
    for (map, base, expected) in [
        (other, "<41> <0041>", None),
        ("<41> <0041>", "<41> <E000>", None),
        ("<41> <E000>", "<41> <0041>", Some(PRIVATE)),
        ("<41> <0041>", "<42> <FFFE>", Some(BAD)),
    ] {
        let found = rules(based(11, map), cmap(base));
        assert_eq!(found, expected.into_iter().collect(), "{map} over {base}");
    }
    assert_eq!(
        rules(based(10, other), cmap(other)),
        [NONE].into(),
        "itself"
    );
    let each = rules(based(11, other), based(10, other));
    assert_eq!(each, [NONE].into(), "each other");
}

/// A marked-content sequence ends with its stream (ISO 32000-1, 14.6.1), so the `/ActualText` of
/// one left open covers nothing after it, and what the page opened covers the text after a form.
/// Text of a Private Use Area is a violation where nothing covers it. Catches a cover that leaks
/// out of a form, into an appearance or out of a cell that closed the sequence of the page.
#[test]
fn a_sequence_covers_text_up_to_the_end_of_its_stream() {
    const OPEN: &str = "/Span << /ActualText (x) >> BDC ";
    const SHOW: &str = "BT /F1 12 Tf (A) Tj ET ";
    let fonts = "/Font << /F1 6 0 R >>";
    let found = |content: String, stream: String, annots: &str| {
        let resources = format!(
            "/Resources << {fonts} /XObject << /X 5 0 R >> /Pattern << /P 9 0 R >> >> {annots}"
        );
        let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] \
                    /XStep 9 /YStep 9 /Resources << >>";
        let file = common::content::file(
            "",
            &resources,
            content.as_bytes(),
            vec![
                common::content::form(&format!("/Resources << {fonts} >>"), stream.as_bytes()),
                format!("{OWN_FONT} /ToUnicode 7 0 R >>").into_bytes(),
                cmap("<41> <E000>"),
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AP << /N 5 0 R >> >>"
                    .to_vec(),
                common::content::stream(cell, format!("EMC {OPEN}").as_bytes()),
            ],
        );
        unicode_rules(&file).contains("6.2.11.7.3-1")
    };
    let open = || OPEN.to_owned();
    assert!(found(format!("/X Do {SHOW}"), open(), ""), "after a form");
    let inside = found(format!("{OPEN} /X Do {SHOW} EMC"), open(), "");
    assert!(!inside, "after a form in a sequence");
    let annots = "/Annots [8 0 R]";
    assert!(found(open(), SHOW.to_owned(), annots), "in an appearance");
    let cell = format!("{OPEN} /Pattern cs /P scn 0 0 9 9 re f {SHOW} EMC");
    assert!(found(cell, "n".to_owned(), ""), "after a cell");
}
