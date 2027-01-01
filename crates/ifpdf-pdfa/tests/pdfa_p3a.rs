//! Operators outside Table A.1 of ISO 32000-1, `q` nesting (T43), an explicit `/Resources` (T47),
//! inline image filters (T45) and T27 in stream operands — on synthetics of parts 1–3.
//!
//!
//! Relation 1: the violated P3a-1a rules and T27 = the targets of the case. Relation 2: the same as
//! for veraPDF 1.30.4 (`PDFE_VERAPDF`), except the pairs of T rows (`exceptions`); 'unchecked' is
//! not compared.
mod common;

use std::collections::BTreeSet;

use common::content::{annotated, file, form, page, part_number, rep, report, stream, tail_of};
use common::verapdf::verapdf_utc;
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Level, Options, Part, Report, Status};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check, check_bytes};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

/// A group of rules of the case; the id tail is by part.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum G {
    /// An operator outside Table A.1.
    Op,
    /// `q` deeper than 28.
    Q,
    /// No own `/Resources` with references (parts 2/3).
    Res,
    /// An inline image filter.
    Inl,
    /// An odd hexadecimal string.
    HexOdd,
    /// A character outside the hexadecimal ones.
    HexBad,
    /// An integer out of range.
    Int,
    /// A real out of range (part 1 > 32,767, parts 2/3 > 3.403·10³⁸).
    Real,
    /// A string longer than the limit (part 1 65,535, parts 2/3 32,767).
    Str,
    /// A name longer than 127 bytes.
    Name,
    /// An array of more than 8,191 elements (part 1 only).
    Arr,
    /// A dictionary of more than 4,095 pairs (part 1 only).
    Dict,
    /// A real closer to 0 than 1.175·10⁻³⁸ (parts 2/3 only).
    Small,
}

fn tail(group: G, number: u8) -> Option<&'static str> {
    let one = number == 1;
    Some(match group {
        G::Op if one => "6.2.10-1",
        G::Op => "6.2.2-1",
        G::Q if one => "6.1.12-8",
        G::Q => "6.1.13-8",
        G::Res if one => return None,
        G::Res => "6.2.2-2",
        G::Inl if one => "6.1.10-2",
        G::Inl => "6.1.10-1",
        G::HexOdd => "6.1.6-1",
        G::HexBad => "6.1.6-2",
        G::Int if one => "6.1.12-1",
        G::Int => "6.1.13-1",
        G::Real if one => "6.1.12-2",
        G::Real => "6.1.13-2",
        G::Str if one => "6.1.12-3",
        G::Str => "6.1.13-3",
        G::Name if one => "6.1.12-4",
        G::Name => "6.1.13-4",
        G::Arr if one => "6.1.12-5",
        G::Dict if one => "6.1.12-6",
        G::Arr | G::Dict => return None,
        G::Small if one => return None,
        G::Small => "6.1.13-5",
    })
}

/// The T27 rules of the part (tails): hexadecimal strings and the token limits of row 10.
fn t27(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.6-1", "6.1.6-2", "6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4", "6.1.12-5",
            "6.1.12-6",
        ]
    } else {
        &[
            "6.1.6-1", "6.1.6-2", "6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4", "6.1.13-5",
        ]
    }
}

struct Case {
    name: &'static str,
    file: Vec<u8>,
    /// Groups by parts 1, 2, 3.
    groups: [Vec<G>; 3],
}

fn all(groups: &[G]) -> [Vec<G>; 3] {
    [groups.to_vec(), groups.to_vec(), groups.to_vec()]
}

/// A Type 3 font (5) with glyphs `a` (6) and `b` (7); `dict` is an addition to the font dictionary;
/// only `a` is shown on the page.
fn type3(dict: &str, a: &[u8], b: &[u8]) -> Vec<u8> {
    page(
        "/Font << /T3 5 0 R >>",
        b"BT /T3 12 Tf (a) Tj ET",
        vec![
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R /b 7 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a /b] >> /FirstChar 97 \
                 /LastChar 98 /Widths [1000 1000] {dict} >>"
            )
            .into_bytes(),
            stream("", a),
            stream("", b),
        ],
    )
}

