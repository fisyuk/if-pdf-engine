//! The version change: lowering with flattening and optional content, the refusal before
//! any edit, raising to PDF 2.0. Synthetic inputs.
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_cos::File;
use ifpdf_cos::testing::compare::compare;
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Document, Limits, ObjId, Object, SaveOptions, Version};
use ifpdf_version::{LOWER, Lower, lower, raise_to_2};

const GRAY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const RGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

fn v(major: u8, minor: u8) -> Version {
    Version { major, minor }
}

fn stream(entries: &str, data: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// A PDF 1.7 file with a classic table; object 1 is the catalog.
fn pdf(objects: &[(u32, String)]) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = objects.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    let mut last = 0;
    for (number, body) in &sorted {
        for gap in last + 1..*number {
            rows.push((gap, Row::Free(0)));
        }
        let at = builder.obj(*number, 0, body.as_bytes());
        rows.push((*number, Row::At(at, 0)));
        last = *number;
    }
    let xref = builder.table(&rows, &format!("/Size {} /Root 1 0 R", last + 1));
    builder.startxref(xref);
    builder.0
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

fn limits() -> ifpdf_version::Limits {
    ifpdf_version::Limits::for_ppi(72)
}

fn flatten() -> ifpdf_flatten::Flatten {
    ifpdf_flatten::Flatten {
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
    }
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// E1 (a): a page under `/ca 0.5` and a page without transparency, catalog `/Version /1.7`.
#[test]
fn lowering_flattens_below_1_4_only() {
    let source = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R /Version /1.7 >>".into()),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] /MediaBox [0 0 100 100] >>".into(),
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /ExtGState << /G 7 0 R >> >> >>"
                .into(),
        ),
        (
            4,
            stream("", "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 0 0 0.7 0.1 k 5 5 40 40 re f"),
        ),
        (5, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".into()),
        (6, stream("", "0.2 0.4 0 0 k 0 0 100 100 re f")),
        (7, "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>".into()),
    ]);
    let mut doc = open(&source);
    let lowered = lower(
        &mut doc,
        &Lower {
            version: v(1, 4),
            flatten: None,
        },
        &limits(),
    )
    .unwrap();
    assert!(lowered.flattened.is_empty());
    assert_eq!(changed(&doc), BTreeSet::from([1]));
    assert_eq!(doc.version(), v(1, 4));
    let out = open(&saved(&doc));
    assert_eq!(out.header(), v(1, 4));
    assert!(out.catalog().get(b"Version").is_none());

    let mut doc = open(&source);
    let lowered = lower(
        &mut doc,
        &Lower {
            version: v(1, 3),
            flatten: Some(flatten()),
        },
        &limits(),
    )
    .unwrap();
    assert_eq!(lowered.flattened, vec![1]);
    assert_eq!(doc.version(), v(1, 3));
    assert!(doc.catalog().get(b"Version").is_none());
    let touched = changed(&doc);
    assert!(
        !touched.contains(&5) && !touched.contains(&6),
        "{touched:?}"
    );
    assert_eq!(open(&saved(&doc)).version(), v(1, 3));
}

/// The page planes at 72 ppi: names and samples.
fn raster(doc: &Document) -> Vec<Vec<(Vec<u8>, Vec<u16>)>> {
    (1..=doc.page_count())
        .map(|number| {
            let page = doc.page(number).unwrap().unwrap();
            let rendered =
                ifpdf_render::render(doc, &page, &ifpdf_render::Options::new(72)).unwrap();
            rendered
                .plates
                .planes
                .iter()
                .map(|plane| {
                    let samples = match &plane.samples {
                        ifpdf_render::Samples::U8(values) => {
                            values.iter().map(|value| u16::from(*value)).collect()
                        }
                        ifpdf_render::Samples::U16(values) => values.clone(),
                    };
                    (plane.name.as_bytes().to_vec(), samples)
                })
                .collect()
        })
        .collect()
}

