//! Colour rules of P4 (design "P4", "Checks"): 15930-7 §6.4.3.2– 6.4.3.4 and §6.20 on the colour
//! uses of printing content. Pairs — Principle (a): rules with an `error` in the mutation minus
//! those of the base = E_r.
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{
    Base, PAINTED, VeraCase, hex_stream, paint, painted, profile, stream, swap, tint, trapped,
    verapdf_agrees, widget_gs, x4rgb,
};

const DEVICE_SPACE: &str = "pdfx.color.device_space";
const ICC_VERSION: &str = "pdfx.color.icc_version";
const ICC_CMYK_OPM: &str = "pdfx.color.icc_cmyk_opm";
const ICC_SAME_AS_OI: &str = "pdfx.color.icc_same_as_oi";
const DEVICEN_COLORANTS: &str = "pdfx.color.devicen_colorants";
const SEPARATION_CONSISTENT: &str = "pdfx.color.separation_consistent";
const SPOT_NAME_CONFUSING: &str = "pdfx.color.spot_name_confusing";
const PROCESS_SPACE: &str = "pdfx.color.process_space";
const MIXING_DOTGAIN: &str = "pdfx.color.mixing_dotgain";
const MIXING_CONSISTENT: &str = "pdfx.color.mixing_consistent";
const COLOR: [&str; 10] = [
    DEVICE_SPACE,
    ICC_VERSION,
    ICC_CMYK_OPM,
    ICC_SAME_AS_OI,
    DEVICEN_COLORANTS,
    SEPARATION_CONSISTENT,
    SPOT_NAME_CONFUSING,
    PROCESS_SPACE,
    MIXING_DOTGAIN,
    MIXING_CONSISTENT,
];

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

fn count(report: &Report, rule: &str, level: Level) -> usize {
    report
        .findings
        .iter()
        .filter(|f| f.rule == rule && f.level == level)
        .count()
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

/// The colour rules give nothing on the base: no finding, no `unchecked`.
#[track_caller]
fn clean(report: &Report) {
    for rule in COLOR {
        assert!(
            report.findings.iter().all(|f| f.rule != rule),
            "{rule}: {:#?}",
            report.findings
        );
        assert!(
            report.unchecked.iter().all(|u| u.rule != rule),
            "{rule}: {:#?}",
            report.unchecked
        );
    }
}

/// Add a colour space `name` to the page resources of a [`painted`] base.
fn space(b: &mut Base, name: &str, array: &str) {
    swap(
        &mut b.page,
        "/ColorSpace << ",
        &format!("/ColorSpace << /{name} {array} "),
    );
}

#[test]
fn bases() {
    clean(&painted().report(Some(&X4)));
    let mut rgb = x4rgb();
    rgb.page
        .push_str(" /Resources << /XObject << /Im0 10 0 R >> >> /Contents 12 0 R");
    rgb.extra = vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /SMask 11 0 R",
            "abc",
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            "a",
        ),
        stream("", "1 0 0 rg 0 0 1 1 re f /Im0 Do"),
    ];
    // T40: the soft mask (DeviceGray) of an image is not colour.
    let report = rgb.report(Some(&X4));
    clean(&report);
    // DeviceGray under an RGB condition (6.4.3.2).
    pair(&rgb, &[DEVICE_SPACE], |m| {
        m.extra[2] = stream("", "0.5 g 0 0 1 1 re f /Im0 Do");
    });
}

