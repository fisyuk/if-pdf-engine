//! 'Boxes', 'Annotations', 'Pages', 'Walk and cycles', 'Call limit'.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeMap;
use std::time::Duration;

use common::*;
use ifpdf_info::{BoxName, InkKind, Limits, PageData, Work};
use ifpdf_model::BoxKind;

fn first(doc: &Doc) -> PageData {
    data(&doc.bytes()).pages.remove(0)
}

fn page(extra: &str) -> Doc {
    Doc::new(vec![Page::new(b"0 0 10 10 re f", "<<>>").extra(extra)])
}

#[test]
fn inherited_boxes_with_rotate() {
    let doc = Doc::new(vec![Page::new(b"", "<<>>").extra(" /Rotate 90")])
        .pages_extra(" /MediaBox [0 0 300 100] /CropBox [10 10 210 90]");
    let found = first(&doc);
    assert_eq!(found.rotate, Some(90));
    assert_eq!(found.size, Some([80.0, 200.0]));
    let boxes = found.boxes.expect("boxes");
    assert_eq!(boxes.media, [0.0, 0.0, 300.0, 100.0]);
    assert_eq!(boxes.crop, [10.0, 10.0, 210.0, 90.0]);
    assert_eq!(
        found.declared,
        Some(vec![BoxName::MediaBox, BoxName::CropBox])
    );
}

#[test]
fn user_unit() {
    let found = first(&page(" /MediaBox [0 0 100 50] /UserUnit 2"));
    assert_eq!(
        (found.size, found.user_unit),
        (Some([200.0, 100.0]), Some(2.0))
    );
    assert_eq!(found.boxes.expect("boxes").media, [0.0, 0.0, 100.0, 50.0]);
    let doc = page(" /MediaBox [0 0 100 50]").pages_extra(" /UserUnit 2");
    let found = first(&doc);
    assert_eq!(
        (found.size, found.user_unit),
        (Some([100.0, 50.0]), Some(1.0))
    );
}

#[test]
fn boxes_are_clipped_and_normalized() {
    let found = first(&page(" /MediaBox [0 0 600 200] /TrimBox [-10 -10 700 300]"));
    assert_eq!(found.boxes.expect("boxes").trim, [0.0, 0.0, 600.0, 200.0]);
    let outside = page(" /MediaBox [0 0 100 100] /TrimBox [200 200 300 300]");
    let bytes = outside.bytes();
    let doc = open(&bytes);
    let model = doc.page(1).expect("page").expect("page");
    let rect = model.effective(BoxKind::Trim).expect("box").value;
    let found = first(&outside);
    assert_eq!(
        found.boxes.expect("boxes").trim,
        [rect.left, rect.bottom, rect.right, rect.top]
    );
    assert_eq!(rect.right - rect.left, 0.0);
    let found = first(&page(" /MediaBox [600 200 0 0]"));
    assert_eq!(found.boxes.expect("boxes").media, [0.0, 0.0, 600.0, 200.0]);
    let found = first(&page(" /MediaBox [0 0 100 100] /TrimBox [0 0 50 50]"));
    assert_eq!(
        found.declared,
        Some(vec![BoxName::MediaBox, BoxName::TrimBox])
    );
}

#[test]
fn huge_size_is_null() {
    let big = format!("1{}.0", "0".repeat(307));
    let report = report(&page(&format!(" /MediaBox [-{big} 0 {big} 100] /UserUnit 1000")).bytes());
    let found = &report.data.pages[0];
    assert_eq!(found.size, None);
    assert!(found.boxes.is_some());
    assert!(codes(&report).iter().any(|code| code == "info.value"));
}

