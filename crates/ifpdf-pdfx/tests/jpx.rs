//! JPX rules of P5 (design "P5", "Checks"; 15930-7 §6.27, T17). Pairs — Principle (a): rules with
//! an `error` in the mutation minus those of the base = E_r. Images are the `ifpdf-jpx` fixtures
//! (`tests/fixtures/jp2h.tsv` gives their channels and depths); two are patched here by the JP2
//! and codestream layout of ITU-T T.800 (<https://www.itu.int/rec/T-REC-T.800>): the `colr` box
//! (I.5.3.3: METH, PREC, APPROX, EnumCS) and the SIZ marker segment (A.5.1: `Ssiz` = depth − 1
//! per component).
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{Base, stream, x4rgb};

const CHANNELS: &str = "pdfx.jpx.channels";
const COLR_COUNT: &str = "pdfx.jpx.colr_count";
const CIEJAB: &str = "pdfx.jpx.ciejab";
const DEPTH: &str = "pdfx.jpx.depth";
const DEVICE_SPACE: &str = "pdfx.color.device_space";
const JPX: [&str; 4] = [CHANNELS, COLR_COUNT, CIEJAB, DEPTH];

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
fn pair(base: &Base, expected: &[&str], mutated: &Base) {
    let before = base.report(Some(&X4));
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

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../ifpdf-jpx/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}

/// Offset of the first `tag` in `data`.
fn find(data: &[u8], tag: &[u8]) -> usize {
    data.windows(tag.len()).position(|w| w == tag).unwrap()
}

/// `data` with the EnumCS of its first `colr` box set to `space`.
fn enum_cs(mut data: Vec<u8>, space: u32) -> Vec<u8> {
    let colr = find(&data, b"colr") + 4;
    assert_eq!(data[colr], 1, "METH 1: enumerated");
    data[colr + 3..colr + 7].copy_from_slice(&space.to_be_bytes());
    data
}

/// `data` with the depth of component `index` set to `depth` in the SIZ segment.
fn depth(mut data: Vec<u8>, index: usize, depth: u8) -> Vec<u8> {
    // Marker, Lsiz, Rsiz, eight 32-bit sizes and offsets, Csiz; then 3 bytes a component.
    let siz = find(&data, &[0xFF, 0x51]);
    data[siz + 40 + 3 * index] = depth - 1;
    data
}

/// `data` with the `ihdr` box's NC set to `channels` and BPC to `bpc` (ITU-T T.800 I.5.3.1:
/// height, width, NC, BPC), the codestream unchanged.
fn ihdr(mut data: Vec<u8>, channels: u16, bpc: u8) -> Vec<u8> {
    let at = find(&data, b"ihdr") + 4;
    data[at + 8..at + 10].copy_from_slice(&channels.to_be_bytes());
    data[at + 10] = bpc;
    data
}

/// `base` whose page draws the JPX image `data` (object 10; content 11); `space` — the
/// `/ColorSpace` entry or nothing.
fn image(mut b: Base, data: &[u8], space: &str) -> Base {
    b.page
        .push_str(" /Resources << /XObject << /Im0 10 0 R >> >> /Contents 11 0 R");
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect::<String>() + ">";
    b.extra = vec![
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 8 /Height 8 {space} \
                 /Filter [/ASCIIHexDecode /JPXDecode]"
            ),
            &hex,
        ),
        stream("", "q 10 0 0 10 0 0 cm /Im0 Do Q"),
    ];
    b
}

