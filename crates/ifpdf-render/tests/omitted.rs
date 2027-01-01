//! The records of the objects a page leaves out: kinds, masks, small pages, the contract and
//! its exceptions.

use std::sync::Arc;

use ifpdf_model::{Bytes, Document, ExternalFiles, Limits, ObjId, Painted, Repair};
use ifpdf_render::{
    KeptDocument, Omissions, Omitted, Options, REASONS, Rendered, RepairedSet, Samples, Window,
    render, render_rows,
};

#[path = "common/omitted.rs"]
mod pages;

use ifpdf_cos::testing::zlib;
use pages::{KINDS, dict, kinds_pdf, pdf, stream};

fn rendered(bytes: Vec<u8>, options: &Options) -> Rendered {
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("open");
    let page = doc.page(1).expect("page 1").expect("page");
    render(&doc, &page, options).expect("render")
}

/// The record's note is among the page's warnings or repairs, code and text.
fn noted(rendered: &Rendered, record: &Omitted) -> bool {
    rendered
        .warnings
        .iter()
        .chain(&rendered.repairs)
        .any(|w| w.code == record.code && w.text == record.text)
}

/// The byte position of the `n`-th (from 0) occurrence of the instruction `operator` (its
/// operands, then the operator) in `content`.
fn at(content: &str, operator: &str, n: usize) -> usize {
    content
        .match_indices(operator)
        .nth(n)
        .map(|(i, _)| i)
        .expect("the operator")
}

/// Whether `text` holds an internal key, which no record text may hold: a census task
/// key (`R5+`, `R9 tiling`) or a census feature key (`gs_repair`, `gs_compositor`).
///
fn holds_key(text: &str) -> bool {
    let task = |word: &str| {
        word.strip_prefix('R').is_some_and(|rest| {
            let digits = rest.trim_end_matches('+');
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        })
    };
    text.contains("gs-repair")
        || text.contains("gs_")
        || text.contains("S1-")
        || text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '+'))
            .any(task)
}

/// Whether a plate of `rendered` (at `ppi`) holds ink inside `[left, bottom, right, top]` of the
/// page's default user space.
fn marks(rendered: &Rendered, [left, bottom, right, top]: [f64; 4], ppi: f64) -> bool {
    let plates = &rendered.plates;
    let s = ppi / 72.0;
    let height = f64::from(plates.height);
    let (x0, x1) = ((left * s).ceil() as u32, (right * s).floor() as u32);
    let (y0, y1) = (
        (height - top * s).ceil() as u32,
        (height - bottom * s).floor() as u32,
    );
    let at = |x: u32, y: u32| (y * plates.width + x) as usize;
    plates.planes.iter().any(|plane| {
        (y0..y1).any(|y| {
            (x0..x1).any(|x| match &plane.samples {
                Samples::U8(v) => v[at(x, y)] != 0,
                Samples::U16(v) => v[at(x, y)] != 0,
            })
        })
    })
}

/// One record the kinds page must hold.
struct Want {
    kind: Painted,
    reason: &'static str,
    clause: Option<&'static str>,
    bounds: Option<[f64; 4]>,
    object: Option<u32>,
    stream: Option<u32>,
    offset: Option<usize>,
    whole: bool,
}

fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

/// The kinds and masks of the kinds page: each record by hand from the page's numbers, its
/// note among the page's notes, no internal key in its text.
#[test]
fn kinds() {
    let rendered = rendered(kinds_pdf(), &Options::new(72));
    let set = &rendered.omitted;
    let k = |instruction: &str| Some(at(KINDS, instruction, 0));
    let table = "ISO 32000-2 Table 63";
    let wants = [
        // The second `/Contents` part: its file does not exist (the reader's skip).
        Want {
            kind: Painted::Stream,
            reason: "external_file",
            clause: None,
            bounds: None,
            object: Some(5),
            stream: Some(3),
            offset: None,
            whole: true,
        },
        Want {
            kind: Painted::Fill,
            reason: "colour",
            clause: Some(table),
            bounds: Some([10.0, 10.0, 30.0, 30.0]),
            object: None,
            stream: Some(4),
            offset: k("f Q"),
            whole: true,
        },
        // `4 w`: widened by 2.
        Want {
            kind: Painted::Stroke,
            reason: "colour",
            clause: Some(table),
            bounds: Some([38.0, 8.0, 62.0, 32.0]),
            object: None,
            stream: Some(4),
            offset: k("S Q"),
            whole: true,
        },
        // `2 w`: widened by 1; the fill is drawn.
        Want {
            kind: Painted::FillStroke,
            reason: "colour",
            clause: Some(table),
            bounds: Some([69.0, 9.0, 91.0, 31.0]),
            object: None,
            stream: Some(4),
            offset: k("B Q"),
            whole: false,
        },
        // The second glyph's procedure draws an image of DCT data that holds no image: the
        // show's record with the box of that glyph, `/FontBBox [0 0 1000 1000]` × 0.001 × 10 at
        // (100 + 10, 10).
        Want {
            kind: Painted::Text,
            reason: "image_data",
            clause: None,
            bounds: Some([110.0, 10.0, 120.0, 20.0]),
            object: Some(9),
            stream: Some(4),
            offset: k("(ab) Tj"),
            whole: false,
        },
        // The unit square through `20 0 0 10 30 40 cm`.
        Want {
            kind: Painted::Image,
            reason: "image_data",
            clause: None,
            bounds: Some([30.0, 40.0, 50.0, 50.0]),
            object: Some(6),
            stream: Some(4),
            offset: k("/Im Do"),
            whole: true,
        },
        Want {
            kind: Painted::InlineImage,
            reason: "image_dict",
            clause: Some("ISO 32000-2 Table 87"),
            bounds: Some([60.0, 40.0, 70.0, 50.0]),
            object: None,
            stream: Some(4),
            offset: k("BI"),
            whole: true,
        },
        // The inner `Do` of the form, at offset 0 of its content; its `/BBox` on the page.
        Want {
            kind: Painted::Form,
            reason: "form_loop",
            clause: None,
            bounds: Some([0.0, 0.0, 200.0, 200.0]),
            object: Some(7),
            stream: Some(7),
            offset: Some(0),
            whole: true,
        },
        // The clip `100 180 0 0 re`, which holds no pixel: the shading's checks run before the
        // empty-area return (a refused shading's `/BBox` is not read).
        Want {
            kind: Painted::Shading,
            reason: "shading",
            clause: Some("ISO 32000-2 8.7.4.4"),
            bounds: Some([100.0, 180.0, 100.0, 180.0]),
            object: Some(8),
            stream: Some(4),
            offset: k("/Sh sh"),
            whole: true,
        },
        Want {
            kind: Painted::XObject,
            reason: "resource_missing",
            // The family's clause of a skipped operator.
            clause: Some("ISO 32000-2 7.8.3"),
            bounds: None,
            object: None,
            stream: Some(4),
            offset: k("/Missing Do"),
            whole: true,
        },
        // `gs q f Q f`: one record of the ExtGState, at its `gs`, for both paints.
        Want {
            kind: Painted::Form,
            reason: "mask_dropped",
            clause: None,
            bounds: None,
            object: Some(11),
            stream: Some(4),
            offset: k("/GN gs"),
            whole: false,
        },
        // `/BBox [0 0 10 10]` through `/Matrix [1 0 0 1 2 3]` and the `cm` of the `gs` (100,
        // 100), not of the paint (105, 105); the second `gs` of `/GM` paints nothing.
        Want {
            kind: Painted::Form,
            reason: "mask_dropped",
            clause: None,
            bounds: Some([102.0, 103.0, 112.0, 113.0]),
            object: Some(13),
            stream: Some(4),
            offset: k("/GM gs"),
            whole: false,
        },
        // Drawn without its `/Mask`.
        Want {
            kind: Painted::Image,
            reason: "mask_dropped",
            clause: Some("ISO 32000-2 8.9.6.4"),
            bounds: Some([160.0, 40.0, 190.0, 70.0]),
            object: Some(15),
            stream: Some(4),
            offset: k("/Mi Do"),
            whole: false,
        },
        // The appearance of a `Link` whose `/Border` is a number: its `/Rect`.
        Want {
            kind: Painted::Annotation,
            reason: "annotation_appearance",
            clause: Some("ISO 32000-2 Table 166"),
            bounds: Some([150.0, 150.0, 190.0, 190.0]),
            object: Some(14),
            stream: None,
            offset: None,
            whole: true,
        },
    ];
    assert!(set.more.is_empty(), "{set:#?}");
    assert_eq!(set.list.len(), wants.len(), "{set:#?}");
    for want in &wants {
        let found: Vec<&Omitted> = set
            .list
            .iter()
            .filter(|r| r.kind == want.kind && r.reason == want.reason)
            .filter(|r| r.object == want.object.map(id))
            .collect();
        let [record] = found[..] else {
            panic!("{:?} {}: {found:#?}", want.kind, want.reason);
        };
        assert!(REASONS.iter().any(|(r, _)| *r == record.reason));
        assert!(noted(&rendered, record), "{record:#?}");
        assert!(!holds_key(&record.text), "{record:#?}");
        assert_eq!(record.clause, want.clause, "{record:#?}");
        let bounds = record.bounds.map(|b| [b.left, b.bottom, b.right, b.top]);
        assert_eq!(bounds, want.bounds, "{record:#?}");
        assert_eq!(record.stream, want.stream.map(id), "{record:#?}");
        assert_eq!(record.offset, want.offset, "{record:#?}");
        assert_eq!(record.whole, want.whole, "{record:#?}");
    }
    // `whole` of the `B`: the page shows its fill.
    assert!(marks(&rendered, [71.0, 11.0, 89.0, 29.0], 72.0));
}

