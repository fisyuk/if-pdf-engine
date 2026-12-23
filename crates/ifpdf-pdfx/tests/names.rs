//! Name rules of P5 (design "P5", "Checks"; 15930-7 §6.6, T9): font and colorant names are UTF-8
//! after `#xx`, and their bytes outside 33–126 are written `#xx`. Pairs — Principle (a): rules
//! with an `error` in the mutation minus those of the base = E_r.
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{Base, painted, swap};

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

const UTF8: &str = "pdfx.name.utf8";
const ESCAPED: &str = "pdfx.name.escaped";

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
fn pair(base: &Base, expected: &[&str], mutate: impl Fn(&mut Base)) {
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
}

/// The [`painted`] base with its colorant `/Spot` (Separation, DeviceN component and
/// `/Colorants` key) spelled `spelled`.
fn spot(m: &mut Base, spelled: &str) {
    m.page = m.page.replace("/Spot", spelled);
}

#[test]
fn colorant_names() {
    let base = painted();
    for rule in [UTF8, ESCAPED] {
        let report = base.report(Some(&X4));
        assert!(
            report.findings.iter().all(|f| f.rule != rule)
                && report.unchecked.iter().all(|u| u.rule != rule),
            "{rule}: {:#?}",
            report.findings
        );
    }
    // After `#xx`: C3 28 is not UTF-8, C3 A9 (é) is.
    pair(&base, &[UTF8], |m| spot(m, "/#C3#28"));
    pair(&base, &[], |m| spot(m, "/Caf#C3#A9"));
    // Spelling: é as raw bytes C3 A9 is not `#xx`; escaped spaces are.
    pair(&base, &[ESCAPED], |m| spot(m, "/Caf\u{e9}"));
    pair(&base, &[], |m| spot(m, "/PANTONE#20185#20C"));
}

#[test]
fn holders() {
    // An indirect Separation name (object 15) spells it in its own object.
    let mut base = painted();
    swap(
        &mut base.page,
        "/S [/Separation /Spot ",
        "/S [/Separation 15 0 R ",
    );
    base.extra.push("/Caf#C3#A9".to_string());
    pair(&base, &[ESCAPED], |m| m.extra[5] = "/Caf\u{e9}".to_string());
    // `/BaseFont` of a font resource.
    let mut base = painted();
    swap(
        &mut base.page,
        "/ExtGState",
        "/Font << /F0 << /Type /Font /Subtype /Type1 /BaseFont /Caf#C3#A9 >> >> /ExtGState",
    );
    pair(&base, &[ESCAPED], |m| {
        swap(&mut m.page, "/BaseFont /Caf#C3#A9", "/BaseFont /Caf\u{e9}")
    });
    pair(&base, &[UTF8], |m| {
        swap(&mut m.page, "/BaseFont /Caf#C3#A9", "/BaseFont /#C3#28")
    });
}

#[test]
fn names_outside_holders() {
    // A raw `/Café` that is not a §6.6 name, beside an escaped colorant of the same value in the
    // same object, is not read as its spelling.
    let mut base = painted();
    spot(&mut base, "/Caf#C3#A9");
    pair(&base, &[], |m| {
        swap(&mut m.page, "/ExtGState", "/Foo /Caf\u{e9} /ExtGState")
    });
}

/// The [`painted`] base with `entry` added to its page dictionary.
fn with_entry(entry: &str) -> Base {
    let mut base = painted();
    base.page.push(' ');
    base.page.push_str(entry);
    base
}

#[test]
fn held_key_segments_are_cut() {
    // A key path of a held name is cut per segment to 127 bytes plus `…`, as a name in a finding
    // text (PDF Reference 1.6, table C.1). The colorant of a Separation under a 300-byte resource
    // name.
    let long = "A".repeat(300);
    let mut base = painted();
    swap(
        &mut base.page,
        "/S [/Separation /Spot ",
        &format!("/{long} [/Separation /#C3#28 /DeviceCMYK 11 0 R] /S [/Separation /Spot "),
    );
    let report = base.report(Some(&X4));
    let keys: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.rule == UTF8)
        .filter_map(|f| f.place.key.as_deref())
        .collect();
    let cut = format!("Resources/ColorSpace/{}…/1", &long[..127]);
    assert_eq!(keys, [cut.as_str()], "{:#?}", report.findings);
}

