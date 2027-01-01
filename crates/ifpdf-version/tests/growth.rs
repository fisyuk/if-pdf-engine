//! Memory of the version change over pages and forms that share what they name: it grows with the
//! file, and the lists that a content stream or an annotation makes are counted. A binary of its
//! own: the counting allocator is global.
#[path = "../../ifpdf-flatten/tests/counting/mod.rs"]
mod counting;

use std::sync::Arc;

use counting::{asked, grows_as_a_sum, peak};
use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document, Object, Version};
use ifpdf_version::{Error, LOWER, Limits, Lower, Lowered, lower_threads, raise_to_2};

const GRAY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const RGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// Object 5 of [`file`]: optional content groups 6 (visible) and 7 (hidden) as properties.
const LAYERS: &str = "<< /Properties << /On 6 0 R /Off 7 0 R >> >>";

/// A PDF `version` with the page dictionaries `pages` (object 3 and on would move with their
/// number, so they stand last); the objects of `rest` have the numbers from 8.
fn file(version: &str, pages: &[String], resources: &str, rest: &[Vec<u8>]) -> Document {
    let first = 8 + rest.len();
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", first + i))
        .collect();
    let mut objects = vec![
        format!(
            "<< /Type /Catalog /Pages 2 0 R /Version /{version} \
             /OCProperties << /OCGs [6 0 R 7 0 R] /D << /OFF [7 0 R] >> >> >>"
        ),
        format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()),
        "null".to_owned(),
        "null".to_owned(),
        resources.to_owned(),
        "<< /Type /OCG /Name (on) >>".to_owned(),
        "<< /Type /OCG /Name (off) >>".to_owned(),
    ]
    .into_iter()
    .map(String::into_bytes)
    .collect::<Vec<_>>();
    objects.extend_from_slice(rest);
    objects.extend(pages.iter().map(|page| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] {page} >>").into_bytes()
    }));
    Document::open(
        Bytes::from(document(&objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("opens")
}

fn content(data: &str) -> Vec<u8> {
    stream_object(data.as_bytes(), "")
}

fn form(keys: &str, data: &str) -> Vec<u8> {
    let keys = format!("/Type /XObject /Subtype /Form /BBox [0 0 5 5] {keys}");
    stream_object(data.as_bytes(), &keys)
}

fn lower_to(doc: &mut Document, minor: u8, limits: &Limits) -> Result<Lowered, Error> {
    let change = Lower {
        version: Version { major: 1, minor },
        flatten: Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: Arc::from(GRAY),
                rgb: Arc::from(RGB),
                cmyk: Arc::from(COATED),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 8,
        }),
    };
    lower_threads(doc, &change, limits, 1)
}

fn walk(walk: usize) -> Limits {
    Limits {
        walk,
        ..Limits::for_ppi(72)
    }
}

fn refused(result: Result<Lowered, Error>, text: &str) {
    let error = result.expect_err("over the limit");
    assert_eq!(error.code, LOWER, "{error}");
    assert!(error.text.contains(text), "{error}");
}

/// Forms that share the resources naming all of them. Catches: the names listed for each form.
#[test]
fn forms_are_listed_once() {
    grows_as_a_sum("forms", (150, 150), |count, _| {
        let names: String = (0..count)
            .map(|i| format!("/F{i} {} 0 R ", 9 + i))
            .collect();
        let mut rest = vec![content("/F0 Do")];
        rest.extend((0..count).map(|_| form("/Resources 5 0 R", "")));
        let pages = ["/Contents 8 0 R /Resources 5 0 R".to_owned()];
        let resources = format!("<< /XObject << {names} >> >>");
        let mut doc = file("1.7", &pages, &resources, &rest);
        asked(|| lower_to(&mut doc, 4, &Limits::for_ppi(72)).expect("lowered")).1
    });
}

/// Two direct Type 3 fonts of one page object, each with a direct `/CharProcs`; two pages direct in
/// `/Kids`. Catches: a memory by the object number alone, which passes over the second.
#[test]
fn direct_dictionaries_are_told_apart() {
    let glyph = "500 0 0 0 5 5 d1 /OC /Off BDC 0 0 5 5 re f EMC";
    let font = |glyph: usize| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 5 5] /FontMatrix [.001 0 0 .001 0 0] \
             /FirstChar 97 /LastChar 97 /Widths [500] /Resources 5 0 R \
             /Encoding << /Differences [97 /a] >> /CharProcs << /a {glyph} 0 R >> >>"
        )
    };
    let page = format!(
        "/Contents 8 0 R /Resources << /Properties << /Off 7 0 R >> /Font << /A {} /B {} >> >>",
        font(9),
        font(10)
    );
    let rest = [
        content("BT /A 9 Tf (a) Tj /B 9 Tf (a) Tj ET"),
        content(glyph),
        content(glyph),
    ];
    let mut doc = file("1.7", &[page], LAYERS, &rest);
    let lowered = lower_to(&mut doc, 4, &Limits::for_ppi(72)).expect("lowered");
    assert_eq!(lowered.layers.expect("layers").hidden, 2);

    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 2 /MediaBox [0 0 9 9] /Kids [<< /Type /Page /Parent 2 0 R /Resources << >> >> \
         << /Type /Page /Parent 2 0 R /Resources << /ExtGState << /G << /TR /Identity >> >> >> >>] >>",
    ];
    let bytes = document(&objects.map(|object| object.as_bytes().to_vec()));
    let mut doc =
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("opens");
    assert_eq!(raise_to_2(&mut doc).expect_err("transfer").code, LOWER);
}