/// LZW (EarlyChange 1) of one byte 0: codes 256, 0, 257 of 9 bits each.
const LZW_ZERO: &[u8] = b"\x80\x00\x20\x20";

fn inline(filter: &str, data: &[u8]) -> Vec<u8> {
    let mut content = format!("BI /W 1 /H 1 /CS /G /BPC 8 {filter} ID ").into_bytes();
    content.extend_from_slice(data);
    content.extend_from_slice(b"\nEI");
    content
}

fn cases() -> Vec<Case> {
    let q = |n: usize| format!("{}{}", rep("q", n), rep("Q", n)).into_bytes();
    let mut list = vec![
        // T43.
        Case {
            name: "q28",
            file: page("", &q(28), vec![]),
            groups: all(&[]),
        },
        Case {
            name: "q29",
            file: page("", &q(29), vec![]),
            groups: all(&[G::Q]),
        },
        Case {
            name: "q20_form_q10",
            file: page(
                "/XObject << /F 5 0 R >>",
                format!("{}/F Do {}", rep("q", 20), rep("Q", 20)).as_bytes(),
                vec![form("/Resources << >>", &q(10))],
            ),
            groups: all(&[]),
        },
        Case {
            name: "q15_two_parts",
            file: file(
                "",
                "/Resources << >> /Contents [4 0 R 5 0 R]",
                rep("q", 15).as_bytes(),
                vec![stream(
                    "",
                    format!("{}{}", rep("q", 15), rep("Q", 30)).as_bytes(),
                )],
            ),
            groups: all(&[G::Q]),
        },
        Case {
            name: "form_q29_no_do",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"0 g",
                vec![form("/Resources << >>", &q(29))],
            ),
            groups: all(&[]),
        },
        Case {
            name: "extra_q_before_q29",
            file: page("", format!("Q Q {}", rep("q", 29)).as_bytes(), vec![]),
            groups: all(&[G::Q]),
        },
        // T47.
        Case {
            name: "pages_resources_gs",
            file: file(
                "/Resources << /ExtGState << /G0 << /CA 1 >> >> >>",
                "",
                b"/G0 gs",
                vec![],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "form_no_resources_do",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form("", b"/X Do")],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "form_no_resources_rg",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form("", b"1 0 0 rg 0 0 10 10 re f")],
            ),
            groups: all(&[]),
        },
        Case {
            name: "form_no_resources_scn",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form("", b"/Pattern cs /P0 scn 0 0 10 10 re f")],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "form_no_resources_bdc",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form("", b"/OC /oc1 BDC EMC")],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "form_no_resources_inline_cs",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form("", b"BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \x00\nEI")],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "type3_no_resources_shown_gs",
            file: type3("", b"1000 0 d0 /G0 gs", b"1000 0 d0"),
            groups: all(&[G::Res]),
        },
        Case {
            name: "type3_no_resources_unshown_gs",
            file: type3("", b"1000 0 d0", b"1000 0 d0 /G0 gs"),
            groups: all(&[G::Res]),
        },
        Case {
            name: "annotation_no_resources_gs",
            file: annotated(
                "/Subtype /Square /F 4",
                "6 0 R",
                vec![form("", b"/G0 gs 0 0 10 10 re f")],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "button_off_no_resources_do",
            file: annotated(
                "/Subtype /Widget /FT /Btn /F 4 /AS /On /T (b)",
                "<< /On 6 0 R /Off 7 0 R >>",
                vec![form("/Resources << >>", b"0 g"), form("", b"/X Do")],
            ),
            groups: all(&[G::Res]),
        },
        Case {
            name: "form_own_resources_missing_name",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form("/Resources << >>", b"/X Do")],
            ),
            groups: all(&[]),
        },
        // Operators.
        Case {
            name: "ps",
            file: page("", b"(x) PS", vec![]),
            groups: all(&[G::Op]),
        },
        Case {
            name: "ps_in_bx",
            file: page("", b"BX (x) PS EX", vec![]),
            groups: all(&[G::Op]),
        },
        Case {
            name: "unknown_in_bx",
            file: page("", b"BX 1 2 foo EX", vec![]),
            groups: all(&[G::Op]),
        },
        Case {
            name: "bx_without_ex",
            file: page("", b"BX 0 g", vec![]),
            groups: all(&[]),
        },
        Case {
            name: "stream_endobj_words",
            file: page("", b"0 g stream endobj", vec![]),
            groups: all(&[G::Op]),
        },
        // T45.
        Case {
            name: "inline_lzw",
            file: page("", &inline("/F /LZW", LZW_ZERO), vec![]),
            groups: all(&[G::Inl]),
        },
        Case {
            name: "inline_ahx_lzw",
            file: page("", &inline("/F [/AHx /LZW]", b"80002020>"), vec![]),
            groups: all(&[G::Inl]),
        },
        Case {
            name: "inline_foo",
            file: page("", &inline("/F /Foo", b"\x00"), vec![]),
            groups: [vec![], vec![G::Inl], vec![G::Inl]],
        },
        // T27.
        Case {
            name: "hex_odd_operand",
            file: page("", b"/Span << /ActualText <ABC> >> BDC EMC", vec![]),
            groups: all(&[G::HexOdd]),
        },
        Case {
            name: "hex_odd_inline_dict",
            file: page("", &inline("/Foo <ABC>", b"\x00"), vec![]),
            groups: all(&[G::HexOdd]),
        },
        Case {
            name: "hex_bad_operand",
            file: page("", b"/Span << /ActualText <AXBC> >> BDC EMC", vec![]),
            groups: all(&[G::HexBad]),
        },
        Case {
            name: "int_big",
            file: page("", b"1 0 0 1 3000000000 0 cm", vec![]),
            groups: all(&[G::Int]),
        },
        Case {
            name: "real_40000",
            file: page("", b"1 0 0 1 40000.5 0 cm", vec![]),
            groups: [vec![G::Real], vec![], vec![]],
        },
        Case {
            name: "real_huge",
            file: page(
                "",
                format!("1 0 0 1 4{}.5 0 cm", "0".repeat(38)).as_bytes(),
                vec![],
            ),
            groups: all(&[G::Real]),
        },
        Case {
            name: "string_32768",
            file: page(
                "",
                format!("/Span << /ActualText ({}) >> BDC EMC", "x".repeat(32_768)).as_bytes(),
                vec![],
            ),
            groups: [vec![], vec![G::Str], vec![G::Str]],
        },
        Case {
            name: "string_65536",
            file: page(
                "",
                format!("/Span << /ActualText ({}) >> BDC EMC", "x".repeat(65_536)).as_bytes(),
                vec![],
            ),
            groups: all(&[G::Str]),
        },
        Case {
            name: "array_8192",
            file: page(
                "",
                format!("/Span << /Foo [{}] >> BDC EMC", "0 ".repeat(8_192)).as_bytes(),
                vec![],
            ),
            groups: [vec![G::Arr], vec![], vec![]],
        },
        Case {
            name: "dict_4096",
            file: page(
                "",
                format!(
                    "/Span << {} >> BDC EMC",
                    (0..4_096)
                        .map(|key| format!("/K{key} 0 "))
                        .collect::<String>()
                )
                .as_bytes(),
                vec![],
            ),
            groups: [vec![G::Dict], vec![], vec![]],
        },
        Case {
            name: "real_tiny",
            file: page(
                "",
                format!("1 0 0 1 0.{}1 0 cm", "0".repeat(45)).as_bytes(),
                vec![],
            ),
            groups: [vec![], vec![G::Small], vec![G::Small]],
        },
        // The tail `ID…EI` is not tokens: `<A(` is image data.
        Case {
            name: "inline_tail_not_lexed",
            file: page("", b"BI /W 3 /H 1 /CS /G /BPC 8 ID <A(\nEI 0 g", vec![]),
            groups: all(&[]),
        },
        // `EIQ` is read as `EI Q` and is one operator outside Table A.1; an operand right after
        // `EI` starts a token of its own.
        Case {
            name: "inline_ei_glued",
            file: page("", b"q BI /W 1 /H 1 /CS /G /BPC 8 ID AEIQ", vec![]),
            groups: all(&[G::Op]),
        },
        Case {
            name: "inline_ei_and_an_operand",
            file: page("", b"BI /W 1 /H 1 /CS /G /BPC 8 ID AEI[] 0 d", vec![]),
            groups: all(&[]),
        },
        Case {
            name: "name_128",
            file: page("", format!("/{} MP", "a".repeat(128)).as_bytes(), vec![]),
            groups: all(&[G::Name]),
        },
        // T46.
        Case {
            name: "type3_unshown_ps",
            file: type3("/Resources << >>", b"1000 0 d0", b"1000 0 d0 (x) PS"),
            groups: all(&[G::Op]),
        },
        Case {
            name: "button_off_ps",
            file: annotated(
                "/Subtype /Widget /FT /Btn /F 4 /AS /On /T (b)",
                "<< /On 6 0 R /Off 7 0 R >>",
                vec![
                    form("/Resources << >>", b"0 g"),
                    form("/Resources << >>", b"(x) PS"),
                ],
            ),
            groups: all(&[G::Op]),
        },
        Case {
            name: "smask_form_q29",
            file: page(
                "/ExtGState << /GS0 << /SMask << /S /Alpha /G 5 0 R >> >> >>",
                b"/GS0 gs 0 0 10 10 re f",
                vec![form(
                    "/Resources << >> /Group << /S /Transparency /CS /DeviceGray >>",
                    &q(29),
                )],
            ),
            groups: all(&[G::Q]),
        },
        // A non-printed annotation is judged too.
        Case {
            name: "hidden_annotation_ps",
            file: annotated(
                "/Subtype /Square /F 0",
                "6 0 R",
                vec![form("/Resources << >>", b"(x) PS")],
            ),
            groups: all(&[G::Op]),
        },
        // T3: a form without `Do`.
        Case {
            name: "unused_form_ps",
            file: page(
                "/XObject << /F 5 0 R >>",
                b"0 g",
                vec![form("/Resources << >>", b"(x) PS")],
            ),
            groups: all(&[]),
        },
    ];
    // Part 1 without 6.2.2-2: its `Res` group is empty.
    for case in &mut list {
        case.groups[0].retain(|group| *group != G::Res);
    }
    list
}