#[test]
fn annotations_count_printed_by_model() {
    let doc = Doc::new(vec![Page::new(b"", "<<>>").extra(
        " /MediaBox [0 0 200 200] /Annots [100 0 R 101 0 R 102 0 R 103 0 R 104 0 R]",
    )])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4>>",
    )
    .obj(
        101,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 0>>",
    )
    .obj(
        102,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 6>>",
    )
    .obj(
        103,
        b"<</Type /Annot /Subtype /PrinterMark /Rect [0 0 10 10] /F 4>>",
    )
    .obj(
        104,
        b"<</Type /Annot /Subtype /Popup /Rect [0 0 10 10] /F 4 /Open true>>",
    );
    let bytes = doc.bytes();
    let model = open(&bytes);
    let annotations = model
        .page(1)
        .expect("page")
        .expect("page")
        .annotations()
        .expect("annotations")
        .value;
    let mut expected: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for annotation in &annotations {
        let entry = expected
            .entry(ifpdf_info::name(annotation.subtype.as_bytes()))
            .or_default();
        entry.0 += 1;
        entry.1 += u32::from(annotation.printed());
    }
    let found: BTreeMap<String, (u32, u32)> = first(&doc)
        .annotations
        .expect("annotations")
        .into_iter()
        .map(|(name, count)| (name, (count.count, count.printed)))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(found.get("Square").map(|c| c.0), Some(3));
}

#[test]
fn equal_pages_group() {
    let same = Doc::new(vec![Page::new(b"0 0 10 10 re f", "<<>>"); 100]);
    let found = data(&same.bytes()).pages;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].numbers, [[1, 100]]);
    let different = Doc::new(vec![
        Page::new(b"", "<<>>"),
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 300 300]"),
        Page::new(b"", "<<>>"),
    ]);
    let found = data(&different.bytes()).pages;
    let numbers: Vec<_> = found.iter().map(|page| page.numbers.clone()).collect();
    assert_eq!(numbers, [vec![[1, 1], [3, 3]], vec![[2, 2]]]);
}

#[test]
fn form_cycle_is_repaired() {
    let doc = Doc::one(b"/A Do", "<</XObject <</A 100 0 R>>>>")
        .obj(100, &form(b"/B Do", "<</XObject <</B 101 0 R>>>>", ""))
        .obj(101, &form(b"/A Do", "<</XObject <</A 100 0 R>>>>", ""));
    let report = report(&doc.bytes());
    assert!(codes(&report).iter().any(|code| code == "pdf.gs_repair"));
    assert_eq!(report.data.pages[0].error, None);
}

#[test]
fn cycle_with_spot_on_two_pages() {
    let spot = format!("<</ColorSpace <</S {}>>>>", sep("Spot"));
    let doc = Doc::new(vec![
        Page::new(b"/A Do", "<</XObject <</A 100 0 R>>>>"),
        Page::new(b"/B Do", "<</XObject <</B 101 0 R>>>>"),
    ])
    .obj(
        100,
        &form(b"/B Do /C Do", "<</XObject <</B 101 0 R /C 102 0 R>>>>", ""),
    )
    .obj(101, &form(b"/A Do", "<</XObject <</A 100 0 R>>>>", ""))
    .obj(102, &form(b"/S cs 1 scn 0 0 10 10 re f", &spot, ""));
    let bytes = doc.bytes();
    let data = data(&bytes);
    for number in 1..=2 {
        assert_eq!(interpreter_inks(&bytes, number).0, ["Spot"]);
    }
    let found = ink(&data, InkKind::Spot, "Spot").expect("ink");
    assert_eq!(found.plates, Some(vec![[1, 2]]));
    assert_eq!(found.painted, Some(vec![[1, 2]]));
}

#[test]
fn shared_resources_spot_only_on_page_two() {
    let doc = Doc::new(vec![
        Page::new(b"0 0 1 rg 0 0 10 10 re f", ""),
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", ""),
    ])
    .pages_extra(&format!(
        " /Resources <</ColorSpace <</S {}>>>>",
        sep("Spot")
    ));
    let data = data(&doc.bytes());
    let found = ink(&data, InkKind::Spot, "Spot").expect("ink");
    assert_eq!(
        (found.plates.clone(), found.painted.clone()),
        (Some(vec![[2, 2]]), Some(vec![[2, 2]]))
    );
}