/// The broken image of the small pages: DCT data that holds no image (SOI, then EOI).
fn broken_image() -> (String, Option<Vec<u8>>) {
    stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /DCTDecode",
        b"\xff\xd8\xff\xd9",
    )
}

/// A one-page PDF of 200 × 200 pt: object 4 the content `content`, `resources` the page's,
/// `catalog` more keys of the catalog, `more` the objects from 5 on.
fn page_pdf(
    content: &str,
    resources: &str,
    catalog: &str,
    more: Vec<(String, Option<Vec<u8>>)>,
) -> Vec<u8> {
    let mut objects = vec![
        dict(&format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )),
        stream("", content.as_bytes()),
    ];
    objects.extend(more);
    pdf(&objects)
}

/// The tiling page of the contract: a cell of 10 × 10 drawing the broken image, a fill of the
/// whole page (400 tiles).
fn tiling_pdf() -> Vec<u8> {
    page_pdf(
        "/Pattern cs /P scn 0 0 200 200 re f",
        "/Pattern << /P 5 0 R >>",
        "",
        vec![
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources << /XObject << /Ig 6 0 R >> >>",
                b"q 10 0 0 10 0 0 cm /Ig Do Q",
            ),
            broken_image(),
        ],
    )
}

/// The Type 3 page of the contract: a `d0` glyph drawing the broken image, shown twice in one
/// string.
fn type3_pdf() -> Vec<u8> {
    page_pdf(
        "BT /T3 50 Tf 20 50 Td (aa) Tj ET",
        "/Font << /T3 5 0 R >>",
        "",
        vec![
            dict(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a] >> \
                 /FirstChar 97 /LastChar 97 /Widths [1000] \
                 /Resources << /XObject << /Ig 7 0 R >> >> >>",
            ),
            stream("", b"1000 0 d0 q 1000 0 0 1000 0 0 cm /Ig Do Q"),
            broken_image(),
        ],
    )
}