/// The elements of `/Annots` take 4 of `Limits::walk` for each page that names them, the states of
/// an appearance 1 for each naming. Catches: the lists of `layers::walk` without a charge; a limit
/// that the search for UTF-8 text turns into a line.
#[test]
fn annotations_and_states_are_charged() {
    let shared = |version: &str| {
        let list = format!("[{}]", "9 0 R ".repeat(50));
        let pages = vec!["/Annots 8 0 R".to_owned(); 50];
        let link = b"<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] >>".to_vec();
        file(version, &pages, "null", &[list.into_bytes(), link])
    };
    for (version, minor) in [("1.7", 4), ("2.0", 7)] {
        lower_to(&mut shared(version), minor, &walk(10_000)).expect("at the limit");
        let refusal = lower_to(&mut shared(version), minor, &walk(9_999));
        refused(refusal, "annotations");
    }
    let states: String = (0..50).map(|i| format!("/S{i} 9 0 R ")).collect();
    let annot = format!(
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (a) /Rect [0 0 5 5] /AS /S0 /AP << /N << {states} >> >> >>"
    );
    let pages = [format!("/Annots [{}]", "8 0 R ".repeat(50))];
    let rest = [annot.into_bytes(), form("", "")];
    let mut doc = file("1.7", &pages, "null", &rest);
    lower_to(&mut doc, 4, &walk(50 * 54)).expect("at the limit");
    let mut doc = file("1.7", &pages, "null", &rest);
    refused(lower_to(&mut doc, 4, &walk(50 * 54 - 1)), "annotations");
}

/// Catches: the operators of a stream held together.
#[test]
fn operators_are_not_held() {
    let run = |count: usize| {
        let mut doc = file(
            "1.7",
            &["/Contents 8 0 R".to_owned()],
            "null",
            &[content(&"n ".repeat(count))],
        );
        peak(|| lower_to(&mut doc, 4, &Limits::for_ppi(72)).expect("lowered")).1
    };
    let (small, large) = (run(100_000), run(200_000));
    println!("operators: peak {small}, then {large}");
    // The content itself is held: 2 bytes for an operator.
    assert!(large - small < 100_000 * 16, "{small}, then {large}");
}

/// The lists that hidden content makes are counted, balanced `q` are not, equal repeats are not
/// kept. Catches: a list without a bound; `q` charged one by one; a shared part charged twice.
#[test]
fn lists_of_a_stream_are_counted() {
    let page = "/Contents 8 0 R /Resources 5 0 R".to_owned();
    let hidden = |inner: &str| content(&format!("/OC /Off BDC {inner} EMC"));
    // The two marks and 50 operators, 4 each; then without room for the last.
    let paths = |pages: usize| {
        let pages = vec![page.clone(); pages];
        file("1.7", &pages, LAYERS, &[hidden(&"n f ".repeat(50))])
    };
    lower_to(&mut paths(1), 4, &walk(208)).expect("at the limit");
    lower_to(&mut paths(2), 4, &walk(208)).expect("a shared part is charged once");
    refused(lower_to(&mut paths(1), 4, &walk(207)), "optional content");
    // Text of a form whose mode is the caller's: the edit and the wait for the mode, 4 each.
    let text = |walk: &Limits| {
        let rest = [
            content("/F Do"),
            form(
                "/Resources << /Properties << /Off 7 0 R >> >>",
                &format!("/OC /Off BDC BT {} ET EMC", "() Tj ".repeat(50)),
            ),
        ];
        let resources = "<< /XObject << /F 9 0 R >> >>";
        let mut doc = file("1.7", std::slice::from_ref(&page), resources, &rest);
        lower_to(&mut doc, 4, walk)
    };
    text(&walk(408)).expect("at the limit");
    refused(text(&walk(407)), "optional content");
    // Graphics states and marked content by depth.
    let nested = |data: String| {
        let mut limits = Limits::for_ppi(72);
        limits.content.saves = 100;
        limits.content.marks = 100;
        let mut doc = file(
            "1.7",
            std::slice::from_ref(&page),
            LAYERS,
            &[content(&data)],
        );
        lower_to(&mut doc, 4, &limits)
    };
    nested("q Q /P BMC EMC ".repeat(500)).expect("balanced");
    for open in ["q ", "/P BMC ", "/P << >> BDC "] {
        nested(open.repeat(100)).expect("at the limit");
        refused(nested(open.repeat(101)), "nested deeper");
    }
    // Equal findings of a stream are one place.
    let image = "BI /W 1 /H 1 /CS /G /BPC 16 ID ab EI ".repeat(100);
    let clip = format!("BT 7 Tr {} ET", "() Tj ".repeat(100));
    let data = format!("{image} /OC /Off BDC {clip} EMC");
    let doc = file(
        "1.7",
        std::slice::from_ref(&page),
        LAYERS,
        &[content(&data)],
    );
    let version = Version { major: 1, minor: 4 };
    let census = ifpdf_version::census(&doc, version, &Limits::for_ppi(72)).expect("census");
    let places: Vec<usize> = census
        .features
        .iter()
        .filter(|found| found.class == ifpdf_version::Class::Refuse)
        .map(|found| found.places.len())
        .collect();
    assert_eq!(places, [1, 1]);
}

