//! A stream read with the resources of several pages or fonts, and a font that is set by `/Font` of
//! an `ExtGState`: each is judged with every resource dictionary it is read with.
mod common;

use common::content::{form, page, report, stream};
use common::{ID, pdf};
use ifpdf_conform::{Part, Report};
use ifpdf_pdfa::{A1B, A2B};

/// An independent `/DefaultRGB`: DeviceRGB read with it is no Device colour (ISO 19005-2, 6.2.4.3).
const DEFAULT: &str = "/ColorSpace << /DefaultRGB [/CalRGB << /WhitePoint [0.95 1 1.09] >>] >>";

/// The rules of the findings, each as many times as it is found.
fn rules(bytes: &[u8], part: &'static Part) -> Vec<String> {
    let found = report(bytes, part).findings;
    found.iter().map(|found| found.rule.to_string()).collect()
}

fn count(bytes: &[u8], part: &'static Part, rule: &str) -> usize {
    rules(bytes, part)
        .iter()
        .filter(|found| *found == rule)
        .count()
}

/// Two pages (3 and 4), each with its own `/Resources` and content (5 and 6); `extras` from 7.
fn two_pages(resources: [&str; 2], contents: [&str; 2], extras: Vec<Vec<u8>>) -> Vec<u8> {
    let page = |own: &str, content: usize| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {content} 0 R \
             /Resources << {own} >> >>"
        )
        .into_bytes()
    };
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page(resources[0], 5),
        page(resources[1], 6),
        stream("", contents[0].as_bytes()),
        stream("", contents[1].as_bytes()),
    ];
    objects.extend(extras);
    pdf(&objects, ID)
}

/// A Type 3 font with the glyph `a` in object `glyph` and the resources `own`.
fn type3(glyph: usize, own: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
         /Widths [1000] /Resources << {own} >> >>"
    )
}

/// DeviceRGB in a form without `/Resources` that two pages draw, themselves or through a form that
/// has its own: the form is read with the resources of each page (ISO 32000-1, 7.8.3), so one page
/// without an independent `/DefaultRGB` is a violation, the first or the second. Catches a claim
/// given by the page that comes first; the one `rg` of the form is one place, however many pages
/// read it without `/DefaultRGB`.
#[test]
fn the_form_of_two_pages() {
    let texts = |first: &str, second: &str, name: &str, part, rule: &str| {
        let own = [first, second].map(|own| format!("{own} /XObject << /F 7 0 R /O 8 0 R >>"));
        let bytes = two_pages(
            [&own[0], &own[1]],
            [name; 2],
            vec![
                form("", b"1 0 0 rg 0 0 9 9 re f"),
                form("/Resources << /XObject << /F 7 0 R >> >>", b"/F Do"),
            ],
        );
        let found = report(&bytes, part).findings;
        let texts = found.into_iter().filter(|found| found.rule == rule);
        texts.map(|found| found.text).collect::<Vec<_>>()
    };
    let found = |first, second, name, part, rule| texts(first, second, name, part, rule).len();
    for name in ["/F Do", "/O Do"] {
        for (part, rule) in [(&A1B, "pdfa1:6.2.3.3-1"), (&A2B, "pdfa2:6.2.4.3-2")] {
            assert_eq!(found(DEFAULT, "", name, part, rule), 1, "{name} {rule}");
            assert_eq!(found("", DEFAULT, name, part, rule), 1, "{name} {rule}");
            let both = texts("", "", name, part, rule);
            assert_eq!(both.len(), 1, "{name} {rule}");
            assert!(both[0].ends_with("places: 1"), "{name} {rule}: {both:?}");
            assert_eq!(
                found(DEFAULT, DEFAULT, name, part, rule),
                0,
                "{name} {rule}"
            );
        }
    }
}

/// One glyph stream of two Type 3 fonts, a font a page: it is read with the resources of each.
/// Catches DeviceRGB and a state with `/CA 0.5` of the font that comes second, shown or only
/// selected (ISO 19005-1, 6.2.3.3 and 6.4).
#[test]
fn the_glyph_of_two_fonts() {
    let found = |fonts: [&str; 2], show: &str, glyph: &str, rule| {
        let own = fonts.map(|own| format!("/Font << /T {} >>", type3(7, own)));
        let bytes = two_pages(
            [&own[0], &own[1]],
            ["BT /T 12 Tf (a) Tj ET", &format!("BT /T 12 Tf {show} ET")],
            vec![stream("", format!("1000 0 d0 {glyph}").as_bytes())],
        );
        count(&bytes, &A1B, rule)
    };
    for show in ["(a) Tj", ""] {
        let red = |fonts| found(fonts, show, "1 0 0 rg 0 0 9 9 re f", "pdfa1:6.2.3.3-1");
        assert_eq!(red([DEFAULT, ""]), 1, "{show}");
        assert_eq!(red(["", DEFAULT]), 1, "{show}");
        assert_eq!(red([DEFAULT, DEFAULT]), 0, "{show}");
        let [opaque, half] = ["1", "0.5"].map(|ca| format!("/ExtGState << /G << /CA {ca} >> >>"));
        let state = |fonts| found(fonts, show, "/G gs 0 0 9 9 re S", "pdfa1:6.4-5");
        assert_eq!(state([&opaque, &half]), 1, "{show}");
        assert_eq!(state([&half, &opaque]), 1, "{show}");
        assert_eq!(state([&opaque, &opaque]), 0, "{show}");
    }
}