#[test]
fn boxes() {
    let gray = fixture("gray8_53.jp2");
    let base = image(Base::x4(), &gray, "/ColorSpace /DeviceGray");
    let report = base.report(Some(&X4));
    for rule in JPX {
        assert!(
            report.findings.iter().all(|f| f.rule != rule)
                && report.unchecked.iter().all(|u| u.rule != rule),
            "{rule}: {:#?}\n{:#?}",
            report.findings,
            report.unchecked
        );
    }
    let cmyk = "/ColorSpace /DeviceCMYK";
    // 4 channels of 8 bits, one `colr`: as the base.
    pair(
        &base,
        &[],
        &image(Base::x4(), &fixture("cmyk8_53.jp2"), cmyk),
    );
    // Two channels (grey and alpha).
    let alpha = fixture("gray_alpha_cdef.jp2");
    pair(
        &base,
        &[CHANNELS],
        &image(Base::x4(), &alpha, "/ColorSpace /DeviceGray"),
    );
    // Two `colr` boxes.
    let two = fixture("two_colr.jp2");
    pair(&base, &[COLR_COUNT], &image(Base::x4(), &two, cmyk));
    // At most one `colr` (§6.27), so none is not this limit; a raw codestream (the `jp2c`
    // box body) is not the JPX file format.
    let mut no_colr = gray.clone();
    let at = find(&no_colr, b"colr");
    no_colr[at..at + 4].copy_from_slice(b"xolr");
    pair(
        &base,
        &[],
        &image(Base::x4(), &no_colr, "/ColorSpace /DeviceGray"),
    );
    let raw = gray[find(&gray, b"jp2c") + 4..].to_vec();
    pair(
        &base,
        &[COLR_COUNT],
        &image(Base::x4(), &raw, "/ColorSpace /DeviceGray"),
    );
    // Depth 12.
    let gray12 = fixture("gray12.jp2");
    pair(
        &base,
        &[DEPTH],
        &image(Base::x4(), &gray12, "/ColorSpace /DeviceGray"),
    );
    // EnumCS 19 (CIEJab).
    let jab = enum_cs(gray.clone(), 19);
    pair(
        &base,
        &[CIEJAB],
        &image(Base::x4(), &jab, "/ColorSpace /DeviceGray"),
    );
    // Channels of 8 and 16 bits: the second component differs from the first; `ihdr` BPC 255
    // (a depth per channel) sends the rule to the codestream.
    let mixed = ihdr(depth(fixture("cmyk8_53.jp2"), 1, 16), 4, 255);
    pair(&base, &[DEPTH], &image(Base::x4(), &mixed, cmyk));
    // T17: by the `jp2h` boxes. Only `ihdr` changed (the codestream keeps 1 channel of 8
    // bits): NC 5 → {channels}; BPC 40 (41 bits) → {depth}. veraPDF corpus 6-2-8-3-t01-fail-b
    // and 6-2-8-3-t05-fail-a are built so.
    let gray_space = "/ColorSpace /DeviceGray";
    pair(
        &base,
        &[CHANNELS],
        &image(Base::x4(), &ihdr(gray.clone(), 5, 7), gray_space),
    );
    pair(
        &base,
        &[DEPTH],
        &image(Base::x4(), &ihdr(gray.clone(), 1, 40), gray_space),
    );
}

/// `/JPXDecode` behind a reference, of the whole `/Filter` or of an item, gives the findings of
/// the direct form.
#[test]
fn filter_behind_a_reference() {
    let direct = "/Filter [/ASCIIHexDecode /JPXDecode]";
    let findings = |filter: &str, object: &str| {
        let gray12 = fixture("gray12.jp2");
        let mut base = image(Base::x4(), &gray12, "/ColorSpace /DeviceGray");
        assert!(base.extra[0].contains(direct));
        base.extra[0] = base.extra[0].replacen(direct, filter, 1);
        base.extra.push(object.to_string());
        let report = base.report(Some(&X4));
        let own = report.findings.iter().filter(|f| JPX.contains(&f.rule));
        own.map(|f| (f.rule, f.level, f.place.object, f.text.clone()))
            .collect::<Vec<_>>()
    };
    let expected = findings(direct, "null");
    assert_eq!(expected.iter().map(|f| f.0).collect::<Vec<_>>(), [DEPTH]);
    let array = "[/ASCIIHexDecode /JPXDecode]";
    assert_eq!(findings("/Filter 12 0 R", array), expected);
    let item = "/Filter [/ASCIIHexDecode 12 0 R]";
    assert_eq!(findings(item, "/JPXDecode"), expected);
}

#[test]
fn bare_cmyk() {
    // No `/ColorSpace`: EnumCS 12 without a profile is DeviceCMYK (§6.27), an error under an
    // RGB output intent only; sRGB data (EnumCS 16) is not a device space.
    let rgb = fixture("rgb8_97_ict.jp2");
    let cmyk = fixture("cmyk8_53.jp2");
    pair(
        &image(x4rgb(), &rgb, ""),
        &[DEVICE_SPACE],
        &image(x4rgb(), &cmyk, ""),
    );
    pair(
        &image(Base::x4(), &rgb, ""),
        &[],
        &image(Base::x4(), &cmyk, ""),
    );
}