/// The small pages: a path part and an empty path, a form drawn twice, the broken image in
/// hidden content, a `/Contents` part the reader skips.
#[test]
fn small_pages() {
    // A `re` with a string operand refuses the page without the draft (a gs repair kind not
    // drawn); under the draft it gives its own reason.
    let mut draft = Options::new(72);
    draft.draft = true;
    for (content, bounds, whole) in [
        // The fill takes the first `re` and leaves the second out.
        (
            "0 g 10 10 20 20 re 30 (x) 20 20 re f",
            Some([10.0, 10.0, 30.0, 30.0]),
            false,
        ),
        // Only that `re`: the paint has no path left.
        ("0 g 30 (x) 20 20 re f", None, true),
    ] {
        let rendered = rendered(page_pdf(content, "", "", vec![]), &draft);
        let [record] = &rendered.omitted.list[..] else {
            panic!("{content}: {:#?}", rendered.omitted);
        };
        assert!(noted(&rendered, record), "{record:#?}");
        assert_eq!(
            (record.kind, record.reason, record.whole),
            (Painted::Fill, "operands", whole),
            "{content}"
        );
        assert_eq!(record.offset, Some(at(content, "30 (x)", 0)), "{content}");
        let got = record.bounds.map(|b| [b.left, b.bottom, b.right, b.top]);
        assert_eq!(got, bounds, "{content}");
    }
    // A form drawn twice, its broken image at the form's `20 0 0 20 0 0 cm`: two records, each
    // occurrence's bounds.
    let content = "q 20 0 0 20 0 0 cm /Ig Do Q";
    let twice = rendered(
        page_pdf(
            "q 1 0 0 1 10 10 cm /Fm Do Q q 1 0 0 1 100 100 cm /Fm Do Q",
            "/XObject << /Fm 5 0 R >>",
            "",
            vec![
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 50 50] \
                     /Resources << /XObject << /Ig 6 0 R >> >>",
                    content.as_bytes(),
                ),
                broken_image(),
            ],
        ),
        &Options::new(72),
    );
    let bounds: Vec<_> = twice
        .omitted
        .list
        .iter()
        .map(|r| {
            assert_eq!(
                (r.kind, r.reason, r.object, r.stream, r.offset, r.whole),
                (
                    Painted::Image,
                    "image_data",
                    Some(id(6)),
                    Some(id(5)),
                    Some(at(content, "/Ig Do", 0)),
                    true
                ),
                "{r:#?}"
            );
            r.bounds.map(|b| [b.left, b.bottom, b.right, b.top])
        })
        .collect();
    assert_eq!(
        bounds,
        [
            Some([10.0, 10.0, 30.0, 30.0]),
            Some([100.0, 100.0, 120.0, 120.0])
        ]
    );
    // The inline image of the kinds page in an optional content group that is off: hidden
    // content is not an omission.
    let hidden = rendered(
        page_pdf(
            "/OC /L BDC q 10 0 0 10 60 40 cm \
             BI /W 2 /H 2 /IM true /BPC 8 ID \x00\x00\x00\x00 EI Q EMC",
            "/Properties << /L 5 0 R >>",
            "/OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>",
            vec![dict("<< /Type /OCG /Name (L) >>")],
        ),
        &Options::new(72),
    );
    assert!(hidden.omitted.list.is_empty(), "{:#?}", hidden.omitted);
    assert!(hidden.omitted.more.is_empty());
    // A second `/Contents` part of a filter the engine cannot read: under the gs reading the
    // reader skips it (one Stream record of that part).
    let bytes = pdf(&[
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [4 0 R 5 0 R] >>"),
        stream("", b"0 g 0 0 10 10 re f"),
        stream("/Filter /Foo", b"0 g 20 20 10 10 re f"),
    ]);
    let doc = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("open");
    let page = doc.page(1).expect("page 1").expect("page");
    let skipped = render(&doc, &page, &Options::new(72)).expect("render");
    let [record] = &skipped.omitted.list[..] else {
        panic!("{:#?}", skipped.omitted);
    };
    assert!(noted(&skipped, record), "{record:#?}");
    assert_eq!(
        (record.kind, record.object, record.whole),
        (Painted::Stream, Some(id(5)), true)
    );
    // A `TJ` whose second element is a name: nothing of it is shown, a whole record.
    let content = "BT /F1 12 Tf 10 10 Td [(A) /X (B)] TJ ET";
    let tj = rendered(
        page_pdf(
            content,
            "/Font << /F1 5 0 R >>",
            "",
            vec![dict(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            )],
        ),
        &Options::new(72),
    );
    let [record] = &tj.omitted.list[..] else {
        panic!("{:#?}", tj.omitted);
    };
    assert!(noted(&tj, record), "{record:#?}");
    assert_eq!(
        (record.kind, record.reason, record.offset, record.whole),
        (
            Painted::Text,
            "operands",
            Some(at(content, "[(A) /X (B)] TJ", 0)),
            true
        )
    );
    // An appearance whose `/Matrix` scales by 10^-50: flat in float32, not in the exact chain;
    // left out whole, bounds its `/Rect`.
    let tiny = format!("0.{}1", "0".repeat(49));
    let flat = rendered(
        pdf(&[
            dict("<< /Type /Catalog /Pages 2 0 R >>"),
            dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            dict(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                 /Annots [5 0 R] >>",
            ),
            stream("", b"0 g 0 0 10 10 re f"),
            dict("<< /Type /Annot /Subtype /Square /F 4 /Rect [10 10 50 50] /AP << /N 6 0 R >> >>"),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Matrix [{tiny} 0 0 {tiny} 0 0]"
                ),
                b"0 g 0 0 10 10 re f",
            ),
        ]),
        &Options::new(72),
    );
    let [record] = &flat.omitted.list[..] else {
        panic!("{:#?}", flat.omitted);
    };
    assert!(noted(&flat, record), "{record:#?}");
    assert_eq!(
        (record.kind, record.reason, record.object, record.whole),
        (
            Painted::Annotation,
            "annotation_appearance",
            Some(id(5)),
            true
        )
    );
    assert_eq!(
        record.bounds.map(|r| [r.left, r.bottom, r.right, r.top]),
        Some([10.0, 10.0, 50.0, 50.0])
    );
    // Under the gs reading, an annotation with an appearance and no `/Subtype`, and a widget
    // with no field: each left out whole, as gs skips it (`resource_kind`, bounds its `/Rect`).
    // The same widget without `/AP` has nothing to draw: no record.
    let bytes = pdf(&[
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Annots [5 0 R 6 0 R 7 0 R] >>",
        ),
        stream("", b"0 g 0 0 10 10 re f"),
        dict("<< /Type /Annot /F 4 /Rect [10 10 50 50] /AP << /N 8 0 R >> >>"),
        dict("<< /Type /Annot /Subtype /Widget /F 4 /Rect [60 10 100 50] /AP << /N 8 0 R >> >>"),
        dict("<< /Type /Annot /Subtype /Widget /F 4 /Rect [110 10 150 50] >>"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            b"0 g 0 0 10 10 re f",
        ),
    ]);
    let doc = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("open");
    let page = doc.page(1).expect("page 1").expect("page");
    let skipped = render(&doc, &page, &Options::new(72)).expect("render");
    let found: Vec<_> = skipped
        .omitted
        .list
        .iter()
        .map(|record| {
            assert!(noted(&skipped, record), "{record:#?}");
            (
                record.kind,
                record.reason,
                record.object,
                record.bounds.map(|r| [r.left, r.bottom, r.right, r.top]),
                record.whole,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                Painted::Annotation,
                "resource_kind",
                Some(id(5)),
                Some([10.0, 10.0, 50.0, 50.0]),
                true
            ),
            (
                Painted::Annotation,
                "resource_kind",
                Some(id(6)),
                Some([60.0, 10.0, 100.0, 50.0]),
                true
            ),
        ]
    );
    // Three annotations whose `/AP` the gs reading leaves out (a reference loop): printed
    // (`/F 4`), hidden (`/F 6`), not printed (no `/F`): a record of the printed one only.
    let bytes = pdf(&[
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Annots [5 0 R 6 0 R 7 0 R] >>",
        ),
        stream("", b"0 g 0 0 10 10 re f"),
        dict("<< /Type /Annot /Subtype /Square /F 4 /Rect [10 10 50 50] /AP 8 0 R >>"),
        dict("<< /Type /Annot /Subtype /Square /F 6 /Rect [60 10 90 50] /AP 8 0 R >>"),
        dict("<< /Type /Annot /Subtype /Square /Rect [100 10 140 50] /AP 8 0 R >>"),
        dict("9 0 R"),
        dict("8 0 R"),
    ]);
    let doc = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("open");
    let page = doc.page(1).expect("page 1").expect("page");
    let annots = render(&doc, &page, &Options::new(72)).expect("render");
    let [record] = &annots.omitted.list[..] else {
        panic!("{:#?}", annots.omitted);
    };
    assert!(noted(&annots, record), "{record:#?}");
    assert_eq!(
        (record.kind, record.object, record.reason),
        (Painted::Annotation, Some(id(5)), "annotation_appearance")
    );
}