#[test]
fn held_names_are_capped() {
    // Many names under a long key path. 50 levels of 300-byte keys (cut to 127 bytes plus `…`,
    // about 6.5 KB of path per name) and 4000 colorants with byte 0x80 (not UTF-8) are about 26 MB
    // of held names, past the 16 MiB cap: every name is either found or counted in the `unchecked`
    // text.
    const COUNT: usize = 4000;
    let colorants: String = (0..COUNT).map(|i| format!("/#80{i} 0 ")).collect();
    let mut entry = format!("<< /Colorants << {colorants}>> >>");
    for level in 0..50 {
        entry = format!("<< /{}{level} {entry} >>", "K".repeat(300));
    }
    let base = with_entry(&format!("/PieceInfo {entry}"));
    let start = std::time::Instant::now();
    let report = base.report(Some(&X4));
    eprintln!("{:?}", start.elapsed());
    let found = report.findings.iter().filter(|f| f.rule == UTF8).count();
    let reasons: Vec<&str> = report
        .unchecked
        .iter()
        .filter(|u| u.rule == UTF8 || u.rule == ESCAPED)
        .map(|u| u.reason.as_str())
        .collect();
    let [utf8, escaped] = reasons.as_slice() else {
        panic!("{reasons:#?}");
    };
    assert_eq!(utf8, escaped);
    let skipped: usize = utf8
        .rsplit(": ")
        .next()
        .and_then(|tail| tail.split(' ').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("{utf8}"));
    assert!(skipped > 0 && found > 0, "{found} {skipped}");
    assert_eq!(found + skipped, COUNT, "{utf8}");
}

#[test]
fn escaped_names_in_one_object_are_linear() {
    // 40 000 colorants of one object written with raw bytes C3 A9: each is found once, and a
    // lookup per raw name is not a scan of the held names. The check of 40 000 names takes about
    // twice the time of 20 000 (under 2.5, as the bomb tests of `ifpdf-pdfa` `pdfa_levels`); a
    // scan gives about 4. The times are the least of `cpu_time::ROUNDS` thread-CPU samples per
    // size, the sizes taking turns. On the wall clock the ratio passed 2.5 with more runnable
    // threads than cores (up to 4.69), and the 1 s bound of one sample asserted before reached
    // 0.74 s there. On the thread CPU clock the least pair still reached 2.74 on Linux CI under
    // four CI runs on one node (93.3 ms and 255.4 ms), so a ratio at or above 2.5 is measured
    // again, up to `cpu_time::TRIES` pairs (`cpu_time::assert_ratio_below`): a stretch of load
    // passes, a scan is red on every try. The check runs on the calling thread.
    //
    //
    const COUNT: usize = 40_000;
    let sizes = [COUNT / 2, COUNT];
    let bases = sizes.map(|count| {
        let colorants: String = (0..count).map(|i| format!("/Caf\u{e9}{i} 0 ")).collect();
        with_entry(&format!("/PieceInfo << /Colorants << {colorants}>> >>"))
    });
    cpu_time::assert_ratio_below(sizes, 2.5, |index| {
        let (spent, report) = cpu_time::spent(|| bases[index].report(Some(&X4)));
        assert_eq!(
            report.findings.iter().filter(|f| f.rule == ESCAPED).count(),
            sizes[index]
        );
        spent
    });
}

/// A §6.6 name past a reference chain: a Separation name given through a link (object 16, whose
/// value is `15 0 R`, ISO 32000-2 §7.3.10) is spelled in the object at the chain's end, the
/// holder of its finding, as when given straight.
#[test]
fn held_name_reference_chains() {
    let findings = |reference: &str, link: &str| {
        let mut m = painted();
        swap(
            &mut m.page,
            "/S [/Separation /Spot ",
            &format!("/S [/Separation {reference} "),
        );
        m.extra.extend(["/Caf\u{e9}".to_string(), link.to_string()]);
        let report = m.report(Some(&X4));
        report
            .findings
            .iter()
            .filter(|f| f.rule == ESCAPED)
            .map(|f| (f.place.object.map(|id| id.num), f.place.key.clone()))
            .collect::<Vec<_>>()
    };
    // 11. S11, the held names: the number is taken to its end before the object is read.
    let direct = findings("15 0 R", "null");
    assert_eq!(direct, vec![(Some(15), None)]);
    assert_eq!(findings("16 0 R", "15 0 R"), direct);
}