#[test]
fn device_space() {
    let base = painted();
    pair(&base, &[DEVICE_SPACE], |m| {
        paint(m, &format!("{PAINTED} 1 0 0 rg 0 0 1 1 re f"))
    });
    pair(&base, &[DEVICE_SPACE], |m| {
        paint(m, &format!("{PAINTED} 1 0 0 RG 0 0 1 1 re S"))
    });
    // Alternate of a Separation (6.4.3.4).
    pair(&base, &[DEVICE_SPACE], |m| {
        space(m, "R", "[/Separation /Red2 /DeviceRGB 11 0 R]");
        paint(m, &format!("{PAINTED} /R cs 1 sc 0 0 1 1 re f"));
    });
    // `/CS` of the page group (6.20).
    pair(&base, &[DEVICE_SPACE], |m| {
        m.page
            .push_str(" /Group << /S /Transparency /CS /DeviceRGB >>")
    });
    // `/CS` of a soft-mask group (6.20): the group paints only DeviceCMYK, so the soft mask
    // without `/CS` gives nothing and the `/CS` alone gives the error.
    for (cs, expected) in [("", &[][..]), (" /CS /DeviceRGB", &[DEVICE_SPACE][..])] {
        pair(&base, expected, |m| {
            m.extra[3] =
                "<< /Type /ExtGState /CA 1 /SMask << /S /Luminosity /G 15 0 R >> >>".to_string();
            m.extra.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                     /Group << /S /Transparency{cs} >>"
                ),
                "0 0 0 1 k 0 0 1 1 re f",
            ));
            paint(m, &format!("{PAINTED} /G0 gs 0 0 0 1 k 0 0 1 1 re f"));
        });
    }
    // Choosing a space is not painting (T40).
    pair(&base, &[], |m| {
        paint(m, &format!("{PAINTED} /DeviceRGB cs 1 0 0 sc"))
    });
    // An ICCBased `/DefaultRGB` replaces DeviceRGB (6.4.3.1).
    pair(&base, &[], |m| {
        space(m, "DefaultRGB", "[/ICCBased 10 0 R]");
        paint(m, &format!("{PAINTED} 1 0 0 rg 0 0 1 1 re f"));
    });
    // Hidden optional content is printing (6.1.3).
    pair(&base, &[DEVICE_SPACE], |m| {
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /OCProperties << /OCGs [15 0 R] /D << /Name (D) /OFF [15 0 R] >> >>",
        );
        swap(
            &mut m.page,
            "/ExtGState",
            "/Properties << /L0 15 0 R >> /ExtGState",
        );
        m.extra.push("<< /Type /OCG /Name (L0) >>".to_string());
        paint(
            m,
            &format!("{PAINTED} /OC /L0 BDC 1 0 0 rg 0 0 1 1 re f EMC"),
        );
    });
}

#[test]
fn annotations() {
    // A Widget with Print is non-printing in X-4 (6.2); a TrapNet is printing (T2).
    let rgb = "1 0 0 rg 0 0 1 1 re f";
    pair(&widget_gs(), &[], |m| {
        m.extra[1] = stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", rgb)
    });
    pair(&trapped(), &[DEVICE_SPACE], |m| {
        swap(&mut m.trapnet, "/N 9 0 R", "/N 10 0 R");
        m.extra = vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /PCM /DeviceCMYK",
            rgb,
        )];
    });
}

#[test]
fn icc() {
    let base = painted();
    let cmyk = |m: &mut Base, version: [u8; 2]| {
        m.extra
            .push(hex_stream("/N 4", &profile(version, b"prtr", b"CMYK")));
        space(m, "C4", "[/ICCBased 15 0 R]");
    };
    // T6 a: 2.x and 4.0–4.2 pass.
    pair(&base, &[], |m| {
        cmyk(m, [4, 0x20]);
        paint(m, &format!("{PAINTED} /C4 cs 0 0 0 1 sc 0 0 1 1 re f"));
    });
    pair(&base, &[ICC_VERSION], |m| {
        cmyk(m, [4, 0x30]);
        paint(m, &format!("{PAINTED} /C4 cs 0 0 0 1 sc 0 0 1 1 re f"));
    });
    // Overprint with OPM 1 on a four-channel ICCBased (6.4.3.3).
    pair(&base, &[ICC_CMYK_OPM], |m| {
        cmyk(m, [2, 0x20]);
        swap(&mut m.extra[3], "/CA 1", "/CA 1 /OP true /op true /OPM 1");
        paint(
            m,
            &format!("{PAINTED} /G0 gs /C4 cs 0 0 0 1 sc 0 0 1 1 re f"),
        );
    });
    pair(&base, &[], |m| {
        cmyk(m, [2, 0x20]);
        swap(&mut m.extra[3], "/CA 1", "/CA 1 /OP true /op true /OPM 0");
        paint(
            m,
            &format!("{PAINTED} /G0 gs /C4 cs 0 0 0 1 sc 0 0 1 1 re f"),
        );
    });
    // The output intent profile itself, and a copy differing only in the rendering intent
    // field (ICC.1 §7.2.18 fields are zeroed, T6 b).
    pair(&base, &[ICC_SAME_AS_OI], |m| {
        space(m, "OI", "[/ICCBased 6 0 R]");
        paint(m, &format!("{PAINTED} /OI cs 0 0 0 1 sc 0 0 1 1 re f"));
    });
    pair(&base, &[ICC_SAME_AS_OI], |m| {
        let mut copy = m.profile.clone();
        copy[67] = 1;
        m.extra.push(hex_stream("/N 4", &copy));
        space(m, "C4", "[/ICCBased 15 0 R]");
        paint(m, &format!("{PAINTED} /C4 cs 0 0 0 1 sc 0 0 1 1 re f"));
    });
}