/// Every `/OC` key of every object and every `/OC` marked-content tag of every stream.
fn oc_left(doc: &Document) -> Vec<String> {
    fn keys(object: &Object, out: &mut Vec<String>, at: u32) {
        match object {
            Object::Dict(dict) => {
                for (key, value) in dict.iter() {
                    if key.as_bytes() == b"OC" {
                        out.push(format!("/OC key in object {at}"));
                    }
                    keys(value, out, at);
                }
            }
            Object::Array(items) => items.iter().for_each(|item| keys(item, out, at)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let store = doc.store();
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        let Some(parsed) = doc.get(ObjId::new(number, r#gen)).unwrap() else {
            continue;
        };
        match &parsed.body {
            Body::Object(object) => keys(object, &mut out, number),
            Body::Stream(stream) => {
                keys(&Object::Dict(stream.dict.clone()), &mut out, number);
                let mut data = Vec::new();
                doc.decode(stream, 1 << 24, &mut Work::new(1 << 24), |chunk| {
                    data.extend_from_slice(chunk)
                })
                .unwrap();
                if data.windows(4).any(|w| w == b"/OC " || w == b"/OC/") {
                    out.push(format!("/OC tag in stream {number}"));
                }
            }
        }
    }
    out
}

/// The `oc` input: optional content groups 10 (on) and 11 (off by `default`), a hidden span that
/// sets a colour and a `cm` before a visible fill that relies on both, a form with hidden `/OC`, a
/// visible form whose content holds a hidden span, a tiling pattern whose cell holds a hidden
/// span, an annotation with hidden `/OC`, one with visible `/OC`, and one without `/OC` whose
/// `/AP /N` has hidden `/OC` (ISO 32000-2, 8.11.3.3).
fn oc_input(default: &str, page: &str) -> Vec<u8> {
    let properties = "/Properties << /on 10 0 R /off 11 0 R >>";
    pdf(&[
        (
            1,
            format!("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [10 0 R 11 0 R] /D {default} >> >>"),
        ),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
        ),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [20 0 R 22 0 R 24 0 R] /Resources << {properties} /XObject << /Fm 12 0 R /Fv 13 0 R >> /Pattern << /Pat 14 0 R >> /Font << /F1 15 0 R >> >> >>"),
        ),
        (4, stream("", page)),
        (10, "<< /Type /OCG /Name (on) >>".into()),
        (11, "<< /Type /OCG /Name (off) >>".into()),
        (
            12,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /OC 11 0 R",
                "0 0 0 1 k 100 0 50 50 re f",
            ),
        ),
        (
            13,
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 200 200] /OC 10 0 R /Resources << {properties} >>"),
                "/OC /off BDC 0 0 0 1 k 0 150 20 20 re f EMC 0 1 0 0 k 30 150 20 20 re f",
            ),
        ),
        (
            14,
            stream(
                &format!("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << {properties} >>"),
                "0 0 1 0 k 0 0 5 5 re f /OC /off BDC 1 0 0 0 k 5 5 5 5 re f EMC",
            ),
        ),
        (15, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into()),
        (
            20,
            "<< /Type /Annot /Subtype /Square /Rect [150 150 190 190] /F 4 /OC 11 0 R /AP << /N 21 0 R >> >>".into(),
        ),
        (
            21,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                "1 0 0 0 k 0 0 40 40 re f",
            ),
        ),
        (
            22,
            "<< /Type /Annot /Subtype /Square /Rect [150 100 190 140] /F 4 /OC 10 0 R /AP << /N 23 0 R >> >>".into(),
        ),
        (
            23,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                "0 1 0 0 k 0 0 40 40 re f",
            ),
        ),
        (
            24,
            "<< /Type /Annot /Subtype /Square /Rect [100 100 140 140] /F 4 /AP << /N 25 0 R >> >>"
                .into(),
        ),
        (
            25,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /OC 11 0 R",
                "0 0 1 0 k 0 0 40 40 re f",
            ),
        ),
    ])
}

const PAINT: &str = "/OC /on BDC 0 0 1 0 k 10 10 30 30 re f EMC \
     /OC /off BDC 1 0 0 0 k 0 0.5 0 0 k 1 0 0 1 10 0 cm 50 50 30 30 re f EMC \
     60 60 20 20 re f /Fm Do /Fv Do /Pattern cs /Pat scn 0 100 50 50 re f";

/// E1 (b): hidden painting removed, its state kept, every carrier walked: the raster of the
/// lowered document equals the input's and no `/OC` is left; at 1.5 nothing changes.
#[test]
fn lowering_resolves_optional_content() {
    for default in ["<< /OFF [11 0 R] >>", "<< /BaseState /OFF /ON [10 0 R] >>"] {
        let source = oc_input(default, PAINT);
        let before = raster(&open(&source));
        let mut doc = open(&source);
        let lowered = lower(
            &mut doc,
            &Lower {
                version: v(1, 4),
                flatten: None,
            },
            &limits(),
        )
        .unwrap();
        assert!(lowered.layers.is_some());
        // Written as after flattening (`ifpdf-flatten` T11): the removed annotation is unreachable.
        let out = doc
            .save(&SaveOptions {
                strip_unreachable: true,
                ..SaveOptions::default()
            })
            .unwrap()
            .bytes;
        let out = open(out.as_ref());
        assert!(raster(&out) == before, "{default}: the raster differs");
        assert!(out.catalog().get(b"OCProperties").is_none());
        assert_eq!(oc_left(&out), Vec::<String>::new(), "{default}");

        let mut doc = open(&source);
        lower(
            &mut doc,
            &Lower {
                version: v(1, 5),
                flatten: None,
            },
            &limits(),
        )
        .unwrap();
        assert!(changed(&doc).is_empty());
    }
}