/// The three sets of `bytes`, what was left out, what was drawn with a repair and what a warning
/// notes, along the axes of the contract, each `==` the render's at 72 ppi: resolution, threads 1
/// and 4 with bands of 16 rows, two passes by the memory plan and by a served plan, a kept store
/// put by a render and served at a second one (`stored`: the store keeps the page), and its whole
/// replay. The window leaves the axes (a window reports only what it processes); D4: a put
/// without a window serves renders without one.
fn contract(bytes: Vec<u8>, stored: bool) {
    let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default()).expect("open"));
    let page = doc.page(1).expect("page 1").expect("page");
    let sets = |rendered: Rendered| (rendered.omitted, rendered.repaired, rendered.noted);
    let at = |options: &Options| sets(render(&doc, &page, options).expect("render"));
    let first = at(&Options::new(72));
    let check =
        |axis: &str, set: (Omissions, RepairedSet, RepairedSet)| assert_eq!(set, first, "{axis}");
    for ppi in [36, 300] {
        check(&format!("{ppi} ppi"), at(&Options::new(ppi)));
    }
    let rows = |options: &Options| {
        let mut calls = 0u32;
        let rendered = render_rows(&doc, &page, options, &mut |_, _| {
            calls += 1;
            Ok(())
        })
        .expect("rows");
        (sets(rendered), calls)
    };
    for threads in [1, 4] {
        let mut options = Options::new(72);
        options.threads = threads;
        options.band_rows = 16;
        check(&format!("threads {threads}"), rows(&options).0);
    }
    // Two passes of 100 rows by the memory plan (phase A in each); a budget of 100 rows of the
    // four plates twice (4 · 200 · 2 bytes a row) serves the passes from one phase A.
    let mut memory = Options::new(72);
    memory.pass_rows = 100;
    let mut served = Options::new(72);
    served.pass_bytes = 100 * 4 * 200 * 2;
    for (axis, options) in [("memory plan", memory), ("served plan", served)] {
        let (set, calls) = rows(&options);
        assert!(calls >= 2, "{axis}: {calls} passes");
        check(axis, set);
    }
    // Bands on the fill list, so that a render without a window puts a page record.
    //
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    let mut options = Options::new(72);
    options.threads = 4;
    options.band_rows = 16;
    options.kept = Some(kept.clone());
    check("put", at(&options));
    let hits = kept.stats().page_hits;
    check("served", at(&options));
    // The store keeps no page with a tiling cell or a Type 3 glyph (its stats hold no item).
    if stored {
        assert!(kept.stats().page_hits > hits, "not served");
    }
    kept.replay_whole(true);
    check("whole replay", at(&options));
}

/// A content stream that ends early: the record's place and clause, one at every entry of a stream
/// decoded once, and in hidden content only what may have swallowed the `EMC` of a section the cut
/// stream opened itself.
#[test]
fn early_ends() {
    const DRAW: &str = "0 0 9 9 re f ";
    const LAYER: &str = "/OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 9 9]";
    // One stored block of RFC 1951, 3.2.4, cut after its second fill of four.
    let data = DRAW.repeat(4);
    let size = data.len() as u16;
    let mut cut = vec![0x78, 0x01, 1];
    cut.extend(size.to_le_bytes());
    cut.extend((!size).to_le_bytes());
    cut.extend(&data.as_bytes()[..2 * DRAW.len()]);
    let layer = || dict("<< /Type /OCG /Name (L) >>");
    let whole = "BI /W 40 /H 40 /BPC 8 /CS /G ID abcd EI ";
    type Row = (
        Painted,
        &'static str,
        &'static str,
        Option<u32>,
        (u32, usize),
    );
    let case = |content: &str, more: Vec<(String, Option<Vec<u8>>)>, wants: &[Row]| {
        let resources = "/Properties << /L 5 0 R >> /XObject << /Fm 6 0 R >>";
        let out = rendered(page_pdf(content, resources, LAYER, more), &Options::new(72));
        let got: Vec<_> = (out.omitted.list.iter())
            .map(|r| {
                (
                    r.kind, r.reason, r.clause, r.object, r.stream, r.offset, r.whole,
                )
            })
            .collect();
        let wants: Vec<_> = (wants.iter())
            .map(|&(kind, reason, clause, object, (stream, offset))| {
                let place = (Some(id(stream)), Some(offset));
                (
                    kind,
                    reason,
                    Some(clause),
                    object.map(id),
                    place.0,
                    place.1,
                    false,
                )
            })
            .collect();
        assert_eq!(got, wants, "{content}");
        assert!(out.omitted.list.iter().all(|r| noted(&out, r)), "{content}");
        out
    };
    let (string, image) = ("ISO 32000-2 7.3.4", "ISO 32000-2 8.9.7");
    let (stream_kind, inline) = (Painted::Stream, Painted::InlineImage);

    let content = format!("{DRAW}(abc");
    let row = (stream_kind, "truncated", string, None, (4, DRAW.len()));
    case(&content, vec![layer()], &[row]);
    // The page's own stream: what is missing may have stood after the `EMC`.
    let content = format!("/OC /L BDC {DRAW}(abc");
    let row = (
        stream_kind,
        "truncated",
        string,
        None,
        (4, at(&content, "(abc", 0)),
    );
    case(&content, vec![layer()], &[row]);
    let content = format!("{DRAW}0 0 m 9 9 l");
    let row = (
        stream_kind,
        "truncated",
        "ISO 32000-2 8.2",
        None,
        (4, content.len()),
    );
    case(&content, vec![layer()], &[row]);
    let content = format!("{DRAW}BI /W 4 /H 4 /BPC 8 /CS /G ID abc");
    let row = (inline, "truncated", image, None, (4, at(&content, "BI", 0)));
    case(&content, vec![layer()], &[row]);

    // One decode, two entries.
    let content = "/Fm Do /Fm Do";
    let row = |n| {
        let clause = "ISO 32000-2 7.4.4";
        (
            stream_kind,
            "truncated",
            clause,
            Some(6),
            (4, at(content, "/Fm Do", n)),
        )
    };
    let packed = stream(&format!("{form} /Filter /FlateDecode"), &cut);
    case(content, vec![layer(), packed], &[row(0), row(1)]);

    // The image is painted with a repair, and the operators after its `EI` are lost.
    let content = format!("{whole}{DRAW}");
    let row = (inline, "image_data", image, None, (4, 0));
    let out = case(&content, vec![layer()], &[row]);
    let mut repaired = out.repaired.list.iter();
    assert!(
        repaired.any(|r| (r.kind, r.reason) == (inline, "image_data")),
        "{:#?}",
        out.repaired
    );
    // It swallows the `EMC`: the visible fill after it is lost.
    let content = format!("/OC /L BDC {whole}EMC {DRAW}");
    let row = (
        inline,
        "image_data",
        image,
        None,
        (4, at(&content, "BI", 0)),
    );
    case(&content, vec![layer()], &[row]);

    // A form cut in a hidden section of its own, called where it shows and in a hidden section of
    // the page.
    let own = format!("/OC /L BDC {DRAW}(abc");
    let resources = format!("{form} /Resources << /Properties << /L 5 0 R >> >>");
    let hiding = || stream(&resources, own.as_bytes());
    let place = (6, at(&own, "(abc", 0));
    let row = (stream_kind, "truncated", string, None, place);
    case("/Fm Do", vec![layer(), hiding()], &[row]);
    case("/OC /L BDC /Fm Do EMC", vec![layer(), hiding()], &[]);

    // What a hidden form loses is hidden.
    let broken = stream(form, format!("{DRAW}(abc").as_bytes());
    case("/OC /L BDC /Fm Do EMC", vec![layer(), broken], &[]);
}