#[test]
fn spots() {
    let base = painted();
    // A spot of a DeviceN without a `/Colorants` entry.
    pair(&base, &[DEVICEN_COLORANTS], |m| {
        space(m, "N2", "[/DeviceN [/Cyan /Other] /DeviceCMYK 12 0 R]");
        paint(m, &format!("{PAINTED} /N2 cs 1 1 sc 0 0 1 1 re f"));
    });
    // Two `/Spot` Separations with different tint transforms; an equal one written
    // directly (structure, not identity) passes.
    pair(&base, &[SEPARATION_CONSISTENT], |m| {
        m.extra.push(tint(1).replace("0 0 0 1 }", "0 0 1 0 }"));
        space(m, "S2", "[/Separation /Spot /DeviceCMYK 15 0 R]");
        paint(m, &format!("{PAINTED} /S2 cs 1 sc 0 0 1 1 re f"));
    });
    pair(&base, &[], |m| {
        m.extra.push(tint(1));
        space(m, "S2", "[/Separation /Spot /DeviceCMYK 15 0 R]");
        paint(m, &format!("{PAINTED} /S2 cs 1 sc 0 0 1 1 re f"));
    });
    // Should: a spot named Red is a `warning`.
    let report = pair(&base, &[], |m| {
        space(m, "R", "[/Separation /Red /DeviceCMYK 11 0 R]");
        paint(m, &format!("{PAINTED} /R cs 1 sc 0 0 1 1 re f"));
    });
    assert_eq!(count(&report, SPOT_NAME_CONFUSING, Level::Warning), 1);
}

/// Findings and `unchecked` items of the rule for two Separations of one ink, `first` and `second`
/// their alternates and tints; `extra` are the objects from 15.
fn two_inks(extra: &[String], first: &str, second: &str) -> (usize, usize) {
    let mut b = painted();
    b.extra.extend_from_slice(extra);
    space(&mut b, "S1", &format!("[/Separation /Ink {first}]"));
    space(&mut b, "S2", &format!("[/Separation /Ink {second}]"));
    let fill = "cs 1 sc 0 0 1 1 re f";
    paint(&mut b, &format!("{PAINTED} /S1 {fill} /S2 {fill}"));
    let report = b.report(Some(&X4));
    let unchecked = report.unchecked.iter();
    (
        count(&report, SEPARATION_CONSISTENT, Level::Error),
        unchecked
            .filter(|item| item.rule == SEPARATION_CONSISTENT)
            .count(),
    )
}

/// [`tint`] with `entries` for its `/Domain`.
fn tint_with(entries: &str) -> String {
    let mut tint = tint(1);
    swap(&mut tint, "/Domain [0 1 ]", entries);
    tint
}

