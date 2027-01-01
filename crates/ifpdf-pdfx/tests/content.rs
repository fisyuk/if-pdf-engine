//! Content of P4 (design "P4", "Checks"): operators (15930-7 §6.19), `ri` and inline images
//! (§6.23, 6.8), limits (§6.25, tab. C.1) and the receiver (printing class, unreadable
//! annotations). Pairs — Principle (a).
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{
    Base, PAINTED, VeraCase, paint, painted, stream, swap, tint, verapdf_agrees, widget_gs,
};

const UNKNOWN_OPERATOR: &str = "pdfx.content.unknown_operator";
const BX: &str = "pdfx.content.bx";
const INTENT: &str = "pdfx.intent";
const FILTER: &str = "pdfx.filter.allowed";
const DEVICE_SPACE: &str = "pdfx.color.device_space";
const INTEGER: &str = "pdfx.limits.integer";
const REAL: &str = "pdfx.limits.real";
const STRING: &str = "pdfx.limits.string";
const NAME: &str = "pdfx.limits.name";
const Q_DEPTH: &str = "pdfx.limits.q_depth";
const DEVICEN: &str = "pdfx.limits.devicen";
const CID: &str = "pdfx.limits.cid";

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

/// Pair: E_r = rules with an `error` in the mutation minus those of the base.
#[track_caller]
fn pair(base: &Base, expected: &[&str], mutate: impl Fn(&mut Base)) -> Report {
    let before = base.report(Some(&X4));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(&X4));
    let diff: BTreeSet<&str> = errors(&after)
        .difference(&errors(&before))
        .copied()
        .collect();
    assert_eq!(
        diff,
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
    after
}

/// [`painted`] with `extra` content after its own.
fn content(extra: &str) -> impl Fn(&mut Base) + '_ {
    move |m| paint(m, &format!("{PAINTED} {extra}"))
}

#[test]
fn operators() {
    let base = painted();
    let report = pair(&base, &[UNKNOWN_OPERATOR], content("BX zz EX"));
    assert_eq!(
        report
            .findings
            .iter()
            .filter(|f| f.rule == BX && f.level == Level::Warning)
            .count(),
        1
    );
    // Every operator of tab. A.1 that the content uses is known.
    pair(&base, &[], content("q 1 w [] 0 d 0 j 0 J 4 M Q"));
}

#[test]
fn intents_and_inline_images() {
    let base = painted();
    pair(&base, &[INTENT], content("/Foo ri"));
    pair(&base, &[], content("/Perceptual ri"));
    let image = |dict: &str| format!("BI /W 1 /H 1 /CS /G /BPC 8 {dict} ID 00> EI");
    pair(&base, &[INTENT], content(&image("/F /AHx /Intent /Bar")));
    // Tab. 4.44 abbreviations are expanded: `/Fl` is FlateDecode, `/LZW` is not allowed.
    pair(&base, &[FILTER], content(&image("/F /LZW")));
    pair(&base, &[], content(&image("/F /AHx")));
    pair(&base, &[], content(&image("/F [/Fl /AHx]")));
    // `EIQ` is read as `EI Q` and is one operator outside tab. A.1.
    let glued = format!("q {}Q", image("/F /AHx"));
    let report = pair(&base, &[UNKNOWN_OPERATOR], content(&glued));
    assert!(report.findings.iter().any(|f| f.text.contains("EIQ")));
    // In the appearance of a Widget with Print (non-printing in X-4, 6.2): nothing.
    pair(&widget_gs(), &[], |m| {
        m.extra[1] = stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", "/Foo ri")
    });
}

/// Limits of tab. C.1 (T16): at the limit no finding, one past it a finding.
#[track_caller]
fn limit(rule: &str, at: &str, past: &str) {
    let base = painted();
    pair(&base, &[], content(at));
    pair(&base, &[rule], content(past));
}

#[test]
fn limits() {
    limit(INTEGER, "[2147483647] 0 d", "[2147483648] 0 d");
    limit(INTEGER, "[-2147483648] 0 d", "[-2147483649] 0 d");
    let max = format!("{}.0", "3403".to_string() + &"0".repeat(35));
    let over = format!("{}.0", "3404".to_string() + &"0".repeat(35));
    limit(REAL, &format!("[{max}] 0 d"), &format!("[{over}] 0 d"));
    // Strings count after escapes: 32 767 bytes written with 30 000 `\101` escapes.
    let at = format!("{}{}", "\\101".repeat(30_000), "a".repeat(2_767));
    let past = format!("{at}a");
    limit(
        STRING,
        &format!("/X << /S ({at}) >> BDC EMC"),
        &format!("/X << /S ({past}) >> BDC EMC"),
    );
    // Names count after `#xx`: 127 bytes, one of them written as `#41`.
    let at = format!("#41{}", "a".repeat(126));
    limit(NAME, &format!("/{at} BMC EMC"), &format!("/{at}a BMC EMC"));
}