/// The compared rules of the part: P3a-1a (checked) and T27 (tails).
fn compared(part: &'static Part) -> Vec<&'static str> {
    let number = part_number(part);
    let mut out: Vec<&'static str> = RULES
        .iter()
        .filter(|entry| entry.landing == "P3a-1a" && entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect();
    out.extend(t27(number));
    out
}

/// Our violated compared rules (tails), without 'unchecked'.
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = compared(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect()
}

fn expected(case: &Case, index: usize) -> BTreeSet<String> {
    let number = u8::try_from(index + 1).unwrap();
    let rules = compared(PARTS[index]);
    case.groups[index]
        .iter()
        .filter_map(|group| tail(*group, number))
        .filter(|rule| rules.contains(rule))
        .map(str::to_owned)
        .collect()
}

/// Cases where `each_operator` refuses on an operand (`Unsupported`).
const BROKEN: [&str; 1] = ["hex_bad_operand"];

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.file, part);
            let mine = ours(&report, part);
            let want = expected(&case, index);
            let unchecked: Vec<&str> = report
                .unchecked
                .iter()
                .map(|item| tail_of(item.rule))
                .filter(|rule| compared(part).contains(rule))
                .collect();
            // An operand parse error (`Unsupported`): the P3a-1a rules of the stream are
            // 'unchecked' (`File`), T27 judges the stream.
            let broken: Vec<&str> = if BROKEN.contains(&case.name) {
                compared(part)
                    .into_iter()
                    .filter(|rule| !t27(part_number(part)).contains(rule))
                    .collect()
            } else {
                Vec::new()
            };
            if mine != want || unchecked != broken {
                wrong.push(format!(
                    "{} {}: ours {mine:?}, target {want:?}, unchecked {unchecked:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Pairs 'case, part, rule' where veraPDF diverges by a T row.
fn exceptions() -> Vec<(&'static str, u8, &'static str, &'static str)> {
    let mut out = Vec::new();
    // T48: veraPDF 1.30.4 judges 6.2.2-2 only for a page without its own `/Resources`.
    for name in [
        "form_no_resources_do",
        "form_no_resources_scn",
        "form_no_resources_bdc",
        "form_no_resources_inline_cs",
        "type3_no_resources_shown_gs",
        "type3_no_resources_unshown_gs",
        "annotation_no_resources_gs",
        "button_off_no_resources_do",
    ] {
        for part in [2, 3] {
            out.push((name, part, "6.2.2-2", "Т48"));
        }
    }
    // T49: veraPDF does not judge the content of the soft mask form `/G`.
    out.push(("smask_form_q29", 1, "6.1.12-8", "Т49"));
    for part in [2, 3] {
        out.push(("smask_form_q29", part, "6.1.13-8", "Т49"));
    }
    // veraPDF ends the image at `EIQ` and gives no finding. By ISO 32000-1 7.2 it is one token, an
    // operator outside Table A.1 (ISO 19005-2, 6.2.2).
    for (part, rule) in [(1, "6.2.10-1"), (2, "6.2.2-1"), (3, "6.2.2-1")] {
        out.push(("inline_ei_glued", part, rule, "EIQ"));
    }
    out
}

//
const MEASURED: [&str; 6] = ["6.1.6", "6.1.10", "6.1.12", "6.1.13", "6.2.2", "6.2.10"];

#[test]
fn verapdf_agrees_on_p3a_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p3a-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let exceptions = exceptions();
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (index, (flavour, part)) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = root.join(format!("part{}", index + 1));
        std::fs::create_dir_all(&dir).expect("folder");
        for (number, case) in cases.iter().enumerate() {
            std::fs::write(dir.join(format!("{number}.pdf")), &case.file).expect("file");
        }
        let run = vera.validate(&dir, flavour);
        let n = u8::try_from(index + 1).unwrap();
        for (number, case) in cases.iter().enumerate() {
            let outcome = run
                .files
                .get(&format!("{number}.pdf"))
                .expect("outcome of the file");
            let measured: Vec<String> = match outcome {
                Outcome::Validated { rules, .. } => rules
                    .iter()
                    .filter(|rule| rule.status == "failed" && MEASURED.contains(&&*rule.clause))
                    .map(|rule| format!("{}-{}", rule.clause, rule.test))
                    .collect(),
                other => vec![format!("{other:?}")],
            };
            println!(
                "veraPDF {} {}: {}",
                part.name,
                case.name,
                measured.join(" ")
            );
            let report = report(&case.file, part);
            let mine_all = ours(&report, part);
            for rule in compared(part) {
                if report
                    .unchecked
                    .iter()
                    .any(|item| tail_of(item.rule) == rule)
                {
                    continue;
                }
                let (clause, test) = rule.rsplit_once('-').expect("clause and number");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(rule);
                pairs += 1;
                let excused = exceptions
                    .iter()
                    .any(|(name, part, r, _)| *name == case.name && *part == n && *r == rule);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {rule}: ours {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {rule}: the exception is not needed",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "P3a-1a: 'file, rule' pairs {pairs}, divergences {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "divergences from veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// A check of part 2 with limits `limits` (by default `None`) and its time in seconds.
fn timed_check(bytes: Vec<u8>, limits: Option<ifpdf_conform::Limits>) -> (Report, f64) {
    let options = Options {
        part: Some(&A2B),
        limits: limits.unwrap_or_default(),
    };
    let start = std::time::Instant::now();
    let report = check_bytes(Bytes::from(bytes), &options).expect("check");
    (report, start.elapsed().as_secs_f64())
}

fn unchecked_cause(report: &Report, rule: &str) -> Option<ifpdf_conform::Cause> {
    report
        .unchecked
        .iter()
        .find(|item| item.rule == rule)
        .map(|item| item.cause)
}

/// Check 6: a stream of 10⁶ unknown operators — one finding per rule.
#[test]
fn unknown_operator_bomb_gives_one_finding() {
    let (report, seconds) = timed_check(page("", "x ".repeat(1_000_000).as_bytes(), vec![]), None);
    let found = report
        .findings
        .iter()
        .filter(|finding| finding.rule == "pdfa2:6.2.2-1")
        .count();
    println!("10⁶ unknown operators: {seconds:.3} s, findings 6.2.2-1 {found}");
    assert_eq!(found, 1);
}

/// Check 6: Type 3 with 10⁴ Flate-over-Flate bomb glyphs, one is shown — decompression counts in
/// the common budget, the lexis rules are 'unchecked' (`Engine`), no hang.
#[test]
fn type3_charproc_bombs_are_bounded() {
    let inner = ifpdf_cos::testing::zlib(&vec![b' '; 8 << 20]);
    let outer = ifpdf_cos::testing::zlib(&inner);
    let count = 10_000usize;
    let procs: String = (0..count)
        .map(|index| format!("/g{index} {} 0 R ", 6 + index))
        .collect();
    let mut extras = vec![
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {procs} >> \
             /Encoding << /Type /Encoding /Differences [97 /g0] >> /FirstChar 97 \
             /LastChar 97 /Widths [1000] /Resources << >> >>"
        )
        .into_bytes(),
    ];
    for _ in 0..count {
        extras.push(stream("/Filter [/FlateDecode /FlateDecode]", &outer));
    }
    let bytes = page("/Font << /T3 5 0 R >>", b"BT /T3 12 Tf (a) Tj ET", extras);
    let mut limits = ifpdf_conform::Limits::default();
    limits.ceiling.decoded = 64 << 20;
    let (report, seconds) = timed_check(bytes, Some(limits));
    println!("10⁴ glyph bombs: {seconds:.3} s");
    assert_eq!(
        unchecked_cause(&report, "pdfa2:6.2.2-1"),
        Some(ifpdf_conform::Cause::Engine)
    );
    // One entry per pair 'rule, cause', not per stream.
    let records = report
        .unchecked
        .iter()
        .filter(|item| item.rule == "pdfa2:6.2.2-1")
        .count();
    assert_eq!(records, 1);
    assert!(seconds < 60.0, "{seconds}");
}

//
//
//
#[test]
fn content_bracket_bomb_is_bounded() {
    let data = ifpdf_cos::testing::zlib(&vec![b'['; 16 << 20]);
    let bytes = file(
        "",
        "/Resources << >> /Contents 5 0 R",
        b"",
        vec![stream("/Filter /FlateDecode", &data)],
    );
    let (report, seconds) = timed_check(bytes, None);
    println!("16 MiB [: {seconds:.3} s");
    for rule in t27(2) {
        assert!(
            unchecked_cause(&report, &format!("pdfa2:{rule}")).is_some(),
            "{rule}"
        );
    }
    assert!(seconds < 60.0, "{seconds}");
}

/// Check 6: a pattern cycle — no panics and no hang. The census skips a repeat of an area and does
/// not refuse: the pattern cell is in the list and passed the lexis once, the rules are decided,
/// no false findings.
#[test]
fn pattern_cycle_is_bounded() {
    let paint = b"/Pattern cs /P0 scn 0 0 10 10 re f";
    let bytes = page(
        "/Pattern << /P0 5 0 R >>",
        paint,
        vec![stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
             /XStep 10 /YStep 10 /Resources << /Pattern << /P0 5 0 R >> >>",
            paint,
        )],
    );
    let (report, seconds) = timed_check(bytes, None);
    println!(
        "pattern cycle: {seconds:.3} s, 6.2.2-1 unchecked: {:?}",
        unchecked_cause(&report, "pdfa2:6.2.2-1")
    );
    assert_eq!(unchecked_cause(&report, "pdfa2:6.2.2-1"), None);
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.2.2-1" || finding.rule == "pdfa2:6.2.2-2")
    );
    assert!(seconds < 10.0, "{seconds}");
}

/// Check 6: a chain of forms deeper than `Limits::depth` — no panics, the page rules are
/// 'unchecked' (`Engine`).
#[test]
fn form_depth_beyond_limit_is_unchecked() {
    let depth = ifpdf_conform::Limits::default().content.depth + 10;
    let mut extras = Vec::new();
    for index in 0..depth {
        extras.push(form(
            &format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + index),
            if index + 1 < depth { b"/F Do" } else { b"0 g" },
        ));
    }
    let bytes = page("/XObject << /F 5 0 R >>", b"/F Do", extras);
    let (report, seconds) = timed_check(bytes, None);
    println!("form depth {depth}: {seconds:.3} s");
    assert_eq!(
        unchecked_cause(&report, "pdfa2:6.2.2-1"),
        Some(ifpdf_conform::Cause::Engine)
    );
}

/// Non-interference (check 7): the check does not change the document — no edits in the storage, no
/// new numbers, the catalog is the same; on every P3a-1a case, all parts.
#[test]
fn check_does_not_change_the_document() {
    let fingerprint = |doc: &Document| {
        let store = doc.store();
        (
            store.changed().count(),
            store.next_id(),
            doc.catalog().clone(),
        )
    };
    for case in cases() {
        let doc =
            Document::open(Bytes::from(case.file.clone()), &Limits::default()).expect("opens");
        let before = fingerprint(&doc);
        for part in PARTS {
            let options = Options {
                part: Some(part),
                ..Options::default()
            };
            check(&doc, &options).expect("check");
            assert_eq!(fingerprint(&doc), before, "{} {}", case.name, part.name);
        }
    }
}

/// Determinism (check 7): two checks in one process and two processes give one report on every
/// P3a-1a case, all parts. Only the report lines (label `REPORT`) are compared, without the libtest
/// service output of the child process.
#[test]
fn reports_are_deterministic() {
    const CHILD: &str = "PDFE_PDFA_P3A_CHILD";
    const REPORT: &str = "отчёт: ";
    let reports = || -> Vec<String> {
        let mut out = Vec::new();
        for case in cases() {
            for part in PARTS {
                out.push(format!(
                    "{REPORT}{} {} {:?}",
                    case.name,
                    part.name,
                    report(&case.file, part)
                ));
            }
        }
        out
    };
    if std::env::var_os(CHILD).is_some() {
        for line in reports() {
            println!("{line}");
        }
        return;
    }
    let here = reports();
    assert_eq!(here, reports());
    let exe = std::env::current_exe().expect("test");
    let run = || {
        let output = std::process::Command::new(&exe)
            .args(["--exact", "reports_are_deterministic", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("child process");
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        stdout
            .lines()
            .filter(|line| line.starts_with(REPORT))
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    let first = run();
    assert_eq!(first.len(), here.len());
    assert_eq!(first, run());
    assert_eq!(first, here);
}

/// Check 2: `full.pdf` (`common::full`) — there are no findings and no 'unchecked' by the P3a-1a
/// and T27 rules in any part (the `full` list of `pdfa_p2a` has no P3a-1a rules).
#[test]
fn full_pdf_has_no_p3a_findings() {
    for part in PARTS {
        let report = report(&common::full(), part);
        assert!(ours(&report, part).is_empty(), "{}", part.name);
        let unchecked: Vec<&str> = report
            .unchecked
            .iter()
            .map(|item| tail_of(item.rule))
            .filter(|rule| compared(part).contains(rule))
            .collect();
        assert!(unchecked.is_empty(), "{}: {unchecked:?}", part.name);
    }
}