/// What the definitions of an ink refer to is compared by its value; one tint object is equal to
/// itself whatever it names, but its data has to be there.
///
#[test]
fn definitions_behind_references() {
    let lab = |white: &str| format!("[/Lab << /WhitePoint [{white} 1 0.8] >>]");
    let (one, other) = (lab("0.9"), lab("0.95"));
    let behind = [
        "[0 1]".to_string(),
        "[0.0 17 0 R]".to_string(),
        "1".to_string(),
        tint_with("/Domain 15 0 R"),
        tint_with("/Domain 16 0 R /Order null"),
    ];
    let labs = [one.clone(), one.clone()];
    let own = [tint_with("/Domain [0 1] /Own 15 0 R")];
    let broken = [tint_with("/Domain [0 1] /Filter /FlateDecode")];
    let icc = |version| hex_stream("/N 4", &profile(version, b"prtr", b"CMYK"));
    let profiles = [icc([2, 0x10]), icc([4, 0x20])];
    for (extra, first, second, expected) in [
        (
            &behind[..],
            "/DeviceCMYK 18 0 R",
            "/DeviceCMYK 19 0 R",
            (0, 0),
        ),
        (&labs, "15 0 R 11 0 R", "16 0 R 11 0 R", (0, 0)),
        (&labs, "15 0 R 11 0 R", &format!("{one} 11 0 R"), (0, 0)),
        (&labs, "15 0 R 11 0 R", &format!("{other} 11 0 R"), (1, 0)),
        (
            &profiles,
            "[/ICCBased 15 0 R] 11 0 R",
            "[/ICCBased 16 0 R] 11 0 R",
            (1, 0),
        ),
        (&own, "/DeviceCMYK 15 0 R", "/DeviceCMYK 15 0 R", (0, 0)),
        (&broken, "/DeviceCMYK 15 0 R", "/DeviceCMYK 15 0 R", (0, 1)),
    ] {
        let found = two_inks(extra, first, second);
        assert_eq!(found, expected, "{first}, {second}: {extra:?}");
    }
}

/// An object is read once however many name it: a private key of both tints leads to 15 levels of
/// dictionaries, each with four references to the next.
#[test]
fn shared_objects_are_read_once() {
    let mut extra = vec![
        tint_with("/Domain [0 1] /X 17 0 R"),
        tint_with("/Domain [0.0 1] /X 17 0 R"),
    ];
    for next in 18..32 {
        extra.push(format!(
            "<< /A {next} 0 R /B {next} 0 R /C {next} 0 R /D {next} 0 R >>"
        ));
    }
    extra.push("<< >>".to_string());
    let found = two_inks(&extra, "/DeviceCMYK 15 0 R", "/DeviceCMYK 16 0 R");
    assert_eq!(found, (0, 0));
}

/// The verdict does not depend on which tint comes first. One names an object at the top, the other
/// at the deepest level read: what the object holds is then too deep to compare, but for entries
/// that are not there (ISO 32000-2, 7.3.7, 7.3.10).
#[test]
fn depth_counts_in_any_order() {
    for (entries, expected) in [("/A << >>", (0, 1)), ("/A null /B 99 0 R", (1, 0))] {
        let mut extra = vec![
            tint_with("/Domain [0 1] /X 48 0 R"),
            tint_with("/Domain [0 1] /X 17 0 R"),
        ];
        // Object 17 is at depth 1, object 48 at depth 32.
        extra.extend((18..=48).map(|next| format!("<< /X {next} 0 R >>")));
        extra.push(format!("<< {entries} >>"));
        let (top, deep) = ("/DeviceCMYK 15 0 R", "/DeviceCMYK 16 0 R");
        for (first, second) in [(top, deep), (deep, top)] {
            assert_eq!(
                two_inks(&extra, first, second),
                expected,
                "{first}: {entries}"
            );
        }
    }
}