/// The font that `/Font` of an `ExtGState` sets (ISO 32000-1, Table 58), written in the state or by
/// a reference, gets the findings the same font gets when `Tf` selects it, shown or not. Catches a
/// font not embedded, and the glyph of a Type 3 font, that nobody judges.
#[test]
fn the_font_of_a_state() {
    let glyph = || stream("", b"1000 0 d0 1 0 0 rg 0 0 9 9 re f");
    let helvetica = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let faulty = "<< /Subtype /Type1 /BaseFont /Helvetica >>";
    for (part, font, show, least) in [
        (&A1B, helvetica, "(a) Tj", 1),
        (&A1B, helvetica, "", 0),
        (&A1B, faulty, "", 1),
        (&A1B, type3(5, "").as_str(), "(a) Tj", 1),
        (&A1B, type3(5, "").as_str(), "", 1),
    ] {
        let file = |resources: &str, select: &str| {
            let content = format!("BT {select} {show} ET");
            let extras = vec![glyph(), font.as_bytes().to_vec()];
            rules(&page(resources, content.as_bytes(), extras), part)
        };
        let by_name = file("/Font << /F 6 0 R >>", "/F 12 Tf");
        assert!(by_name.len() >= least, "{font} {show}: {by_name:?}");
        for named in [font, "6 0 R"] {
            let state = format!("/ExtGState << /G << /Font [{named} 12] >> >>");
            assert_eq!(file(&state, "/G gs"), by_name, "{named} {show}");
        }
    }
}

/// Two pages (3 and 4) with the keys `keys`; `extras` from 5.
fn annotated_pages(keys: [&str; 2], extras: Vec<Vec<u8>>) -> Vec<u8> {
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {keys} >>").into_bytes()
    };
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page(keys[0]),
        page(keys[1]),
    ];
    objects.extend(extras);
    pdf(&objects, ID)
}

/// An annotation with the appearance `appearance`.
fn square(appearance: usize) -> Vec<u8> {
    format!(
        "<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 4 /AP << /N {appearance} 0 R >> >>"
    )
    .into_bytes()
}

/// The pages of the places of rule `rule`.
fn pages_of(report: &Report, rule: &str) -> Vec<Option<u32>> {
    let found = report.findings.iter().filter(|found| found.rule == rule);
    found.map(|found| found.place.page).collect()
}

/// An appearance without `/Resources` in the annotations of two pages, one annotation object or two:
/// it is read with the resources of each page that lists it (ISO 32000-1, 7.8.3), so the page without
/// an independent `/DefaultRGB` is a violation, the first or the second, and the place names it.
/// Catches an appearance judged by the first page alone.
#[test]
fn the_appearance_of_two_pages() {
    let red = || form("", b"1 0 0 rg 0 0 9 9 re f");
    for (part, rule) in [(&A1B, "pdfa1:6.2.3.3-1"), (&A2B, "pdfa2:6.2.4.3-2")] {
        for shared in [true, false] {
            let file = |own: [&str; 2]| {
                let second = if shared { 5 } else { 6 };
                let keys = [(own[0], 5), (own[1], second)].map(|(own, annotation)| {
                    format!("/Resources << {own} >> /Annots [{annotation} 0 R]")
                });
                annotated_pages([&keys[0], &keys[1]], vec![square(7), square(7), red()])
            };
            let places = |own| pages_of(&report(&file(own), part), rule);
            assert_eq!(places([DEFAULT, ""]), [Some(2)], "{rule} {shared}");
            assert_eq!(places(["", DEFAULT]), [Some(1)], "{rule} {shared}");
            assert!(places([DEFAULT, DEFAULT]).is_empty(), "{rule} {shared}");
        }
    }
}

/// ISO 32000-1, 12.5.2: an annotation is in the `/Annots` of one page only (5.1-2, parts 2 and 3; a page
/// is its object). Two pages with one annotation or with one array are a fault, named once; one
/// annotation twice on a page, one page object twice in `/Kids` and an annotation of its own are not.
/// Part 1 has no such rule: its 5.1-2 is that of a repaired file. Catches a shared array missed and a
/// page counted by its number.
#[test]
fn an_annotation_belongs_to_one_page() {
    let own = |annots: &str| format!("/Resources << >> /Annots {annots}");
    let found = |annots: [&str; 2]| {
        let keys = annots.map(own);
        let array = b"[5 0 R]".to_vec();
        let extras = vec![
            square(7),
            square(7),
            form("/Resources << >>", b"0 0 9 9 re n"),
            array,
        ];
        let file = annotated_pages([&keys[0], &keys[1]], extras);
        assert!(pages_of(&report(&file, &A1B), "pdfa1:5.1-2").is_empty());
        pages_of(&report(&file, &A2B), "pdfa2:5.1-2")
    };
    assert_eq!(found(["[5 0 R]", "[5 0 R]"]), [Some(2)]);
    assert_eq!(found(["8 0 R", "8 0 R"]), [Some(2)]);
    assert_eq!(found(["8 0 R", "[6 0 R 5 0 R]"]), [Some(2)]);
    assert!(found(["[5 0 R]", "[6 0 R]"]).is_empty());
    assert!(found(["[5 0 R 5 0 R]", "[]"]).is_empty());
    let twice = pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {} >>",
                own("[4 0 R]")
            )
            .into_bytes(),
            square(5),
            form("/Resources << >>", b"0 0 9 9 re n"),
        ],
        ID,
    );
    assert!(pages_of(&report(&twice, &A2B), "pdfa2:5.1-2").is_empty());
}