/// The record a tiling or Type 3 case asserts before its axes: one record, `kind` the outer
/// paint's, its bounds, `whole` false.
fn one_record(set: &Omissions, kind: Painted, bounds: Option<[f64; 4]>, object: u32) {
    let [record] = &set.list[..] else {
        panic!("{set:#?}");
    };
    assert!(set.more.is_empty(), "{set:#?}");
    assert_eq!(
        (record.kind, record.reason, record.object, record.whole),
        (kind, "image_data", Some(id(object)), false),
        "{record:#?}"
    );
    let got = record.bounds.map(|b| [b.left, b.bottom, b.right, b.top]);
    assert_eq!(got, bounds, "{record:#?}");
}

/// The repairs page of the contract: drawn whole, each object with a repair: a fill in a space the
/// page does not have, an image short of its last row, a mesh broken after its first triangle, two
/// shows in a font whose program does not read, a tiling fill and a Type 3 show that hold the first
/// two, an annotation whose `/Rect` has no width. The Type 3 show runs down the page by its `Tm`,
/// four glyphs of 40 pt from y = 190, so that they lie in different passes. The notes: a fill, one
/// in the cell and one in the glyph, each with the colour of an `sc` in a Separation space, and a
/// form without area. The ink is `/Black`: a spot would add a fifth plate to the four of the served
/// plan's budget.
fn repaired_pdf() -> Vec<u8> {
    let sep = "/ColorSpace << /Sep [/Separation /Black /DeviceCMYK << /FunctionType 2 \
               /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    let inner = format!("/Resources << /XObject << /Is 5 0 R >> {sep} >>");
    let mut mesh = b"\x00\x00\x00\x40\x00\xff\x00\x40\x00\x00\xff\x40".to_vec();
    mesh.extend(b"\x03\x0a\x0a\x00");
    let mut objects = vec![
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Annots [13 0 R] /Resources << /XObject << /Is 5 0 R /Fe 15 0 R >> \
             /Shading << /Sh 6 0 R >> /Font << /F 7 0 R /T3 10 0 R >> \
             /Pattern << /P 12 0 R >> {sep} >> >>",
        )),
        stream(
            "",
            b"q /Nope cs 10 10 20 20 re f Q q 20 0 0 20 40 10 cm /Is Do Q \
              q 70 10 20 20 re W n /Sh sh Q BT /F 20 Tf 10 90 Td (aa) Tj (a) Tj ET \
              q /Sep cs .5 sc 10 140 10 10 re f Q \
              q /Pattern cs /P scn 10 40 80 40 re f Q \
              BT /T3 40 Tf 0 -1 1 0 150 190 Tm (aaaa) Tj ET /Fe Do",
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /ASCIIHexDecode",
            b"4080>",
        ),
        stream(
            "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /BitsPerFlag 8 /Decode [0 200 0 200 0 1]",
            &mesh,
        ),
    ];
    objects.extend([
        dict(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Foo /FirstChar 97 /LastChar 97 \
             /Widths [500] /Encoding /WinAnsiEncoding /FontDescriptor 8 0 R >>",
        ),
        dict(
            "<< /Type /FontDescriptor /FontName /Foo /Flags 32 /FontBBox [0 -200 1000 900] \
             /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 9 0 R >>",
        ),
        stream(
            "/Length1 12",
            b"\x00\x01\x00\x00\x00\x09\x00\x80\x00\x03\x00\x10",
        ),
        dict(&format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 11 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> \
             /FirstChar 97 /LastChar 97 /Widths [1000] {inner} >>"
        )),
        stream(
            "",
            b"1000 0 d0 /Nope cs 0 0 1000 1000 re f q 500 0 0 500 0 0 cm /Is Do Q \
              /Sep cs .5 sc 0 500 500 500 re f",
        ),
        stream(
            &format!(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 {inner}"
            ),
            b"/Nope cs 0 0 5 5 re f q 5 0 0 5 5 5 cm /Is Do Q /Sep cs .5 sc 5 0 5 5 re f",
        ),
        dict(
            "<< /Type /Annot /Subtype /Square /Rect [100 20 100 40] /F 4 \
             /AP << /N 14 0 R >> >>",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
            b"0 g 0 0 20 20 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 50 0]",
            b"0 g 0 0 50 50 re f",
        ),
    ]);
    pdf(&objects)
}