/// One content stream of two pages of which only the first is transparent: the flattening replaces
/// it on that page alone, so the optional content and the UTF-8 text go from it for the other one.
#[test]
fn a_stream_of_a_flattened_page_is_lowered_for_the_other_page() {
    let page = |alpha: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 60] /Contents 5 0 R /Resources << /ExtGState << /G << /ca {alpha} >> >> /Properties << /off 6 0 R >> >> >>"
        )
    };
    let content = "/OC /off BDC 0 0 0 1 k 0 0 20 20 re f EMC \
         /Span << /ActualText <EFBBBF41> >> BDC /G gs 0 1 0 0 k 30 30 20 20 re f EMC";
    let source = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> /Version /2.0 >>".into()),
        (2, "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".into()),
        (3, page("0.5")),
        (4, page("1")),
        (5, stream("", content)),
        (6, "<< /Type /OCG /Name (off) >>".into()),
    ]);
    let before = raster(&open(&source));
    let mut doc = open(&source);
    let change = Lower {
        version: v(1, 3),
        flatten: Some(flatten()),
    };
    let lowered = lower(&mut doc, &change, &limits()).unwrap();
    assert_eq!((lowered.flattened, lowered.strings), (vec![1], 1));
    let out = open(&saved(&doc));
    assert!(raster(&out)[1] == before[1]);
    assert_eq!(oc_left(&out), Vec::<String>::new());
}

/// E1 (b): a hidden showing in a text object that continues after `EMC`, and hidden clip text
/// (`7 Tr`) in a text object closed inside the span: `version.lower`, nothing edited.
#[test]
fn lowering_refuses_hidden_text_it_cannot_remove() {
    for page in [
        "BT /F1 12 Tf 10 10 Td /OC /off BDC (a) Tj EMC (b) Tj ET",
        "/OC /off BDC BT /F1 12 Tf 7 Tr 10 10 Td (a) Tj ET EMC 0 0 1 0 k 0 0 50 50 re f",
    ] {
        let mut doc = open(&oc_input("<< /OFF [11 0 R] >>", page));
        let error = lower(
            &mut doc,
            &Lower {
                version: v(1, 4),
                flatten: None,
            },
            &limits(),
        )
        .unwrap_err();
        assert_eq!(error.code, LOWER, "{page}: {error}");
        assert!(changed(&doc).is_empty(), "{page}");
    }
}

/// E1 (c): a JBIG2 image lowered to 1.3 refuses naming the filter and the object, before any edit;
/// the filter given directly or by an indirect name.
#[test]
fn lowering_refuses_before_any_edit() {
    for filter in ["/JBIG2Decode", "7 0 R"] {
        let source = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".into(),
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Im 5 0 R >> /ExtGState << /G 6 0 R >> >> >>"
                .into(),
        ),
        (4, stream("", "/G gs 100 0 0 100 0 0 cm /Im Do")),
        (
            5,
            stream(
                &format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 /ImageMask true /Filter {filter}"),
                "x",
            ),
        ),
        (6, "<< /Type /ExtGState /ca 0.5 >>".into()),
        (7, "/JBIG2Decode".into()),
    ]);
        let plain = saved(&open(&source));
        let mut doc = open(&source);
        let error = lower(
            &mut doc,
            &Lower {
                version: v(1, 3),
                flatten: Some(flatten()),
            },
            &limits(),
        )
        .unwrap_err();
        assert_eq!(error.code, LOWER, "{filter}");
        assert!(error.text.contains("JBIG2Decode"), "{filter}: {error}");
        assert_eq!(error.object, Some(ObjId::new(5, 0)), "{filter}");
        assert_eq!(saved(&doc), plain, "{filter}");
    }
}

fn tr_input(extgstate: &str) -> Vec<u8> {
    pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 100 100] >>".into(),
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /ExtGState << /G 5 0 R >> >> >>"
                .into(),
        ),
        (4, stream("", "/G gs 0 0.5 1 0 k 0 0 50 50 re f")),
        (5, extgstate.into()),
    ])
}

/// E2: `/TR` refuses with the document unchanged; `/TR2 /Default` and none give header 2.0 with
/// every object byte for byte.
#[test]
fn raising_to_2_changes_the_header_only() {
    let mut doc = open(&tr_input("<< /Type /ExtGState /TR /Identity >>"));
    let error = raise_to_2(&mut doc).unwrap_err();
    assert_eq!(error.code, LOWER);
    assert!(changed(&doc).is_empty());
    assert_eq!(doc.version(), v(1, 7));
    for extgstate in [
        "<< /Type /ExtGState /TR2 /Default >>",
        "<< /Type /ExtGState /LW 2 >>",
    ] {
        let mut doc = open(&tr_input(extgstate));
        raise_to_2(&mut doc).unwrap();
        assert!(changed(&doc).is_empty());
        let bytes = saved(&doc);
        assert!(bytes.starts_with(b"%PDF-2.0"));
        let output = File::open(Bytes::from(bytes), &Limits::default()).unwrap();
        compare(doc.store(), &output, &BTreeSet::new()).unwrap();
    }
}