#[test]
fn q_depth() {
    // The stack of the page with its forms: 14 on the page and 14 or 15 in a form.
    let with = |inner: usize| {
        move |m: &mut Base| {
            swap(
                &mut m.page,
                "/ExtGState",
                "/XObject << /Fm0 15 0 R >> /ExtGState",
            );
            m.extra.push(stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
                &format!("{}{}", "q ".repeat(inner), "Q ".repeat(inner)),
            ));
            paint(
                m,
                &format!("{PAINTED} {}/Fm0 Do {}", "q ".repeat(14), "Q ".repeat(14)),
            );
        }
    };
    let base = painted();
    pair(&base, &[], with(14));
    pair(&base, &[Q_DEPTH], with(15));
}

#[test]
fn devicen() {
    let with = |n: usize| {
        move |m: &mut Base| {
            let names: String = (0..n).map(|i| format!("/Spot{i} ")).collect();
            let colorants: String = (0..n)
                .map(|i| format!("/Spot{i} [/Separation /Spot{i} /DeviceCMYK 11 0 R] "))
                .collect();
            swap(
                &mut m.page,
                "/ColorSpace << ",
                &format!(
                    "/ColorSpace << /Big [/DeviceN [{names}] /DeviceCMYK 15 0 R \
                     << /Colorants << {colorants}>> >>] "
                ),
            );
            m.extra.push(tint(n));
            paint(
                m,
                &format!("{PAINTED} /Big cs {}sc 0 0 1 1 re f", "1 ".repeat(n)),
            );
        }
    };
    let base = painted();
    pair(&base, &[], with(32));
    pair(&base, &[DEVICEN], with(33));
}

#[test]
fn cid() {
    // A Type0 font with a four-byte code space mapping code n to CID n: CID 65 535 is the
    // limit.
    let with = |code: &'static str| move |m: &mut Base| cid_font(m, code);
    let base = painted();
    pair(&base, &[], with("0000FFFF"));
    pair(&base, &[CID], with("00010000"));
}

/// Type0 font `/F0` (15) with the four-byte CMap 16 mapping code n to CID n; the page shows
/// `<code>`.
fn cid_font(m: &mut Base, code: &str) {
    swap(
        &mut m.page,
        "/ExtGState",
        "/Font << /F0 15 0 R >> /ExtGState",
    );
    m.extra.push(
        "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding 16 0 R \
             /DescendantFonts [<< /Type /Font /Subtype /CIDFontType0 /BaseFont /X \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /DW 1000 >>] >>"
            .to_string(),
    );
    m.extra.push(stream(
        "/Type /CMap /CMapName /Four /CIDSystemInfo << /Registry (Adobe) \
             /Ordering (Identity) /Supplement 0 >>",
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
             /CMapName /Four def 1 begincodespacerange <00000000> <FFFFFFFF> \
             endcodespacerange 1 begincidrange <00000000> <0001FFFF> 0 endcidrange \
             endcmap CMapName currentdict /CMap defineresource pop end end",
    ));
    // Rendering mode 3: the font is not embedded, and X-4 exempts a font shown only
    // invisibly (6.5.1, stage C); codes shown count all the same (T16).
    paint(m, &format!("{PAINTED} BT /F0 1 Tf 3 Tr <{code}> Tj ET"));
}

#[test]
fn unreadable_annotations() {
    // A Widget without `/FT` and `/T` makes the annotation list unreadable; it is not a
    // printing appearance (T2), so the page is still checked.
    let broken = "<< /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 4 >>";
    let report = pair(&painted(), &[DEVICE_SPACE], |m| {
        m.page.push_str(" /Annots [15 0 R]");
        m.extra.push(broken.to_string());
        paint(m, &format!("{PAINTED} 1 0 0 rg 0 0 1 1 re f"));
    });
    assert!(
        report.unchecked.iter().all(|u| u.rule != DEVICE_SPACE),
        "{:#?}",
        report.unchecked
    );
    // With a TrapNet beside it, the printing appearance cannot be run: `unchecked` `File`.
    let mut both = painted();
    both.page.push_str(" /Annots [15 0 R 8 0 R]");
    both.extra.push(broken.to_string());
    let report = both.report(Some(&X4));
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.rule == DEVICE_SPACE && u.cause == Cause::File),
        "{:#?}",
        report.unchecked
    );
    // The object count does not depend on the census.
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| u.rule != "pdfx.limits.objects"),
        "{:#?}",
        report.unchecked
    );
}