/// The contract: the kinds page with its masks, the tiling page (400 tiles, one record of the
/// fill), the Type 3 page (the glyph shown twice, one record of the show with the box of the
/// first glyph: `/FontBBox [0 0 1000 1000]` × 0.001 × 50 at (20, 50)) and the repairs page.
///
#[test]
fn contract_holds() {
    contract(kinds_pdf(), true);
    let tiling = tiling_pdf();
    one_record(
        &rendered(tiling.clone(), &Options::new(72)).omitted,
        Painted::Fill,
        Some([0.0, 0.0, 200.0, 200.0]),
        5,
    );
    contract(tiling, false);
    let type3 = type3_pdf();
    one_record(
        &rendered(type3.clone(), &Options::new(72)).omitted,
        Painted::Text,
        Some([20.0, 50.0, 70.0, 100.0]),
        5,
    );
    contract(type3, false);
    let repaired = repaired_pdf();
    let out = rendered(repaired.clone(), &Options::new(72));
    assert!(out.omitted.is_empty(), "{:#?}", out.omitted);
    let kinds: Vec<_> = out
        .repaired
        .list
        .iter()
        .map(|r| (r.kind, r.reason))
        .collect();
    let want = [
        (Painted::Fill, "colour_space"),
        (Painted::Image, "image_data"),
        (Painted::Shading, "shading"),
        (Painted::Text, "font"),
        (Painted::Text, "font"),
        (Painted::Fill, "colour_space"),
        (Painted::Fill, "image_data"),
        (Painted::Text, "colour_space"),
        (Painted::Text, "image_data"),
        (Painted::Annotation, "annotation"),
    ];
    assert_eq!(kinds, want, "{:#?}", out.repaired);
    let notes: Vec<_> = (out.noted.list.iter())
        .map(|r| (r.kind, r.reason))
        .collect();
    let want = [
        (Painted::Fill, "colour_operator"),
        (Painted::Fill, "colour_operator"),
        (Painted::Text, "colour_operator"),
        (Painted::Form, "form_empty"),
    ];
    assert_eq!(notes, want, "{:#?}", out.noted);
    // The box of the first glyph, the device's record (the image) as the interpreter's.
    for record in &out.repaired.list[7..9] {
        let got = record.bounds.map(|b| [b.left, b.bottom, b.right, b.top]);
        assert_eq!(got, Some([150.0, 150.0, 190.0, 190.0]), "{record:#?}");
    }
    contract(repaired, false);
}

/// The exceptions and the records run: a cell no tile runs at 36 ppi, the `matrix` record and a
/// page-level draft record.
#[test]
fn exceptions() {
    // A glyph clip of a 4 pt period at (100, 100): about 0.4 pt square, no pixel centre at 36
    // ppi (centres every 2 pt, on odd coordinates), several at 300; the tiling page's cell under it.
    let clipped = page_pdf(
        "BT /F 4 Tf 7 Tr 100 100 Td (.) Tj ET /Pattern cs /P scn 0 0 200 200 re f",
        "/Pattern << /P 5 0 R >> /Font << /F 7 0 R >>",
        "",
        vec![
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources << /XObject << /Ig 6 0 R >> >>",
                b"0 g 0 0 10 10 re f q 10 0 0 10 0 0 cm /Ig Do Q",
            ),
            broken_image(),
            dict("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ],
    );
    let page = [0.0, 0.0, 200.0, 200.0];
    let low = rendered(clipped.clone(), &Options::new(36));
    let high = rendered(clipped, &Options::new(300));
    assert!(!marks(&low, page, 36.0), "marks at 36 ppi");
    assert!(marks(&high, page, 300.0), "no marks at 300 ppi");
    one_record(&low.omitted, Painted::Fill, Some(page), 5);
    assert_eq!(low.omitted, high.omitted);
    // The same clip over a cell that strokes and shows text with a shading pattern the device
    // refuses (an Indexed space with a `/Function`, 8.7.4.4): the records run checks the stroke
    // and the show as the drawn cell does.
    let shaded = page_pdf(
        "BT /F 4 Tf 7 Tr 100 100 Td (.) Tj ET /Pattern cs /P scn 0 0 200 200 re f",
        "/Pattern << /P 5 0 R >> /Font << /F 7 0 R >>",
        "",
        vec![
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources << /Pattern << /S 6 0 R >> /Font << /F 7 0 R >> >>",
                b"/Pattern CS /S SCN 1 w 0 0 m 10 10 l S \
                  /Pattern cs /S scn BT /F 8 Tf 1 1 Td (x) Tj ET",
            ),
            dict(
                "<< /PatternType 2 /Shading << /ShadingType 2 \
                 /ColorSpace [/Indexed /DeviceRGB 1 <ff000000ff00>] /Coords [0 0 10 0] \
                 /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>",
            ),
            dict("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ],
    );
    let low = rendered(shaded.clone(), &Options::new(36));
    let high = rendered(shaded, &Options::new(300));
    assert!(!marks(&low, page, 36.0), "marks at 36 ppi");
    let kinds: Vec<_> = low
        .omitted
        .list
        .iter()
        .map(|record| (record.kind, record.reason, record.whole))
        .collect();
    assert_eq!(
        kinds,
        [
            (Painted::Fill, "shading", false),
            (Painted::Fill, "shading", false)
        ],
        "{:#?}",
        low.omitted
    );
    assert_eq!(low.omitted, high.omitted);
    // `matrix`: the gs chain of `1e38 0 0 1e38 0 0 cm` is finite at 36 ppi (0.5 · 10³⁸) and not
    // at 300 (4.2 · 10³⁸ past the largest `f32`); a thin line of 100 pt.
    let huge = page_pdf(
        "q 1e38 0 0 1e38 0 0 cm 0 w 0 0 m 1e-36 1e-36 l S Q",
        "",
        "",
        vec![],
    );
    let low = rendered(huge.clone(), &Options::new(36));
    assert!(low.omitted.list.is_empty(), "{:#?}", low.omitted);
    let high = rendered(huge, &Options::new(300));
    let [record] = &high.omitted.list[..] else {
        panic!("{:#?}", high.omitted);
    };
    assert_eq!((record.kind, record.reason), (Painted::Stroke, "matrix"));
    assert_eq!(record.code, "pdf.gs_limit");
    assert!(noted(&high, record), "{record:#?}");
    // A JPX image of e-sRGB (`colr` 20, patched into `rgb8_97_ict.jp2`, 96 × 64): a kind the engine
    // does not draw yet, its `unmodelled` record, equal at 36 and 300 ppi, in user words; its bounds
    // are the unit square under the `cm`. Without the draft, which leaves this image out with its
    // own `draft` record.
    //
    let mut e_srgb = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2").to_vec();
    let colr = e_srgb.windows(5).position(|w| w == b"colr\x01").unwrap();
    e_srgb[colr + 7..colr + 11].copy_from_slice(&20u32.to_be_bytes());
    let jpx = page_pdf(
        "q 100 0 0 100 50 50 cm /Im Do Q",
        "/XObject << /Im 5 0 R >>",
        "",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 96 /Height 64 /Filter /JPXDecode",
            &e_srgb,
        )],
    );
    let low = rendered(jpx.clone(), &Options::new(36));
    let high = rendered(jpx, &Options::new(300));
    let [record] = &low.omitted.list[..] else {
        panic!("{:#?}", low.omitted);
    };
    assert_eq!(
        (record.kind, record.reason, record.object),
        (Painted::Image, "unmodelled", Some(id(5)))
    );
    let bounds = record.bounds.map(|b| [b.left, b.bottom, b.right, b.top]);
    assert_eq!(bounds, Some([50.0, 50.0, 150.0, 150.0]));
    // The code of a kind the engine does not draw yet and the user words of the kind.
    assert_eq!(record.code, "render.unmodelled");
    assert!(!holds_key(&record.text), "{record:#?}");
    assert_eq!(low.omitted, high.omitted);
    // A `B` under `/BM /CompatibleOverprint`, a blend mode ISO 32000-2 11.6.3 does not name: the
    // fill and then the stroke are drawn with and without the draft, nothing left out, no
    // record, its `pdf.content` note naming 11.6.3; the same at 36 and 300 ppi. A window off the
    // page culls the `B`, so its note does not arise there.
    let content = "/C gs 0 g 2 w 10 10 50 50 re B";
    let compatible = page_pdf(
        content,
        "/ExtGState << /C << /BM /CompatibleOverprint >> >>",
        "",
        vec![],
    );
    for ppi in [36, 300] {
        for draft in [false, true] {
            let mut options = Options::new(ppi);
            options.draft = draft;
            for window in [
                None,
                Some(Window {
                    x: -50,
                    y: -50,
                    width: 10,
                    height: 10,
                }),
            ] {
                options.window = window;
                let out = rendered(compatible.clone(), &options);
                assert!(out.omitted.list.is_empty(), "{:#?}", out.omitted);
                let note = out
                    .warnings
                    .iter()
                    .filter(|w| w.code == "pdf.content" && w.text.contains("11.6.3"))
                    .count();
                assert_eq!(note, usize::from(window.is_none()), "{:#?}", out.warnings);
            }
        }
    }
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails first.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A page 32 × 32 pt with the image XObject of `entries` and `data` (object 5) on the square
/// 8…24 pt, and the objects `more` from object 6 on.
fn image_pdf(entries: &str, data: &[u8], more: &[(String, Option<Vec<u8>>)]) -> Vec<u8> {
    let mut objects = vec![
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 32 32] /Contents 4 0 R \
             /Resources << /XObject << /Im1 5 0 R >> >> >>",
        ),
        stream("", b"q 16 0 0 16 8 8 cm /Im1 Do Q"),
        stream(&format!("/Type /XObject /Subtype /Image {entries}"), data),
    ];
    objects.extend_from_slice(more);
    pdf(&objects)
}

