//! The profiles of drawing: `Data::profiles` lists the embedded ICC profiles of the `ICCBased`
//! spaces of `color_spaces`, one entry per profile bytes and component count, read once per call
//! within the call work.
mod common;

use common::*;
use ifpdf_info::{Context, Data, Limits, Report, Work};
use sha2::{Digest, Sha256};

/// An `ICCBased` profile stream `/N n` over `bytes`, unfiltered.
fn icc(n: u32, bytes: &[u8]) -> Vec<u8> {
    stream(&format!("/N {n}"), bytes)
}

/// A v2 RGB profile with the `desc` tag `text`.
fn v2(text: &str) -> Vec<u8> {
    Icc::v2().bytes(&[(b"desc", desc_tag(text.as_bytes()))])
}

/// SHA-256 as lower-case hex.
fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The descriptions of `profiles` in order.
fn descriptions(data: &Data) -> Vec<Option<String>> {
    data.profiles
        .iter()
        .map(|entry| entry.profile.description.clone())
        .collect()
}

/// T2 (a): equal decoded bytes in two objects are one profile, read as the output intents read
/// theirs.
#[test]
fn same_bytes_are_one_profile() {
    let cmyk = Icc::v4().bytes(&[]);
    let rgb = v2("Monitor");
    let flate = |bytes: &[u8]| {
        stream(
            "/N 4 /Filter /FlateDecode",
            &ifpdf_cos::testing::zlib(bytes),
        )
    };
    let data = data(
        &Doc::one(
            b"/A cs 0 0 0 1 sc 0 0 10 10 re f /B cs 0 0 0 1 sc 10 10 10 10 re f /C cs 1 0 0 sc 20 20 10 10 re f",
            "<</ColorSpace <</A [/ICCBased 100 0 R] /B [/ICCBased 101 0 R] /C [/ICCBased 102 0 R]>>>>",
        )
        .obj(100, &flate(&cmyk))
        .obj(101, &flate(&cmyk))
        .obj(102, &icc(3, &rgb))
        .catalog(" /OutputIntents [<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 100 0 R>>]")
        .bytes(),
    );
    assert_eq!(data.profiles.len(), 2, "{:?}", data.profiles);
    let [first, second] = [&data.profiles[0], &data.profiles[1]];
    assert_eq!(first.profile.sha256, sha(&cmyk));
    assert_eq!(first.profile.bytes, cmyk.len() as u64);
    assert_eq!(first.components, 4);
    assert_eq!(
        Some(&first.profile),
        data.output_intents[0].profile.as_ref(),
        "the reading of the output intents"
    );
    assert_eq!(second.profile.sha256, sha(&rgb));
    assert_eq!(second.profile.bytes, rgb.len() as u64);
    assert_eq!(second.profile.description.as_deref(), Some("Monitor"));
    assert_eq!(second.profile.space.as_deref(), Some("RGB"));
    assert_eq!(second.components, 3);
}

/// Two streams of equal bytes on two pages are one entry, with the stream of the first page.
///
#[test]
fn the_object_is_of_the_first_page() {
    let page = |object: u32| {
        Page::new(
            b"/P cs 0 0 0 1 sc 0 0 10 10 re f",
            &format!("<</ColorSpace <</P [/ICCBased {object} 0 R]>>>>"),
        )
    };
    let profile = icc(4, &Icc::v4().bytes(&[]));
    let data = data(
        &Doc::new(vec![page(101), page(100)])
            .obj(100, &profile)
            .obj(101, &profile)
            .bytes(),
    );
    let [entry] = &data.profiles[..] else {
        panic!("{:?}", data.profiles);
    };
    assert_eq!(entry.pages, [[1, 2]]);
    assert_eq!(entry.object.as_deref(), Some("101 0"));
}