/// 14 forms, each calls the next one three times: `run` would execute 3^14 repeats.
pub fn forms14() -> Doc {
    let mut doc = Doc::one(b"/F0 Do", "<</XObject <</F0 100 0 R>>>>");
    for level in 0..14u32 {
        let body: Vec<u8> = if level == 13 {
            b"0 0 1 rg 0 0 10 10 re f".to_vec()
        } else {
            b"/N Do /N Do /N Do".to_vec()
        };
        let resources = if level == 13 {
            "<<>>".to_string()
        } else {
            format!("<</XObject <</N {} 0 R>>>>", 101 + level)
        };
        doc = doc.obj(100 + level, &form(&body, &resources, ""));
    }
    doc
}

#[test]
fn fourteen_forms_times_three() {
    let bytes = forms14().bytes();
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The work runs on the calling thread.
    //
    let mut last = None;
    let [spent] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, data) = cpu_time::spent(|| data(&bytes));
        last = Some(data);
        spent
    });
    let data = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(spaces(&data), ["DeviceRGB 3 [page]"]);
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

fn three(content: &[u8], resources: &str) -> Vec<u8> {
    Doc::new(vec![Page::new(content, resources); 3])
        .obj(100, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .bytes()
}

fn huge() -> Work {
    Work {
        operators: u64::MAX,
        bytes: u64::MAX,
        work: u64::MAX,
        decoded: u64::MAX,
        items: u64::MAX,
        glyphs: u64::MAX,
    }
}

#[test]
fn call_limit_by_each_quantity() {
    let bytes = three(b"BT /F 12 Tf (abc) Tj ET", "<</Font <</F 100 0 R>>>>");
    let ceilings = [
        Work {
            operators: 1,
            ..huge()
        },
        Work { bytes: 1, ..huge() },
        Work { work: 1, ..huge() },
        Work {
            decoded: 1,
            ..huge()
        },
        Work { items: 0, ..huge() },
        Work {
            glyphs: 1,
            ..huge()
        },
    ];
    for ceiling in ceilings {
        let limits = Limits {
            ceiling,
            ..Limits::default()
        };
        let report = report_with(&bytes, &limits);
        let pages = &report.data.pages;
        assert_eq!(pages.len(), 2, "{ceiling:?}");
        assert_eq!(pages[0].numbers, [[1, 1]]);
        assert!(pages[0].error.is_none() && pages[0].features.is_some());
        assert_eq!(pages[1].numbers, [[2, 3]]);
        let error = pages[1].error.as_ref().expect("error");
        assert_eq!(error.code, "info.limit");
        assert_eq!(pages[1].boxes, None);
        assert_eq!(report.data.unread, [[2, 3]], "{ceiling:?}");
        let limits_notes = report
            .notes
            .iter()
            .filter(|note| note.code == "info.limit")
            .count();
        assert_eq!(limits_notes, 1, "{ceiling:?}");
    }
}

/// Operators 2^30, lexer bytes 2^34, work 2^33, decompression 16 GiB, elements 64 000 000,
/// glyphs 2^30.
#[test]
fn default_ceilings() {
    assert_eq!(
        Work::default(),
        Work {
            operators: 1 << 30,
            bytes: 1 << 34,
            work: 1 << 33,
            decoded: 16 << 30,
            items: 64_000_000,
            glyphs: 1 << 30,
        }
    );
    assert_eq!(Limits::default().ceiling, Work::default());
}

/// Decompression — 64 × P, lexer bytes — 1 × P (R12): the caps `Work::scaled` from small page
/// limits.
#[test]
fn scaled_ceilings() {
    let scaled = |content: ifpdf_content::Limits| Limits {
        content,
        ceiling: Work::scaled(&content),
    };
    let limits = scaled(ifpdf_content::Limits {
        decoded: 1000,
        ..ifpdf_content::Limits::default()
    });
    // 8 pages, each decompresses almost P: at 64 × P all are full.
    let mut body = b"0 0 10 10 re f\n".to_vec();
    body.resize(990, b' ');
    let decoded = Doc::new(vec![Page::new(&body, "<<>>"); 8]).bytes();
    let report = report_with(&decoded, &limits);
    assert!(
        report.data.pages.iter().all(|page| page.error.is_none()),
        "{:?}",
        report.data.pages
    );
    let limits = scaled(ifpdf_content::Limits {
        bytes: 1000,
        ..ifpdf_content::Limits::default()
    });
    // Three pages of 0.6 P lexer bytes each: at 1 × P the third is beyond the limit.
    let mut body = b"0 0 10 10 re f\n".to_vec();
    body.resize(600, b' ');
    let lexed = Doc::new(vec![Page::new(&body, "<<>>"); 3]).bytes();
    let report = report_with(&lexed, &limits);
    let numbers: Vec<_> = report
        .data
        .pages
        .iter()
        .map(|page| {
            (
                page.numbers.clone(),
                page.error.as_ref().map(|e| e.code.clone()),
            )
        })
        .collect();
    assert_eq!(
        numbers,
        [
            (vec![[1, 2]], None),
            (vec![[3, 3]], Some("info.limit".to_string()))
        ]
    );
}

/// A print widget with no `/FT`, `/T` or `/Parent`, then a print `Stamp`, in a document opened
/// with the gs reading as the `info` subcommand opens it (`Document::open` keeps refusing the
/// list): the page reads, the widget is counted under its subtype and not printed (gs draws
/// nothing of it), the `Stamp` printed.
#[test]
fn widget_without_field_counted_not_printed() {
    let doc = Doc::new(vec![
        Page::new(b"", "<<>>").extra(" /MediaBox [0 0 200 200] /Annots [100 0 R 102 0 R]"),
    ])
    .obj(
        100,
        b"<</Type /Annot /Subtype /Widget /Rect [20 120 80 180] /F 4 /AP << /N 101 0 R >>>>",
    )
    .obj(
        101,
        &stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 60]",
            b"1 1 0 0 k 0 0 60 60 re f",
        ),
    )
    .obj(
        102,
        b"<</Type /Annot /Subtype /Stamp /Rect [160 0 200 40] /F 4 /AP << /N 101 0 R >>>>",
    );
    let model = ifpdf_model::Document::open_gs_reading(
        ifpdf_model::Bytes::from(doc.bytes()),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    let report = ifpdf_info::info(&model, &Limits::default()).expect("info without a refusal");
    let page = report.data.pages.first().expect("a page");
    assert!(page.error.is_none(), "{:?}", page.error);
    let found: BTreeMap<String, (u32, u32)> = page
        .annotations
        .clone()
        .expect("annotations")
        .into_iter()
        .map(|(name, count)| (name, (count.count, count.printed)))
        .collect();
    let expected = BTreeMap::from([
        (String::from("Stamp"), (1, 1)),
        (String::from("Widget"), (1, 0)),
    ]);
    assert_eq!(found, expected);
}