/// (a) The file longer than the work left (the refusal kept: `render.not_ready`); (b) a short file
/// whose `/FFilter /FlateDecode` unpacks past it (the refusal kept: `render.limit`; rows painted
/// before the limit: marks). (c) The bytes of (b) embedded: `render.limit`, a limit of the call
/// (the skip widened to embedded data). (d), (e) The file of (a) as the image's `/SMask` and
/// `/Mask` stream: the image left out the same way (the mask's refusal of the page kept, or the
/// image painted without its mask).
///
///
///
#[test]
fn external_image_over_the_image_work() {
    let folder = std::env::temp_dir().join(format!(
        "ifpdf-render-omitted-external-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).expect("folder");
    let _cleanup = Cleanup(folder.clone());
    // 256 × 256 gray samples: 65536 bytes against an image work of 16384, so the decode of (b)
    // passes rows before its limit.
    let samples = vec![0x40u8; 256 * 256];
    let packed = zlib(&samples);
    assert!(packed.len() < 1024, "packed {}", packed.len());
    std::fs::write(folder.join("long.bin"), &samples).expect("long.bin");
    std::fs::write(folder.join("packed.bin"), &packed).expect("packed.bin");
    let mut options = Options::new(72);
    options.limits.image_work = 16384;
    let run = |bytes: Vec<u8>| {
        let mut doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("open");
        doc.set_external_files(ExternalFiles::InFolder(folder.clone()));
        let page = doc.page(1).expect("page 1").expect("page");
        render(&doc, &page, &options)
    };
    let gray = "/Width 256 /Height 256 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let small = "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let image = "/Type /XObject /Subtype /Image";
    let cases = [
        ("a", format!("{gray} /F (long.bin)"), None),
        (
            "b",
            format!("{gray} /F (packed.bin) /FFilter /FlateDecode"),
            None,
        ),
        (
            "d",
            format!("{small} /SMask 6 0 R"),
            Some(format!("{image} {gray} /F (long.bin)")),
        ),
        (
            "e",
            format!("{small} /Mask 6 0 R"),
            Some(format!(
                "{image} /ImageMask true /Width 256 /Height 256 /F (long.bin)"
            )),
        ),
    ];
    for (case, entries, mask) in cases {
        let data: &[u8] = if mask.is_some() { &[0x40; 64] } else { b"" };
        let more: Vec<_> = mask.iter().map(|mask| stream(mask, b"")).collect();
        let rendered =
            run(image_pdf(&entries, data, &more)).unwrap_or_else(|e| panic!("{case}: {e}"));
        assert!(
            !marks(&rendered, [8.0, 8.0, 24.0, 24.0], 72.0),
            "{case}: the image is drawn"
        );
        let notes = rendered
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.external_file")
            .count();
        assert_eq!(notes, 1, "{case}: {:?}", rendered.warnings);
        let set = &rendered.omitted;
        assert!(
            set.more.is_empty() && set.list.len() == 1,
            "{case}: {set:?}"
        );
        let record = &set.list[0];
        assert_eq!(
            (record.reason, record.kind, record.whole),
            ("external_file", Painted::Image, true),
            "{case}"
        );
        assert!(noted(&rendered, record), "{case}: {record:?}");
    }
    let embedded = run(image_pdf(
        &format!("{gray} /Filter /FlateDecode"),
        &packed,
        &[],
    ));
    assert!(
        matches!(embedded, Err(ifpdf_render::Error::Limit { .. })),
        "c: {:?}",
        embedded.map(|r| r.warnings)
    );
}

/// Two images under one `/SMask` whose `/F` is a name, no file specification (Table 5; gs draws no
/// image under it, measure `images`, `m_smask_name`). Both are left out, each with its record, and
/// the rest of the page is drawn, under the stop switch too. Catches the page refused for such a
/// mask, and the second image without a record of its own: the list of notes holds their common
/// text once.
#[test]
fn images_under_one_mask_without_data() {
    let image = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8";
    let bytes = pdf(&[
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 32 32] /Contents 4 0 R \
             /Resources << /XObject << /Im1 5 0 R /Im2 6 0 R >> >> >>",
        ),
        stream(
            "",
            b"q 8 0 0 8 0 0 cm /Im1 Do Q q 8 0 0 8 12 0 cm /Im2 Do Q 24 0 8 8 re f",
        ),
        stream(&format!("{image} /SMask 7 0 R"), &[0x40; 64]),
        stream(&format!("{image} /SMask 7 0 R"), &[0x40; 64]),
        stream(&format!("{image} /F /FlateDecode"), &zlib(&[0xFF; 64])),
    ]);
    let limits = Limits::default();
    for stop in [false, true] {
        let bytes = Bytes::from(bytes.clone());
        let doc = match stop {
            false => Document::open(bytes, &limits),
            true => Document::open_gs_reading_stop(bytes, &limits, Repair::off()),
        }
        .expect("open");
        let page = doc.page(1).expect("page 1").expect("page");
        let rendered = render(&doc, &page, &Options::new(72)).expect("render");
        assert!(!marks(&rendered, [0.0, 0.0, 24.0, 32.0], 72.0), "{stop}");
        assert!(marks(&rendered, [24.0, 0.0, 32.0, 8.0], 72.0), "{stop}");
        let note = "Do: image: external stream file not named: /F is not a file specification: \
                    not drawn";
        let list = &rendered.omitted.list;
        assert_eq!(list.len(), 2, "{stop}: {list:?}");
        for record in list {
            assert_eq!(
                (record.reason, record.kind, record.whole),
                ("external_file", Painted::Image, true),
                "{stop}"
            );
            assert!(noted(&rendered, record), "{stop}: {record:?}");
        }
        let said = |w: &&ifpdf_model::Warning| w.code == "pdf.external_file" && w.text == note;
        assert_eq!(rendered.warnings.iter().filter(said).count(), 1, "{stop}");
    }
}