#[test]
fn attributes() {
    let base = painted();
    let nchannel = |m: &mut Base, attributes: &str| {
        space(
            m,
            "N2",
            &format!(
                "[/DeviceN [/Cyan /Spot] /DeviceCMYK 12 0 R << /Colorants << /Spot \
                 [/Separation /Spot /DeviceCMYK 11 0 R] >> {attributes} >>]"
            ),
        );
        paint(m, &format!("{PAINTED} /N2 cs 1 1 sc 0 0 1 1 re f"));
    };
    pair(&base, &[], |m| {
        nchannel(
            m,
            "/Process << /ColorSpace /DeviceCMYK /Components [/Cyan] >>",
        )
    });
    pair(&base, &[PROCESS_SPACE], |m| {
        nchannel(
            m,
            "/Process << /ColorSpace /DeviceRGB /Components [/Red] >>",
        )
    });
    // 6.4.3.4: `/MixingHints` shall not contain `/DotGain`.
    pair(&base, &[], |m| {
        nchannel(m, "/MixingHints << /Solidities << /Spot 1 >> >>")
    });
    pair(&base, &[MIXING_DOTGAIN], |m| {
        nchannel(
            m,
            "/MixingHints << /Solidities << /Spot 1 >> /DotGain << >> >>",
        )
    });
    // Two DeviceN with one ink solid in one and half solid in the other (T7).
    pair(&base, &[MIXING_CONSISTENT], |m| {
        nchannel(m, "/MixingHints << /Solidities << /Spot 1 >> >>");
        space(
            m,
            "N3",
            "[/DeviceN [/Magenta /Spot] /DeviceCMYK 12 0 R << /Colorants << /Spot \
             [/Separation /Spot /DeviceCMYK 11 0 R] >> \
             /MixingHints << /Solidities << /Spot 0.5 >> >> >>]",
        );
        paint(
            m,
            &format!("{PAINTED} /N2 cs 1 1 sc 0 0 1 1 re f /N3 cs 1 1 sc 0 0 1 1 re f"),
        );
    });
}

#[test]
fn preseparation_note() {
    // T3: every page draws exactly one ink — a note, not a finding.
    let note = |b: &Base| {
        b.report(Some(&X4))
            .notes
            .iter()
            .filter(|n| n.code == "pdfx.preseparated")
            .count()
    };
    let mut gray = painted();
    paint(&mut gray, "0.5 g 0 0 1 1 re f /S cs 1 sc 0 0 1 1 re f");
    assert_eq!(note(&gray), 0, "two inks on the page");
    paint(&mut gray, "0.5 g 0 0 1 1 re f");
    assert_eq!(note(&gray), 1);
    assert_eq!(note(&painted()), 0);
}

/// ICCBased CMYK profile 15 of `version` painted on the page of a [`painted`] base.
fn cmyk_profile(b: &mut Base, version: [u8; 2], gs: &str) {
    b.extra
        .push(hex_stream("/N 4", &profile(version, b"prtr", b"CMYK")));
    space(b, "C4", "[/ICCBased 15 0 R]");
    paint(b, &format!("{PAINTED} {gs}/C4 cs 0 0 0 1 sc 0 0 1 1 re f"));
}

/// Colour pairs of P4 with veraPDF `--flavour 2b` (Principle (d), `requirements.md` section 8).
const VERA_CASES: [VeraCase; 4] = [
    // Row "partial": the test also limits class and space; synthetic 5.0, class `prtr`.
    VeraCase {
        name: "icc_version",
        rule: ICC_VERSION,
        tests: &[("6.2.4.2", "1")],
        mutate: |b| cmyk_profile(b, [5, 0], ""),
    },
    // Row "partial": B_X4 only (CMYK condition).
    VeraCase {
        name: "icc_cmyk_opm",
        rule: ICC_CMYK_OPM,
        tests: &[("6.2.4.2", "2")],
        mutate: |b| {
            swap(&mut b.extra[3], "/CA 1", "/CA 1 /OP true /op true /OPM 1");
            cmyk_profile(b, [2, 0x20], "/G0 gs ");
        },
    },
    VeraCase {
        name: "devicen_colorants",
        rule: DEVICEN_COLORANTS,
        tests: &[("6.2.4.4", "1")],
        mutate: |b| {
            space(b, "N2", "[/DeviceN [/Cyan /Other] /DeviceCMYK 12 0 R]");
            paint(b, &format!("{PAINTED} /N2 cs 1 1 sc 0 0 1 1 re f"));
        },
    },
    VeraCase {
        name: "separation_consistent",
        rule: SEPARATION_CONSISTENT,
        tests: &[("6.2.4.4", "2")],
        mutate: |b| {
            b.extra.push(tint(1).replace("0 0 0 1 }", "0 0 1 0 }"));
            space(b, "S2", "[/Separation /Spot /DeviceCMYK 15 0 R]");
            paint(b, &format!("{PAINTED} /S2 cs 1 sc 0 0 1 1 re f"));
        },
    },
];

#[test]
fn verapdf_agrees_on_p4_colour_pairs() {
    verapdf_agrees("p4c", &painted(), &VERA_CASES);
}