/// The page a viewer reads, without its comments. Page 1 has a comment with a colour space, a font
/// and an image of its own; page 2 one more, whose `/AP /N` is a chain that loops. An object in a
/// layer that is off gives each page its second run.
#[test]
fn without_the_comments() {
    let content = b"0 1 0 0 k 0 0 10 10 re f /X cs 1 scn 10 0 10 10 re f \
                    /OC /L BDC 0 0 0 1 k 0 0 5 5 re f EMC";
    let resources = format!(
        "<</ColorSpace <</X {}>> /Properties <</L 110 0 R>>>>",
        sep("X")
    );
    let page = |annots: &str| {
        Page::new(content, &resources)
            .extra(&format!(" /MediaBox [0 0 200 200] /Annots [{annots}]"))
    };
    let comment = |appearance: &str| {
        format!("<</Type /Annot /Subtype /Stamp /Rect [0 0 100 100] /F 4 /AP <</N {appearance}>>>>")
    };
    let drawn = b"1 0 0 rg BT /F 9 Tf (a) Tj ET /Y cs 1 scn 0 0 9 9 re f /I Do";
    let own = format!(
        "<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /XObject <</I 103 0 R>> \
         /ColorSpace <</Y {}>>>>",
        sep("Y")
    );
    let bytes = Doc::new(vec![page("100 0 R"), page("100 0 R 101 0 R")])
        .catalog(" /OCProperties <</OCGs [110 0 R] /D <</OFF [110 0 R]>>>>")
        .obj(100, comment("102 0 R").as_bytes())
        .obj(101, comment("104 0 R").as_bytes())
        .obj(102, &form(drawn, &own, ""))
        .obj(
            103,
            &stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8",
                b"abc",
            ),
        )
        .obj(104, b"105 0 R")
        .obj(105, b"104 0 R")
        .obj(110, b"<</Type /OCG /Name (L)>>")
        .bytes();
    let run = |annotations| {
        let mut request = ifpdf_info::Request::default();
        request.features_shown = true;
        request.layer_inks = true;
        request.annotations = annotations;
        ifpdf_info::info_request(&open(&bytes), &request, &ifpdf_host::Cancel::new())
            .expect("a report")
            .data
    };
    let failed = |data: &ifpdf_info::Data| -> Vec<_> {
        let entries = data.pages.iter();
        entries
            .map(|page| (page.numbers.clone(), page.error.is_some()))
            .collect()
    };
    let inks = |data: &ifpdf_info::Data| -> Vec<String> {
        data.inks.iter().map(|ink| ink.name.clone()).collect()
    };
    let has = |data: &ifpdf_info::Data, feature: &str| {
        let shown = data.features_shown.iter().flatten();
        shown
            .flat_map(|entry| entry.features.iter().flatten())
            .any(|name| name == feature)
    };
    let layer_ink = |data: &ifpdf_info::Data, ink: &str| {
        let sets = data.layer_inks.iter().flatten();
        sets.flat_map(|set| &set.inks)
            .any(|found| found.name == ink)
    };
    let y = "Y".to_owned();

    let all = run(ifpdf_info::AnnotationChoice::Print);
    assert_eq!(failed(&all), [(vec![[1, 1]], false), (vec![[2, 2]], true)]);
    assert!(inks(&all).contains(&y) && layer_ink(&all, "Y") && has(&all, "annotation"));
    assert!(!all.fonts.is_empty() && !all.images.is_empty());

    let without = run(ifpdf_info::AnnotationChoice::WithoutMarkup);
    assert!(failed(&without).iter().all(|(_, error)| !error));
    assert!(inks(&without).contains(&"X".to_owned()) && layer_ink(&without, "X"));
    assert!(!inks(&without).contains(&y) && !layer_ink(&without, "Y"));
    assert!(!has(&without, "annotation"));
    assert!(without.fonts.is_empty() && without.images.is_empty());
    let spaces = |data: &ifpdf_info::Data| {
        data.color_spaces
            .iter()
            .any(|space| space.family == "DeviceRGB")
    };
    assert!(spaces(&all) && !spaces(&without), "no RGB");
}