const MARKED: &str = "/P << /ActualText (\\357\\273\\277a) >> BDC EMC ";

/// A part read well under one page is converted, whatever stands beside it on another. Catches: the
/// spans of a failed reading remembered as done.
#[test]
fn a_failed_reading_leaves_its_lists_to_the_next_page() {
    let pages = [
        "/Contents [8 0 R 9 0 R]".to_owned(),
        "/Contents 8 0 R".to_owned(),
    ];
    let mut doc = file("2.0", &pages, "null", &[content(MARKED), content("(open")]);
    let lowered = lower_to(&mut doc, 7, &Limits::for_ppi(72)).expect("lowered");
    let lines: Vec<&str> = lowered
        .warnings
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("not searched"))
            .count(),
        1,
        "{lines:?}"
    );
    let parsed = doc
        .get(ifpdf_model::ObjId::new(8, 0))
        .expect("read")
        .expect("object");
    let ifpdf_model::Body::Stream(stream) = &parsed.body else {
        panic!("a stream");
    };
    let mut data = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 20);
    doc.decode(stream, 1 << 20, &mut work, |chunk| {
        data.extend_from_slice(chunk)
    })
    .expect("decoded");
    assert!(
        data.windows(2)
            .any(|pair| pair == b"\xFE\xFF" || pair == b"FE"),
        "{data:?}"
    );
}

/// Pages that share one content stream: it is read once, for the optional content and for the UTF-8
/// text. Catches: the operators of the stream read again for each page.
#[test]
fn a_shared_content_stream_is_read_once() {
    for (version, minor) in [("1.7", 4), ("2.0", 7)] {
        grows_as_a_sum("shared content", (20, 1_000), |count, size| {
            // Resources of their own: the content asks for nothing of them.
            let page = |i| format!("/Contents 8 0 R /Resources << /ExtGState << /G{i} << >> >> >>");
            let pages: Vec<String> = (0..count).map(page).collect();
            let data = format!("{MARKED} {}", "0 0 5 5 re f ".repeat(size));
            let mut doc = file(version, &pages, LAYERS, &[content(&data)]);
            asked(|| lower_to(&mut doc, minor, &Limits::for_ppi(72)).expect("lowered")).1
        });
    }
}

/// Pages that share one content, whose `/X` is a plain form on the first and a hidden one on the
/// second. Catches: the answer of the first page taken for the second, which leaves the hidden form
/// painted.
#[test]
fn a_shared_content_is_read_with_the_resources_of_each_page() {
    let page =
        |form: usize| format!("/Contents 8 0 R /Resources << /XObject << /X {form} 0 R >> >>");
    let rest = [
        content("/X Do"),
        form("", "0 0 5 5 re f"),
        form("/OC 7 0 R", "0 0 5 5 re f"),
    ];
    let mut doc = file("1.7", &[page(9), page(10)], "null", &rest);
    let lowered = lower_to(&mut doc, 4, &Limits::for_ppi(72)).expect("lowered");
    let report = lowered.layers.expect("layers");
    assert_eq!((report.operators, report.keys), (1, 1));
}

/// The spans of a stream that two pages show count for each page, as before.
#[test]
fn a_shared_stream_counts_for_each_page() {
    let pages = vec!["/Contents 8 0 R /Resources 5 0 R".to_owned(); 3];
    let data = content("/OC /Off BDC 0 0 5 5 re f EMC /OC /On BDC 0 0 5 5 re f EMC");
    let mut doc = file("1.7", &pages, LAYERS, &[data]);
    let lowered = lower_to(&mut doc, 4, &Limits::for_ppi(72)).expect("lowered");
    let report = lowered.layers.expect("layers");
    assert_eq!((report.spans, report.hidden, report.operators), (6, 3, 3));
    let catalog = doc.catalog();
    assert!(!matches!(
        catalog.get(b"OCProperties"),
        Some(Object::Dict(_))
    ));
}