/// T2 (b): one profile drawn on a page, in a printed annotation, in a soft mask group, and on page
/// 4 only invisibly (text in `Tr 3`, a fill under an OCG that is off).
#[test]
fn contexts_and_visibility() {
    let fill = b"/P cs 0 0 0 1 sc 0 0 10 10 re f";
    let space = "<</ColorSpace <</P [/ICCBased 100 0 R]>>>>";
    let data = data(
        &Doc::new(vec![
            Page::new(fill, space),
            Page::new(b"", "<<>>").extra(" /MediaBox [0 0 200 200] /Annots [101 0 R]"),
            Page::new(
                b"/G gs 0 0 10 10 re f",
                "<</ExtGState <</G <</SMask <</S /Luminosity /G 103 0 R>>>>>>>>",
            ),
            Page::new(
                b"/P cs 0 0 0 1 sc BT /F 12 Tf 3 Tr (a) Tj ET /OC /L BDC 0 0 10 10 re f EMC",
                "<</ColorSpace <</P [/ICCBased 100 0 R]>> /Font <</F 104 0 R>> /Properties <</L 105 0 R>>>>",
            ),
        ])
        .obj(100, &icc(4, &Icc::v4().bytes(&[])))
        .obj(
            101,
            b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP <</N 102 0 R>>>>",
        )
        .obj(102, &form(fill, space, ""))
        .obj(
            103,
            &form(fill, space, " /Group <</S /Transparency /CS /DeviceGray>>"),
        )
        .obj(104, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .obj(105, b"<</Type /OCG /Name (L)>>")
        .catalog(" /OCProperties <</OCGs [105 0 R] /D <</OFF [105 0 R]>>>>")
        .bytes(),
    );
    assert_eq!(data.profiles.len(), 1, "{:?}", data.profiles);
    assert_eq!(
        data.profiles[0].contexts,
        [Context::Page, Context::Annotation, Context::Smask]
    );
    assert_eq!(data.profiles[0].pages, [[1, 3]]);
}

/// T2 (c): an uncoloured tiling pattern with an `ICCBased` base and an inline image whose `/CS`
/// names an `ICCBased` resource.
#[test]
fn pattern_base_and_inline_image() {
    let cmyk = Icc::v4().bytes(&[]);
    let rgb = v2("Inline");
    let data = data(
        &Doc::one(
            b"/P cs 0 0 0 1 /T scn 0 0 10 10 re f BI /W 1 /H 1 /CS /C /BPC 8 ID \x00\x00\x00 EI",
            "<</ColorSpace <</P [/Pattern [/ICCBased 100 0 R]] /C [/ICCBased 101 0 R]>> /Pattern <</T 102 0 R>>>>",
        )
        .obj(100, &icc(4, &cmyk))
        .obj(101, &icc(3, &rgb))
        .obj(
            102,
            &stream(
                "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
                b"0 0 5 5 re f",
            ),
        )
        .bytes(),
    );
    let mut found: Vec<&str> = data
        .profiles
        .iter()
        .map(|entry| entry.profile.sha256.as_str())
        .collect();
    found.sort_unstable();
    let (cmyk, rgb) = (sha(&cmyk), sha(&rgb));
    let mut expected = vec![cmyk.as_str(), rgb.as_str()];
    expected.sort_unstable();
    assert_eq!(found, expected);
}

/// T2 (d): an `ICCBased` Separation alternate, a transparency group `/CS`, the `/Alternate` of an
/// `ICCBased` fill and a `/DefaultRGB` under `rg`: only the fill's own profile and the default
/// one are drawn with.
#[test]
fn only_the_painted_spaces() {
    let data = data(
        &Doc::one(
            b"/S cs 1 scn 0 0 10 10 re f /C cs 1 0 0 sc 0 0 10 10 re f 1 0 0 rg 0 0 10 10 re f /G Do",
            "<</ColorSpace <</S [/Separation /Spot [/ICCBased 102 0 R] <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>] /C [/ICCBased 100 0 R] /DefaultRGB [/ICCBased 101 0 R]>> /XObject <</G 103 0 R>>>>",
        )
        .obj(100, &stream("/N 3 /Alternate [/ICCBased 104 0 R]", &v2("fill")))
        .obj(101, &icc(3, &v2("default")))
        .obj(
            102,
            &icc(
                4,
                &Icc::v4().bytes(&[(b"desc", mluc_tag(&[(b"en", b"US", "separation")]))]),
            ),
        )
        .obj(
            103,
            &form(
                b"0 0 10 10 re f",
                "<<>>",
                " /Group <</S /Transparency /CS [/ICCBased 105 0 R]>>",
            ),
        )
        .obj(104, &icc(3, &v2("alternate")))
        .obj(105, &icc(3, &v2("group")))
        .bytes(),
    );
    assert_eq!(
        descriptions(&data),
        [Some("default".to_string()), Some("fill".to_string())]
    );
}

/// T2 (e): `/N 3` on a CMYK profile is read with the profile's 4 components, as `color_spaces`.
#[test]
fn components_of_the_drawing() {
    let data = data(
        &Doc::one(
            b"/C cs 0 0 0 1 sc 0 0 10 10 re f",
            "<</ColorSpace <</C [/ICCBased 100 0 R]>>>>",
        )
        .obj(100, &icc(3, &Icc::v4().bytes(&[])))
        .bytes(),
    );
    assert_eq!(spaces(&data), ["ICCBased 4 [page]"]);
    assert_eq!(data.profiles.len(), 1, "{:?}", data.profiles);
    assert_eq!(data.profiles[0].components, 4);
}

/// T2 (f): by the description (`null` first), then the bytes; not by object or by first use.
#[test]
fn order_by_description() {
    let a1 = v2("A");
    let a2 = Icc {
        id: *b"fedcba9876543210",
        ..Icc::v2()
    }
    .bytes(&[(b"desc", desc_tag(b"A"))]);
    // The "A" with the larger SHA-256 has the lower object number and is drawn first.
    let (larger, smaller) = if sha(&a1) > sha(&a2) {
        (a1, a2)
    } else {
        (a2, a1)
    };
    let data = data(
        &Doc::one(
            b"/B cs 1 0 0 sc 0 0 1 1 re f /L cs 1 0 0 sc 0 0 2 2 re f /S cs 1 0 0 sc 0 0 3 3 re f /N cs 1 0 0 sc 0 0 4 4 re f",
            "<</ColorSpace <</B [/ICCBased 100 0 R] /L [/ICCBased 101 0 R] /S [/ICCBased 102 0 R] /N [/ICCBased 103 0 R]>>>>",
        )
        .obj(100, &icc(3, &v2("B")))
        .obj(101, &icc(3, &larger))
        .obj(102, &icc(3, &smaller))
        .obj(103, &icc(3, b"x"))
        .bytes(),
    );
    assert_eq!(
        descriptions(&data),
        [
            None,
            Some("A".to_string()),
            Some("A".to_string()),
            Some("B".to_string())
        ]
    );
    assert_eq!(data.profiles[1].profile.sha256, sha(&smaller));
    assert_eq!(data.profiles[2].profile.sha256, sha(&larger));
}

/// The length of the profiles of T2 (g).
const BIG: usize = 64 << 10;

/// A distinct profile of [`BIG`] bytes: the description `P<index>` and a filler tag.
fn big(index: usize) -> Vec<u8> {
    let desc = desc_tag(format!("P{index}").as_bytes());
    let filler = BIG - (128 + 4 + 2 * 12 + desc.len());
    let bytes = Icc::v2().bytes(&[(b"desc", desc), (b"zzzz", vec![0; filler])]);
    assert_eq!(bytes.len(), BIG);
    bytes
}

/// The call ceiling of T2 (g): 11.5 profiles of decoded bytes.
fn limits() -> Limits {
    Limits {
        ceiling: Work {
            decoded: 753_664,
            ..Work::default()
        },
        ..Limits::default()
    }
}

/// One page drawing the eight profile objects 100–107, object `100 + index` is `profile(index)`.
fn eight_on_a_page(profile: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let mut content = String::new();
    let mut spaces = String::new();
    for index in 0..8 {
        content.push_str(&format!("/C{index} cs 1 0 0 sc 0 0 10 10 re f "));
        spaces.push_str(&format!("/C{index} [/ICCBased {} 0 R] ", 100 + index));
    }
    let mut doc = Doc::one(content.as_bytes(), &format!("<</ColorSpace <<{spaces}>>>>"));
    for index in 0..8 {
        doc = doc.obj(100 + index as u32, &profile(index));
    }
    doc.bytes()
}

/// The `info.limit` notes.
fn limit_notes(report: &Report) -> Vec<String> {
    report
        .notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .map(|note| note.text.clone())
        .collect()
}

/// T2 (g), item 1: the census charges the eight profiles, so reads 1–4 pass the call limit and
/// read 5 does not.
#[test]
fn call_limit_before_a_read() {
    let bytes = eight_on_a_page(|index| icc(3, &big(index)));
    let report = report_with(&bytes, &limits());
    assert_eq!(report.data.profiles.len(), 4, "{:?}", report.notes);
    let notes = limit_notes(&report);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("4 ICCBased profile objects"), "{notes:?}");
    assert_eq!(report.data.unread, Vec::<[u32; 2]>::new());
    assert_eq!(data(&bytes).profiles.len(), 8, "the default ceiling");
}