/// An entry of `/Annots` without `/Subtype`, printed with `/AP` or neither, is noted once and
/// not counted, and the page reads, in the default reading too; the empty name `/` (ISO 32000-2
/// §7.3.5) is a subtype like any other.
#[test]
fn annotation_without_subtype_noted_not_counted() {
    let doc =
        Doc::new(vec![Page::new(b"", "<<>>").extra(
            " /MediaBox [0 0 200 200] /Annots [100 0 R 102 0 R 103 0 R]",
        )])
        .obj(
            100,
            b"<</Type /Annot /Rect [20 20 80 80] /F 4 /AP << /N 101 0 R >>>>",
        )
        .obj(101, &form(b"1 1 0 0 k 0 0 60 60 re f", "", ""))
        .obj(102, b"<</Type /Annot /Rect [20 20 80 80]>>")
        .obj(
            103,
            b"<</Type /Annot /Subtype / /Rect [120 20 180 80] /F 4 /AP << /N 101 0 R >>>>",
        );
    let (bytes, limits) = (doc.bytes(), ifpdf_model::Limits::default());
    let gs = ifpdf_model::Document::open_gs_reading(
        ifpdf_model::Bytes::from(bytes.clone()),
        &limits,
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    for (model, with_stream) in [(open(&bytes), "pdf.content"), (gs, "pdf.gs_reading")] {
        let report = ifpdf_info::info(&model, &Limits::default()).expect("info");
        let page = &report.data.pages[0];
        assert_eq!(page.error, None, "{with_stream}");
        let counts = page.annotations.as_ref().expect("annotations");
        let counts: Vec<_> = counts
            .iter()
            .map(|(name, count)| (name.as_str(), count.count, count.printed))
            .collect();
        assert_eq!(counts, [("", 1, 1)], "{with_stream}");
        let notes: Vec<_> = report
            .notes
            .iter()
            .filter(|note| note.text.contains("/Subtype"))
            .map(|note| (note.page, note.code.as_ref()))
            .collect();
        assert_eq!(
            notes,
            [
                (Some(1), with_stream),
                (Some(1), "pdf.gs_repair"),
                (Some(1), "info.content_lost"),
            ],
            "{:?}",
            report.notes
        );
    }
}

/// What the engine draws of an annotation without `/AP` is in the report, unless it is asked as
/// written; the ink list of a conversion never has it. A part it does not draw keeps
/// `annotation_synth`.
#[test]
fn drawn_annotation_without_appearance_is_reported() {
    let page = |annotation: &[u8]| {
        // 101: the field of the widget, its value of another type than a string.
        Doc::new(vec![
            Page::new(b"0.5 g 0 0 10 10 re f", "<<>>")
                .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
        ])
        .obj(100, annotation)
        .obj(101, b"<</T (f) /Kids [100 0 R] /V [(Abc)]>>")
        .bytes()
    };
    let link = page(b"<</Type /Annot /Subtype /Link /Rect [20 20 80 80] /F 4 /C [1 0 0]>>");
    let read = |bytes: &[u8], as_written: bool| {
        let mut request = ifpdf_info::Request::default();
        request.annotations_as_written = as_written;
        let cancel = ifpdf_host::Cancel::new();
        let report = ifpdf_info::info_request(&open(bytes), &request, &cancel).expect("info");
        let features = report.data.pages[0].features.clone().expect("features");
        let synth = features.iter().any(|name| name == "annotation_synth");
        let said = codes(&report)
            .iter()
            .any(|code| code == "render.unmodelled");
        (report.data, synth, said)
    };
    let names = |inks: &[ifpdf_info::InkData]| -> Vec<String> {
        inks.iter().map(|ink| ink.name.clone()).collect()
    };
    let (drawn, synth, said) = read(&link, false);
    assert_eq!(names(&drawn.inks), ["Black", "Cyan", "Magenta", "Yellow"]);
    assert_eq!(
        spaces(&drawn),
        ["DeviceGray 1 [page]", "DeviceRGB 3 [annotation]"]
    );
    assert_eq!((synth, said), (false, false));
    let (written, synth, said) = read(&link, true);
    assert_eq!(names(&written.inks), ["Black"]);
    assert_eq!((synth, said), (true, true));
    let list = ifpdf_info::inks_with(&open(&link), &Limits::default(), None).expect("inks");
    assert_eq!(names(&list.inks), ["Black"]);
    // A value that is no string is not drawn, the background beside it is.
    let widget = page(
        b"<</Type /Annot /Subtype /Widget /FT /Tx /Parent 101 0 R /DA (/Helv 12 Tf 0 g) /MK <</BG [0 1 0]>> /Rect [20 20 80 80] /F 4>>",
    );
    let (found, synth, said) = read(&widget, false);
    assert_eq!(names(&found.inks), ["Black", "Cyan", "Magenta", "Yellow"]);
    assert_eq!((synth, said), (true, true));
}