/// Pairs of P4 with veraPDF `--flavour 2b` (Principle (d), `requirements.md` section 8): the
/// violation is in the page content of [`painted`]. `limits.objects` (6.1.13-7) has no synthetic
/// file (8 388 608 objects). `q_depth` is on the page only: veraPDF 1.30.4 counts the nesting per
/// content stream (page 14 and form 15 deep: no 6.1.13-8 failure, measured), T16 — the page with
/// its forms (`requirements.md` section 8, "partial").
const VERA_CASES: [VeraCase; 10] = [
    VeraCase {
        name: "unknown_operator",
        rule: UNKNOWN_OPERATOR,
        tests: &[("6.2.2", "1")],
        mutate: |b| paint(b, &format!("{PAINTED} BX zz EX")),
    },
    VeraCase {
        name: "ri",
        rule: INTENT,
        tests: &[("6.2.6", "1")],
        mutate: |b| paint(b, &format!("{PAINTED} /Foo ri")),
    },
    VeraCase {
        name: "inline_lzw",
        rule: FILTER,
        tests: &[("6.1.10", "1")],
        mutate: |b| {
            paint(
                b,
                &format!("{PAINTED} BI /W 1 /H 1 /CS /G /BPC 8 /F /LZW ID 00 EI"),
            )
        },
    },
    VeraCase {
        name: "integer",
        rule: INTEGER,
        tests: &[("6.1.13", "1")],
        mutate: |b| paint(b, &format!("{PAINTED} [2147483648] 0 d")),
    },
    VeraCase {
        name: "real",
        rule: REAL,
        tests: &[("6.1.13", "2")],
        mutate: |b| paint(b, &format!("{PAINTED} [3404{}.0] 0 d", "0".repeat(35))),
    },
    // Row "partial": the test takes any string of the file; the synthetic one is in content.
    VeraCase {
        name: "string",
        rule: STRING,
        tests: &[("6.1.13", "3")],
        mutate: |b| {
            paint(
                b,
                &format!("{PAINTED} /X << /S ({}) >> BDC EMC", "a".repeat(32_768)),
            )
        },
    },
    // Row "partial": ASCII names only.
    VeraCase {
        name: "name",
        rule: NAME,
        tests: &[("6.1.13", "4")],
        mutate: |b| paint(b, &format!("{PAINTED} /{} BMC EMC", "a".repeat(128))),
    },
    VeraCase {
        name: "q_depth",
        rule: Q_DEPTH,
        tests: &[("6.1.13", "8")],
        mutate: |b| {
            paint(
                b,
                &format!("{PAINTED} {}{}", "q ".repeat(29), "Q ".repeat(29)),
            )
        },
    },
    VeraCase {
        name: "devicen",
        rule: DEVICEN,
        tests: &[("6.1.13", "9")],
        mutate: |b| {
            let names: String = (0..33).map(|i| format!("/Spot{i} ")).collect();
            let colorants: String = (0..33)
                .map(|i| format!("/Spot{i} [/Separation /Spot{i} /DeviceCMYK 11 0 R] "))
                .collect();
            swap(
                &mut b.page,
                "/ColorSpace << ",
                &format!(
                    "/ColorSpace << /Big [/DeviceN [{names}] /DeviceCMYK 15 0 R \
                     << /Colorants << {colorants}>> >>] "
                ),
            );
            b.extra.push(tint(33));
            paint(
                b,
                &format!("{PAINTED} /Big cs {}sc 0 0 1 1 re f", "1 ".repeat(33)),
            );
        },
    },
    VeraCase {
        name: "cid",
        rule: CID,
        tests: &[("6.1.13", "10")],
        mutate: |b| cid_font(b, "00010000"),
    },
];

#[test]
fn verapdf_agrees_on_p4_pairs() {
    verapdf_agrees("p4", &painted(), &VERA_CASES);
}