/// T2 (g), item 2: a read that stops at an image filter counts its decoded bytes too.
#[test]
fn failed_reads_count() {
    let bytes = eight_on_a_page(|index| {
        stream(
            "/N 3 /Filter [/FlateDecode /DCTDecode]",
            &ifpdf_cos::testing::zlib(&big(index)),
        )
    });
    let report = report_with(&bytes, &limits());
    assert!(
        report.data.profiles.is_empty(),
        "{:?}",
        report.data.profiles
    );
    let filters = report
        .notes
        .iter()
        .filter(|note| note.code == "info.value" && note.text.ends_with("profile: image filter"))
        .count();
    assert_eq!(filters, 4, "{:?}", report.notes);
    let notes = limit_notes(&report);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("4 ICCBased profile objects"), "{notes:?}");
}

/// T2 (g), item 3: one profile drawn on eight pages is read once per call.
#[test]
fn one_read_per_call() {
    let pages = (0..8)
        .map(|_| {
            Page::new(
                b"/C cs 1 0 0 sc 0 0 10 10 re f",
                "<</ColorSpace <</C [/ICCBased 100 0 R]>>>>",
            )
        })
        .collect();
    let report = report_with(
        &Doc::new(pages).obj(100, &icc(3, &big(0))).bytes(),
        &limits(),
    );
    assert_eq!(report.data.profiles.len(), 1, "{:?}", report.notes);
    assert_eq!(report.data.profiles[0].pages, [[1, 8]]);
    assert_eq!(report.data.unread, Vec::<[u32; 2]>::new());
    assert_eq!(limit_notes(&report), Vec::<String>::new());
}

/// T2 (g), item 4: a profile that fails to decode, drawn on two pages, gives one note.
#[test]
fn one_note_per_object() {
    let page = || {
        Page::new(
            b"/C cs 1 0 0 sc 0 0 10 10 re f",
            "<</ColorSpace <</C [/ICCBased 100 0 R]>>>>",
        )
    };
    let report = report_with(
        &Doc::new(vec![page(), page()])
            .obj(
                100,
                &stream("/N 3 /Filter /FlateDecode", b"\x78\x02\xff\xff\xff\xff"),
            )
            .bytes(),
        &limits(),
    );
    assert!(
        report.data.profiles.is_empty(),
        "{:?}",
        report.data.profiles
    );
    let notes = report
        .notes
        .iter()
        .filter(|note| note.text.contains("ICCBased profile 100 0"))
        .count();
    assert_eq!(notes, 1, "{:?}", report.notes);
}