/// Font input the standard forbids leaves its show out with the record `font`, code
/// `pdf.content`, the note naming the clause: a TrueType program outside its format's bounds
/// (9.9; Type 1 with encrypted part shorter than 4 bytes), a Type 3 font without `/FontBBox`
/// (Table 110), a vertical CID font whose `/W2` does not parse (9.7.4.3, Table 115), two CMap
/// streams based on each other (9.7.5.3). A glyph of a font without a failed `/W2` whose position
/// is unknown (a Helvetica show after that vertical show, no `Td` between: the text position is
/// lost) keeps `render.unmodelled`. Each case catches its arm left on the other class, the last
/// one every no-width refusal relabelled.
#[test]
fn forbidden_font_input_is_pdf_content() {
    let descriptor = "/Type /FontDescriptor /FontName /Foo /Flags 4 /FontBBox [0 0 1000 1000] \
                      /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 1000 /StemV 80";
    type Objects = Vec<(String, Option<Vec<u8>>)>;
    type Case<'a> = (&'a str, &'a str, Objects, &'a str, &'a str, Option<&'a str>);
    let broken_t1 = b"%!PS-AdobeFont-1.0: Foo 1.0\neexec\nab";
    let cases: [Case<'_>; 5] = [
        (
            "broken program",
            "BT /F 50 Tf 20 50 Td (aa) Tj ET",
            vec![
                dict(
                    "<< /Type /Font /Subtype /Type1 /BaseFont /Foo /FirstChar 97 /LastChar 97 \
                     /Widths [500] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
                ),
                dict(&format!("<< {descriptor} /FontFile 7 0 R >>")),
                stream("/Length1 34 /Length2 2 /Length3 0", broken_t1),
            ],
            "pdf.content",
            "(ISO 32000-2 9.9)",
            Some("ISO 32000-2 9.9"),
        ),
        (
            "Type 3 without /FontBBox",
            "BT /F 50 Tf 20 50 Td (aa) Tj ET",
            vec![
                dict(
                    "<< /Type /Font /Subtype /Type3 /FontMatrix [0.001 0 0 0.001 0 0] \
                     /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] \
                     >> /FirstChar 97 /LastChar 97 /Widths [1000] >>",
                ),
                stream("", b"1000 0 d0 0 0 1000 1000 re f"),
            ],
            "pdf.content",
            "(ISO 32000-2 Table 110)",
            Some("ISO 32000-2 Table 110"),
        ),
        (
            "/W2 not by the table",
            "BT /F 50 Tf 20 150 Td <0001> Tj ET",
            vec![
                dict(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /Foo /Encoding /Identity-V \
                     /DescendantFonts [6 0 R] >>",
                ),
                dict(&format!(
                    "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Foo /CIDSystemInfo << \
                     /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor << \
                     {descriptor} >> /DW 1000 /W2 (x) >>"
                )),
            ],
            "pdf.content",
            "(ISO 32000-2 9.7.4.3, Table 115)",
            Some("ISO 32000-2 9.7.4.3"),
        ),
        (
            "CMap streams in a circle",
            "BT /F 50 Tf 20 150 Td <0001> Tj ET",
            vec![
                dict(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /Foo /Encoding 7 0 R \
                     /DescendantFonts [6 0 R] >>",
                ),
                dict(&format!(
                    "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Foo /CIDSystemInfo << \
                     /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor << \
                     {descriptor} >> /DW 1000 >>"
                )),
                stream("/Type /CMap /UseCMap 8 0 R", b"begincmap endcmap"),
                stream("/Type /CMap /UseCMap 7 0 R", b"begincmap endcmap"),
            ],
            "pdf.content",
            "(ISO 32000-2 9.7.5.3)",
            Some("ISO 32000-2 9.7.5.3"),
        ),
        (
            "no width, another cause",
            "BT /F 50 Tf 20 150 Td <0001> Tj /H 50 Tf (aa) Tj ET",
            vec![
                dict(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /Foo /Encoding /Identity-V \
                     /DescendantFonts [6 0 R] >>",
                ),
                dict(&format!(
                    "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Foo /CIDSystemInfo << \
                     /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor << \
                     {descriptor} >> /DW 1000 /W2 (x) >>"
                )),
                dict("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
            ],
            "render.unmodelled",
            "glyph position is unknown",
            None,
        ),
    ];
    for (name, content, objects, code, named, clause) in cases {
        let out = rendered(
            page_pdf(content, "/Font << /F 5 0 R /H 7 0 R >>", "", objects),
            &Options::new(72),
        );
        // The code of the engine's gap goes with the reason that is no loss of the file.
        let reason = match code {
            "render.unmodelled" => "unmodelled",
            _ => "font",
        };
        let fonts: Vec<&Omitted> = out
            .omitted
            .list
            .iter()
            .filter(|r| r.reason == reason)
            .collect();
        assert!(
            fonts.iter().any(|r| r.code == code
                && r.text.contains(named)
                && r.clause == clause
                && noted(&out, r)),
            "{name}: {:?}",
            out.omitted.list
        );
    }
}
