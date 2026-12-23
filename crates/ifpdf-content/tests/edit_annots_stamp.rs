//! Flattening annotations (brief S1-57, 'Checks P2'): refusals (the document unchanged), the
//! `GsRepair` place, an appearance of zero area, `annots.dr` (T5), the output structure.
#[path = "edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::BTreeSet;

use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose, Report, Types};
use ifpdf_content::{Interpreter, NoSink, Options};
use ifpdf_model::{Body, Bytes, Document, EditOptions, ErrorKind, Limits, Name, ObjId, Object};
use inputs::{Doc, Input, stream};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("the input opens")
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// The gs mode `-dPreserveAnnots=false` (`purpose` is print or screen).
fn gs(purpose: Purpose) -> Annotations {
    let mut plan = Annotations::gs(&GsKeys {
        preserve: false,
        ..GsKeys::default()
    });
    plan.purpose = purpose;
    plan
}

fn run(bytes: &[u8], plan: &Annotations) -> (Document, Result<Report, ifpdf_model::Error>) {
    let mut doc = open(bytes);
    let result = annots::apply(&mut doc, plan, &EditOptions::default());
    (doc, result)
}

/// A refusal: `Unsupported`, the first line is `code`, the document unchanged; the list names the
/// objects `ids`.
fn refused(name: &str, bytes: &[u8], plan: &Annotations, code: &str, ids: &[u32]) -> String {
    let (doc, result) = run(bytes, plan);
    let error = result.expect_err(name);
    assert_eq!(error.kind, ErrorKind::Unsupported, "{name}: {error:?}");
    assert!(
        error.message.starts_with(&format!("{code}: ")),
        "{name}: {}",
        error.message
    );
    for id in ids {
        assert!(
            error.message.contains(&format!("object {id} 0")),
            "{name}: object {id} is not in the list: {}",
            error.message
        );
    }
    assert!(changed(&doc).is_empty(), "{name}: the document was changed");
    error.message
}

/// One annotation `body` (the subtype `subtype`) with an appearance; `page_extra`, `version`.
fn one(subtype: &str, extra: &str, page_extra: &str, version: &str) -> Input {
    let mut d = Doc::new();
    d.page_extra = page_extra.to_string();
    d.version = version.to_string();
    let ap = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /{subtype} /Rect [40 50 60 70] {extra} \
             /AP << /N {ap} 0 R >> >>"
        ),
        subtype,
        Some(1),
        true,
    );
    d.build("")
}

/// The page 3 dictionary of a flattened document.
fn page_dict(doc: &Document) -> ifpdf_model::Dict {
    match doc.get(ObjId::new(3, 0)).unwrap().unwrap().body.clone() {
        Body::Object(Object::Dict(dict)) => dict,
        other => panic!("{other:?}"),
    }
}

/// The forms of the page's `/XObject` and their decoded contents.
fn page_forms(doc: &Document) -> Vec<(ifpdf_model::Dict, String)> {
    let page = page_dict(doc);
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        return Vec::new();
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        return Vec::new();
    };
    xobjects
        .iter()
        .map(|(_, value)| {
            let Object::Ref(id) = value else {
                panic!("{value:?}");
            };
            let parsed = doc.get(*id).expect("reads").expect("the form");
            let Body::Stream(stream) = &parsed.body else {
                panic!("not a stream");
            };
            let mut text = Vec::new();
            let mut work = ifpdf_model::filter::Work::new(1 << 24);
            doc.decode(stream, 1 << 20, &mut work, |chunk| {
                text.extend_from_slice(chunk)
            })
            .expect("decoded");
            (
                stream.dict.clone(),
                String::from_utf8_lossy(&text).into_owned(),
            )
        })
        .collect()
}

/// The page has no annotation left in `/Annots`.
fn no_annots(doc: &Document) -> bool {
    match page_dict(doc).get(b"Annots") {
        None => true,
        Some(Object::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

/// T6 of brief S1-179 P2 (D10; S1-171 T5 `own_appearance_is_not_flattened` flips): flattened, a
/// print `Square` without `/AP` with `/IC` and `/CA` writes one new Form XObject whose `ExtGState`
/// carries the annotation's `/CA` for stroke and fill, and leaves `/Annots`. Catches the writer's
/// resources.
#[test]
fn own_square_is_flattened_with_its_opacity() {
    let mut d = Doc::new();
    d.annot(
        String::from(
            "<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /C [1 0 0] /IC [0 0 1] \
             /CA 0.5 >>",
        ),
        "Square",
        None,
        true,
    );
    let input = d.build("");
    let (doc, result) = run(&input.bytes, &gs(Purpose::Print));
    result.expect("flattened");
    assert!(no_annots(&doc), "{:?}", page_dict(&doc));
    let forms = page_forms(&doc);
    assert_eq!(forms.len(), 1, "{forms:?}");
    let (dict, _) = &forms[0];
    let Some(Object::Dict(resources)) = dict.get(b"Resources") else {
        panic!("{dict:?}");
    };
    let Some(Object::Dict(states)) = resources.get(b"ExtGState") else {
        panic!("{resources:?}");
    };
    let alpha = |state: &ifpdf_model::Dict, key: &[u8]| match state.get(key) {
        Some(Object::Real(value)) => value.value(),
        other => panic!("{other:?}"),
    };
    assert_eq!(states.len(), 1, "{states:?}");
    for (_, state) in states.iter() {
        let Object::Dict(state) = state else {
            panic!("{state:?}");
        };
        assert_eq!(alpha(state, b"CA"), 0.5, "{state:?}");
        assert_eq!(alpha(state, b"ca"), 0.5, "{state:?}");
    }
}

/// T6 of brief S1-179 P2 (D10): a `FreeText` with a `/CL` of 5 numbers (`ft_cl5`, measure
/// `s1179_p2`) writes what it draws before the stop, its background and border, and not its text,
/// with the D6 note at the annotation; a `Stamp` of a `/Name` gs has no drawing for (`st_unk`)
/// writes nothing, with its note. Catches the `Halted` and `Noted` answers.
#[test]
fn own_halted_and_noted_keep_their_notes() {
    let fonts = " /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                 /Encoding /WinAnsiEncoding >> >> >>";
    let mut d = Doc::new();
    let free = d.annot(
        format!(
            "<< /Type /Annot /Subtype /FreeText /Contents (Hy) /Border [0 0 2] \
             /Rect [40 40 160 160] /F 4 {fonts} /DA (/Helv 12 Tf 0 0 1 rg) /C [1 1 0] \
             /CL [50 50 100 100 120] >>"
        ),
        "FreeText",
        None,
        true,
    );
    let input = d.build("");
    let (doc, result) = run(&input.bytes, &gs(Purpose::Print));
    let report = result.expect("flattened");
    assert!(no_annots(&doc), "{:?}", page_dict(&doc));
    let forms = page_forms(&doc);
    assert_eq!(forms.len(), 1, "{forms:?}");
    assert!(
        !forms[0].1.contains("BT"),
        "the text is after the stop: {forms:?}"
    );
    let note = |report: &Report, id: u32, text: &str| {
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.code == "pdf.gs_repair"
                    && warning.object == Some(ObjId::new(id, 0))
                    && warning.text == text),
            "{:?}",
            report.warnings
        );
    };
    note(&report, free, ifpdf_model::ANNOT_OWN_STOP[1]);

    let mut d = Doc::new();
    let stamp = d.annot(
        String::from("<< /Type /Annot /Subtype /Stamp /Name /Foo /Rect [5 75 195 125] /F 4 >>"),
        "Stamp",
        None,
        true,
    );
    let input = d.build("");
    let (doc, result) = run(&input.bytes, &gs(Purpose::Print));
    let report = result.expect("flattened");
    assert!(no_annots(&doc), "{:?}", page_dict(&doc));
    assert!(page_forms(&doc).is_empty(), "nothing written");
    note(&report, stamp, ifpdf_model::ANNOT_OWN_STAMP_UNKNOWN);
}

/// T6 of brief S1-179 P2 (D10): without a glyph gauge (`annots::apply`), a `FreeText` whose own
/// appearance has text refuses `annots.own_view` and leaves the document unchanged. Catches the
/// gauge fallback: text laid out with h 0.
#[test]
fn own_text_without_gauge_is_refused() {
    let mut d = Doc::new();
    let free = d.annot(
        String::from(
            "<< /Type /Annot /Subtype /FreeText /Contents (Hy) /Rect [40 40 160 160] /F 4 \
             /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> \
             /DA (/Helv 12 Tf 0 0 1 rg) >>",
        ),
        "FreeText",
        None,
        true,
    );
    let input = d.build("");
    refused(
        "FreeText with text, no gauge",
        &input.bytes,
        &gs(Purpose::Print),
        "annots.own_view",
        &[free],
    );
}

/// 'Refusals' of P2: an error, `Store::changed` is empty.
#[test]
fn refusals_leave_document_unchanged() {
    let print = gs(Purpose::Print);
    let widgets = inputs::widgets();
    let noap = widgets
        .annots
        .iter()
        .find(|a| a.subtype == "Widget" && a.view.is_none())
        .map(|a| a.id)
        .expect("a field without an appearance");
    refused(
        "widgets: Tx без вида с /V",
        &widgets.bytes,
        &print,
        "annots.own_view",
        &[noap],
    );
    // Screen: a `Link` without `/AP`, `/F` and `/Border`: the render does not execute it at print.
    let mut d = Doc::new();
    let link = d.annot(
        String::from(
            "<< /Type /Annot /Subtype /Link /Rect [40 50 60 70] /A << /S /URI /URI (http://e.x) >> >>",
        ),
        "Link",
        None,
        true,
    );
    refused(
        "экран: Link без /AP, /F, /Border",
        &d.build("").bytes,
        &gs(Purpose::View),
        "annots.own_view",
        &[link],
    );
    // A `BDC` without `EMC` on the page: the isolation plan refuses.
    let mut d = Doc::with_content(b"/OC /x BDC 0 g 0 190 200 2 re f\n");
    let ap = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    let message = refused(
        "BDC without EMC",
        &d.build("").bytes,
        &print,
        "annots.isolate",
        &[],
    );
    assert!(message.contains("page 1"), "{message}");
}

/// T7 of S1-308 P2: the annotations with `/AP` the flattening refused and the page draws. Each is
/// written as one call or leaves with nothing written, with the notes the render gives, by code
/// (the cases of measure `p2_flat`). A picture is not compared: it is that of the page without the
/// key. Catches a kind left refused or written without its note.
#[test]
fn appearances_the_page_draws_are_written_with_its_notes() {
    let link = "/Subtype /Link /C [1 0 0]";
    let square = "/Subtype /Square";
    let mark = "/Subtype /Watermark";
    let n = "/AP << /N 5 0 R >>";
    // Object 6 is a reference to itself.
    let rows = [
        ("1.7 /BM loop", "1.7", square, "/BM 6 0 R", n, true, None),
        (
            "2.0 /CA 0.5",
            "2.0",
            square,
            "/CA 0.5",
            n,
            true,
            Some("pdf.content"),
        ),
        (
            "2.0 /CA loop",
            "2.0",
            square,
            "/CA 6 0 R",
            n,
            true,
            Some("pdf.gs_repair"),
        ),
        (
            "2.0 /BM /Foo",
            "2.0",
            square,
            "/BM /Foo",
            n,
            true,
            Some("pdf.content"),
        ),
        (
            "/FixedPrint 7",
            "1.7",
            mark,
            "/FixedPrint 7",
            n,
            true,
            Some("pdf.content"),
        ),
        (
            "/FixedPrint without area",
            "1.7",
            mark,
            "/FixedPrint << /Type /FixedPrint /Matrix [0 0 0 0 0 0] >>",
            n,
            false,
            Some("pdf.by_standard"),
        ),
        (
            "/Border [0 0]",
            "1.7",
            link,
            "/Border [0 0]",
            n,
            true,
            Some("pdf.gs_repair"),
        ),
        (
            "/Border 4",
            "1.7",
            link,
            "/Border 4",
            n,
            false,
            Some("pdf.gs_repair"),
        ),
        (
            "a frame",
            "1.7",
            link,
            "/Border [0 0 4]",
            n,
            true,
            Some("pdf.by_standard"),
        ),
        (
            "/AP without /N",
            "1.7",
            square,
            "",
            "/AP << /D 5 0 R >>",
            true,
            Some("pdf.content"),
        ),
    ];
    for (name, version, subtype, key, ap, written, code) in rows {
        let mut d = Doc::new();
        d.version = version.to_string();
        assert_eq!((d.ap(1, ""), d.add(b"6 0 R".to_vec())), (5, 6));
        d.annot(
            format!("<< /Type /Annot {subtype} /Rect [40 50 60 70] /F 4 {key} {ap} >>"),
            "",
            None,
            true,
        );
        let (doc, result) = run(&d.build("").bytes, &gs(Purpose::Print));
        let report = result.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let count = |of: &std::collections::BTreeMap<_, usize>| of.values().sum::<usize>();
        assert_eq!(
            (count(&report.stamped), count(&report.stamped_empty)),
            (usize::from(written), usize::from(!written)),
            "{name}: {report:?}"
        );
        assert_eq!(page_forms(&doc).len(), usize::from(written), "{name}");
        assert!(no_annots(&doc), "{name}");
        let notes: Vec<&str> = report
            .warnings
            .iter()
            .map(|note| note.code)
            .filter(|code| code.starts_with("pdf."))
            .collect();
        assert_eq!(notes, Vec::from_iter(code), "{name}: {report:?}");
    }
}

/// An appearance with a `/BBox` of zero width (`zero` with appearance 13 only): `stamped_empty`,
/// not a refusal.
#[test]
fn flat_bbox_is_stamped_empty() {
    let input = inputs::zero_without(&[12]);
    let (doc, result) = run(&input.bytes, &gs(Purpose::Print));
    let report = result.expect("operation");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        1,
        "{report:?}"
    );
    assert_eq!(report.stamped.values().sum::<usize>(), 0, "{report:?}");
    assert!(report.pages.is_empty(), "the content did not change");
    assert!(!changed(&doc).is_empty());
}

/// T5: the field appearance takes the font only from `/AcroForm /DR`: it is flattened, `annots.dr`
/// with a number.
#[test]
fn dr_only_view_warns() {
    let input = inputs::widgets_with(false);
    let (_, result) = run(&input.bytes, &gs(Purpose::Print));
    let report = result.expect("operation");
    let dr: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == "annots.dr")
        .collect();
    assert_eq!(dr.len(), 1, "{report:?}");
    assert!(dr[0].text.ends_with(": 1"), "{}", dr[0].text);
    // Without a `/DR` of the same name there is no warning.
    let (_, result) = run(&inputs::flags_with(false).bytes, &gs(Purpose::Print));
    let report = result.expect("operation");
    assert!(report.warnings.iter().all(|w| w.code != "annots.dr"));
    // An appearance without `/Resources` takes the page's (§7.8.3, S1-134 D7): the font in the
    // page resources and in `/DR` gives no warning.
    let font = "/Font << /Helv 5 0 R >>";
    let objects = [
        format!(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] /DR << {font} >> >> >>"
        )
        .into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << {font} >> \
             /Contents 4 0 R /Annots [6 0 R] >>"
        )
        .into_bytes(),
        stream("", b"0 g 0 190 200 2 re f\n"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
        b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (dr) /V (x) /F 4 /Rect [100 100 160 120] \
          /AP << /N 7 0 R >> >>"
            .to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 20]",
            b"BT /Helv 10 Tf 2 6 Td (x) Tj ET",
        ),
    ];
    let (_, result) = run(&inputs::pdf(&objects, "1.7"), &gs(Purpose::Print));
    let report = result.expect("operation");
    assert!(
        report.warnings.iter().all(|w| w.code != "annots.dr"),
        "{report:?}"
    );
}

/// A field with its own appearance `Empty`: its own `/FT /Tx`, without `/AP`, `/Parent` and `/V`,
/// `/MK` without `/BG` and `/BC`; the `/DA` font is `font`.
fn empty_widget(d: &mut Doc, rect: &str, font: &str) -> u32 {
    field_widget(d, rect, font, "")
}

/// [`empty_widget`] with the keys `keys` more.
fn field_widget(d: &mut Doc, rect: &str, font: &str, keys: &str) -> u32 {
    let n = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (e{}) /F 4 /Rect {rect} /MK << >> \
             /DA (/{font} 10 Tf 0 g) {keys} >>",
            d.objs.len() + 1
        ),
        "Widget",
        None,
        true,
    );
    d.fields.push(n);
    n
}

/// A page with a `pdf.gs_repair` of its content (a `Do` of a missing resource) and a `/DR` with the
/// font `/Helv`.
fn repair_page() -> Doc {
    let mut d = Doc::with_content(b"0 g 0 190 200 2 re f /Missing Do\n");
    d.cat_extra = String::new();
    d
}

/// The places of the `pdf.gs_repair` notes of the run of page 1 (`annotations: true` and the viewer
/// appearances on, as in the operation).
fn repairs(bytes: &[u8]) -> Vec<(Option<u32>, String)> {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("is readable");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_viewer_appearances(true);
    let outcome = interpreter.census(&page, &mut NoSink).expect("run");
    outcome
        .repairs
        .iter()
        .map(|note| (note.object.map(|id| id.num), note.text.clone()))
        .collect()
}

fn build_dr(mut d: Doc) -> Vec<u8> {
    let font = d.add(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    d.build(&format!("/DR << /Font << /Helv {font} 0 R >> >>"))
        .bytes
}

/// The '`GsRepair` place' (T6): a repair of the page content is no reason to refuse the `Empty`
/// appearance, and a `/DA` font not found with nothing to draw is no repair (brief S1-308 P1, D11):
/// the empty appearance is written with a warning. A repair of its own appearance with the widget
/// place, a `/Q` gs ends the annotation on before it draws (S1-179 P2, D6), is written with the
/// note; the page summary entry, whose places are lost, refuses nothing: each annotation has its own
/// answer (S1-308 P2, D1).
#[test]
fn gs_repair_by_place() {
    let print = gs(Purpose::Print);
    // The `/DA` font is found, the repair is of the page content only.
    let mut d = repair_page();
    let widget = empty_widget(&mut d, "[40 50 100 70]", "Helv");
    let bytes = build_dr(d);
    let notes = repairs(&bytes);
    assert!(
        !notes.is_empty(),
        "control: the content gives pdf.gs_repair"
    );
    assert!(
        notes.iter().all(|(place, _)| *place != Some(widget)),
        "{notes:?}"
    );
    let (_, result) = run(&bytes, &print);
    let report = result.expect("a repair of the content is not a refusal");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        1,
        "{report:?}"
    );
    // The `/DA` font is not found, nothing to draw: a warning, no repair.
    let mut d = repair_page();
    let widget = empty_widget(&mut d, "[40 50 100 70]", "Nope");
    let bytes = build_dr(d);
    let notes = repairs(&bytes);
    assert!(
        notes.iter().all(|(place, _)| *place != Some(widget)),
        "{notes:?}"
    );
    let (_, result) = run(&bytes, &print);
    let report = result.expect("font of /DA not found: empty as the page shows it");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        1,
        "{report:?}"
    );
    assert!(
        (report.warnings.iter())
            .any(|w| w.code == "pdf.content" && w.object.map(|o| o.num) == Some(widget)),
        "{report:?}"
    );
    // `/Q` of a wrong type: a repair of its own appearance with the widget place.
    let stopped = "/V (x) /Q 1.0";
    let mut d = repair_page();
    let widget = field_widget(&mut d, "[40 50 100 70]", "Helv", stopped);
    let bytes = build_dr(d);
    assert!(
        repairs(&bytes)
            .iter()
            .any(|(place, _)| *place == Some(widget)),
        "control: a repair with the place of the widget"
    );
    let (_, result) = run(&bytes, &print);
    let report = result.expect("a wrong /Q: nothing drawn, as the render does");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        0,
        "{report:?}"
    );
    assert!(
        (report.warnings.iter())
            .any(|w| w.code == "pdf.gs_repair" && w.object.map(|o| o.num) == Some(widget)),
        "{report:?}"
    );
    // 18 widgets with a wrong `/Q`: a summary entry; the `Empty` widget is one of them.
    let mut d = repair_page();
    for i in 0..18 {
        field_widget(&mut d, &inputs::rect(i), "Helv", stopped);
    }
    let widget = empty_widget(&mut d, "[10 150 60 170]", "Helv");
    let bytes = build_dr(d);
    let notes = repairs(&bytes);
    assert!(
        notes
            .iter()
            .any(|(place, text)| place.is_none() || text.contains("more such cases")),
        "control: the summary entry: {notes:?}"
    );
    assert!(
        notes.iter().all(|(place, _)| *place != Some(widget)),
        "{notes:?}"
    );
    let (_, result) = run(&bytes, &print);
    let report = result.expect("each annotation by its own answer");
    let empty: usize = report.stamped_empty.values().sum();
    let stamped: usize = report.stamped.values().sum();
    assert_eq!((stamped, empty), (18, 1), "{report:?}");
}

/// Two pages with one appearance and an unclosed `q`: the prefix and the tail are shared objects.
fn two_pages() -> (Vec<u8>, u32) {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
          /Contents 5 0 R /Annots [7 0 R] >>"
            .to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
          /Contents 5 0 R /Annots [8 0 R] >>"
            .to_vec(),
        stream("", b"q 2 0 0 2 0 0 cm 0 g 0 90 100 1 re f\n"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"0.25 0.5 0.75 rg 2 2 16 16 re f",
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Stamp /Rect [80 50 100 70] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
    ];
    (inputs::pdf(&objs, "1.7"), 6)
}

/// S1-134 D7: an appearance on a `/Rect` of zero width is stamped as the raster draws it, by the
/// translation to the `/Rect` corner (`/Rect [50 50 50 90]` of `inputs::zero`), with the note of
/// the raster.
#[test]
fn zero_rect_is_stamped_by_translation() {
    let zero = inputs::zero();
    let (doc, result) = run(&zero.bytes, &gs(Purpose::Print));
    let report = result.expect("stamped");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "pdf.gs_repair" && w.text.contains("/Rect of zero width or height")),
        "{report:?}"
    );
    let page = doc
        .page(1)
        .expect("a page")
        .expect("reads")
        .id()
        .expect("an indirect page");
    let parts = contents(&doc, page.num);
    let Some(Object::Ref(last)) = parts.last() else {
        panic!("{parts:?}");
    };
    let parsed = doc.get(*last).expect("reads").expect("the part");
    let Body::Stream(stream) = &parsed.body else {
        panic!("not a stream");
    };
    let mut text = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 24);
    doc.decode(stream, 1 << 20, &mut work, |chunk| {
        text.extend_from_slice(chunk)
    })
    .expect("decoded");
    let text = String::from_utf8_lossy(&text);
    assert!(text.contains("1 0 0 1 50 50 cm"), "{text}");
}

fn contents(doc: &Document, page: u32) -> Vec<Object> {
    match doc.get(ObjId::new(page, 0)).unwrap().unwrap().body.clone() {
        Body::Object(Object::Dict(dict)) => match dict.get(b"Contents") {
            Some(Object::Array(parts)) => parts.to_vec(),
            other => panic!("/Contents: {other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// 'Structure': the prefix and the tail are shared objects of the pages; the appearance stream is
/// the former object; `Store::changed` ⊆ {pages} ∪ the new parts.
#[test]
fn structure_of_stamped_output() {
    let (bytes, view) = two_pages();
    let (doc, result) = run(&bytes, &gs(Purpose::Print));
    let report = result.expect("operation");
    assert_eq!(report.pages, vec![1, 2]);
    let (one, two) = (contents(&doc, 3), contents(&doc, 4));
    assert_eq!(one.len(), two.len(), "{one:?} {two:?}");
    let original = Object::Ref(ObjId::new(5, 0));
    let at = one
        .iter()
        .position(|part| *part == original)
        .expect("the previous part");
    assert_eq!(two.iter().position(|part| *part == original), Some(at));
    // All parts except the last (the flattening of the page) are shared.
    let last = one.len() - 1;
    assert!(last > at, "the flattening part after the previous content");
    assert_eq!(
        one[..last],
        two[..last],
        "the prefix and the tail are shared objects"
    );
    assert_ne!(one[last], two[last], "the flattening parts are their own");
    let fresh: BTreeSet<u32> = changed(&doc).into_iter().filter(|n| *n > 8).collect();
    let old: BTreeSet<u32> = changed(&doc).into_iter().filter(|n| *n <= 8).collect();
    assert_eq!(
        old,
        BTreeSet::from([3, 4]),
        "of the previous ones only the pages change"
    );
    assert!(!fresh.is_empty());
    assert!(
        !changed(&doc).contains(&view),
        "the appearance stream is the previous object"
    );
    // The appearance is by a reference to the former object in the `/XObject` of the page.
    for page in [3, 4] {
        let Body::Object(Object::Dict(dict)) =
            doc.get(ObjId::new(page, 0)).unwrap().unwrap().body.clone()
        else {
            panic!("page");
        };
        let Some(Object::Dict(resources)) = dict.get(b"Resources") else {
            panic!("/Resources");
        };
        let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
            panic!("/XObject");
        };
        assert!(
            xobjects
                .iter()
                .any(|(_, value)| *value == Object::Ref(ObjId::new(view, 0))),
            "{xobjects:?}"
        );
    }
}

/// An unparsable `options.modified` (API, T14): the parse is in `touch_contents` inside `commit` (a
/// deviation of part 2: there is no parse in `prepare`), at `apply` the transaction is rolled back:
/// an `Argument` error, the document unchanged. The same operation with a parsable date flattens.
#[test]
fn unreadable_modified_leaves_document_unchanged() {
    let input = one("Square", "/F 4", "", "1.7");
    let plan = gs(Purpose::Print);
    let with = |date: &[u8]| {
        let mut doc = open(&input.bytes);
        let options = EditOptions {
            modified: Some(date.to_vec()),
        };
        let result = annots::apply(&mut doc, &plan, &options);
        (doc, result)
    };
    let (doc, result) = with(b"D:20261205120000Z");
    assert_eq!(result.expect("a legible date").pages, vec![1]);
    assert!(!changed(&doc).is_empty());
    let (doc, result) = with(b"not a date");
    let error = result.expect_err("an illegible date");
    assert_eq!(error.kind, ErrorKind::Argument, "{error:?}");
    assert!(changed(&doc).is_empty(), "the document was changed");
}

/// One page with a `Square` (the appearance is object 5): `catalog`, `page` are the keys of the
/// catalog and the page; 7 is a stream, 8 is `null`, 9 is a dictionary; `info` is the trailer
/// `/Info`.
fn piece(catalog: &str, page: &str, info: &str) -> Vec<u8> {
    let objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
             /Contents 4 0 R /Annots [6 0 R] {page} >>"
        )
        .into_bytes(),
        stream("", b"0 g 0 90 100 1 re f\n"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"0.25 0.5 0.75 rg 2 2 16 16 re f",
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /AP << /N 5 0 R >> >>".to_vec(),
        stream("", b"x"),
        b"null".to_vec(),
        b"<< /Producer (p) >>".to_vec(),
    ];
    let bytes = inputs::pdf(&objs, "1.7");
    if info.is_empty() {
        return bytes;
    }
    // The trailer is after the reference table: the object offsets are the former.
    let at = bytes
        .windows(11)
        .rposition(|w| w == b"/Root 1 0 R")
        .expect("trailer");
    let mut out = bytes[..at + 11].to_vec();
    out.extend_from_slice(format!(" /Info {info}").as_bytes());
    out.extend_from_slice(&bytes[at + 11..]);
    out
}

/// T14, diff review of P2 (D2): what `touch_contents` would refuse on is refused already by
/// `prepare`: `Malformed annots.piece_info`; `apply`: the same error, the document unchanged. A
/// valid `/PieceInfo` and `/Info`: the flattening goes. A trailer `/Info` that is not a reference,
/// a reference to a missing object or to `null` is rejected already by `Document::open` (the
/// measurement of this test).
#[test]
fn touch_contents_refusals_come_from_prepare() {
    let plan = gs(Purpose::Print);
    let cases = [
        ("/PieceInfo страницы — число", piece("", "/PieceInfo 7", "")),
        (
            "/PieceInfo страницы — поток",
            piece("", "/PieceInfo 7 0 R", ""),
        ),
        (
            "/PieceInfo каталога — поток",
            piece("/PieceInfo 7 0 R", "", ""),
        ),
    ];
    for (name, bytes) in &cases {
        let doc = open(bytes);
        let error = annots::prepare(&doc, &plan, &EditOptions::default())
            .err()
            .unwrap_or_else(|| panic!("{name}: prepare without a refusal"));
        assert_eq!(error.kind, ErrorKind::Malformed, "{name}: {error:?}");
        assert!(
            error.message.starts_with("annots.piece_info"),
            "{name}: {}",
            error.message
        );
        let (doc, result) = run(bytes, &plan);
        assert_eq!(result.expect_err(name).kind, ErrorKind::Malformed, "{name}");
        assert!(changed(&doc).is_empty(), "{name}: the document was changed");
    }
    for (name, bytes) in [
        (
            "/Info — словарь",
            piece("/PieceInfo << >>", "/PieceInfo 8 0 R", "9 0 R"),
        ),
        (
            "/PieceInfo — на null",
            piece("/PieceInfo 8 0 R", "/PieceInfo null", ""),
        ),
    ] {
        let (_, result) = run(&bytes, &plan);
        assert_eq!(result.expect(name).pages, vec![1], "{name}");
    }
}

/// T7, T8, T10, diff review of P2 (D8): an appearance without `/Subtype` is edited in place (the
/// number is the former, `/Subtype /Form`, `/Type` the former), an appearance missing only `/Type`
/// is not edited; `Redact`: `annots.redact`; a `TrapNet` left on a page with flattening:
/// `annots.trapnet_stale`.
#[test]
fn subtype_redact_trapnet() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
          /Contents 4 0 R /Annots [8 0 R 9 0 R 10 0 R 11 0 R] >>"
            .to_vec(),
        stream("", b"0 g 0 90 100 1 re f\n"),
        stream(
            "/Type /XObject /BBox [0 0 20 20] /Resources << >>",
            b"0 0 1 rg 2 2 16 16 re f",
        ),
        stream(
            "/Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"1 0 0 rg 2 2 16 16 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
            b"0 g 2 2 16 16 re f",
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N 5 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Stamp /Rect [40 10 60 30] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /Redact /Rect [70 10 90 30] /F 4 /AP << /N 7 0 R >> >>".to_vec(),
        b"<< /Type /Annot /Subtype /TrapNet /Rect [0 0 200 200] /F 4 /LastModified (D:2026) \
          /Version [] /AnnotStates [] >>"
            .to_vec(),
    ];
    let bytes = inputs::pdf(&objs, "1.7");
    let plan = Annotations {
        keep: Types::Only([Name::new("TrapNet")].into_iter().collect()),
        stamp: Types::All,
        purpose: Purpose::Print,
    };
    let (doc, result) = run(&bytes, &plan);
    let report = result.expect("operation");
    assert_eq!(report.pages, vec![1]);
    assert_eq!(report.stamped.values().sum::<usize>(), 3, "{report:?}");
    let codes: BTreeSet<&str> = report.warnings.iter().map(|w| w.code).collect();
    for code in [
        "annots.appearance_subtype",
        "annots.redact",
        "annots.trapnet_stale",
    ] {
        assert!(codes.contains(code), "{code}: {codes:?}");
    }
    let view = |n: u32| match doc.get(ObjId::new(n, 0)).unwrap().unwrap().body.clone() {
        Body::Stream(stream) => stream.dict,
        other => panic!("{other:?}"),
    };
    assert!(
        changed(&doc).contains(&5),
        "an appearance without /Subtype is edited in place"
    );
    let dict = view(5);
    assert_eq!(dict.get(b"Subtype"), Some(&Object::Name(Name::new("Form"))));
    assert_eq!(dict.get(b"Type"), Some(&Object::Name(Name::new("XObject"))));
    assert!(
        !changed(&doc).contains(&6),
        "an appearance without one /Type is not edited"
    );
    assert!(view(6).get(b"Type").is_none());
    assert!(!changed(&doc).contains(&7));
}

/// A page: two tiny `Square`s at the corners (the bounding rectangle is 10⁴ × 10⁴) and `strips`
/// pairs of thin strips across the whole width in one height band: a `Square`, then a `Stamp` above
/// it; the `/Rect`s do not intersect.
fn strips(strips: u32) -> Vec<u8> {
    let mut d = Doc::new();
    let ap = d.ap(1, "");
    let add = |d: &mut Doc, subtype: &str, rect: String| {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /{subtype} /Rect [{rect}] /F 4 \
                 /AP << /N {ap} 0 R >> >>"
            ),
            subtype,
            Some(1),
            true,
        );
    };
    add(&mut d, "Square", String::from("0 0 1 1"));
    add(&mut d, "Square", String::from("10000 10000 10001 10001"));
    for i in 0..strips {
        let y = 5000.0 + f64::from(i) * 0.02;
        add(
            &mut d,
            "Square",
            format!("100 {y:.3} 9900 {:.3}", y + 0.005),
        );
        add(
            &mut d,
            "Stamp",
            format!("100 {:.3} 9900 {:.3}", y + 0.01, y + 0.015),
        );
    }
    d.build("").bytes
}

/// T7, diff review of P2 (R1): `annots.order` within the page work limit is exact (the thin strips
/// do not intersect: no warning); beyond the limit the number is an upper estimate by the bounding
/// rectangle of the kept ones, and the text says so.
#[test]
fn order_estimate_is_marked() {
    let mut plan = gs(Purpose::Print);
    plan.keep = Types::Only(BTreeSet::from([Name::new("Square")]));
    plan.stamp = Types::All;
    let (_, result) = run(&strips(20), &plan);
    let report = result.expect("operation");
    assert!(
        report.warnings.iter().all(|w| w.code != "annots.order"),
        "{:?}",
        report.warnings
    );
    let (_, result) = run(&strips(500), &plan);
    let report = result.expect("operation");
    let order: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == "annots.order")
        .collect();
    assert_eq!(order.len(), 1, "{:?}", report.warnings);
    assert!(
        order[0].text.contains("upper estimate"),
        "{}",
        order[0].text
    );
    let n: usize = order[0]
        .text
        .rsplit(": ")
        .next()
        .and_then(|n| n.parse().ok())
        .expect("number");
    assert!((1..=500).contains(&n), "{n}");
}

/// Diff review of P2 (R2): the appearance refers to `/pdfe1` (`XObject`) and `/pdfe2`
/// (`Properties`), which are not in its `/Resources`: they are looked up in the page resources both
/// before and after the flattening; the new page names do not take them (such names are already
/// among the taken `taken_names`: the appearance is a bound frame).
#[test]
fn missing_view_names_stay_free() {
    let mut d = Doc::new();
    let ap = d.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
        b"/pdfe1 Do /OC /pdfe2 BDC EMC 0 0 10 10 re f",
    ));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [40 50 60 70] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Stamp",
        Some(1),
        true,
    );
    let bytes = d.build("").bytes;
    let (doc, result) = run(&bytes, &gs(Purpose::Print));
    let report = result.expect("operation");
    assert_eq!(report.pages, vec![1], "{report:?}");
    let Body::Object(Object::Dict(page)) = doc.get(ObjId::new(3, 0)).unwrap().unwrap().body.clone()
    else {
        panic!("page");
    };
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("/Resources");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        panic!("/XObject");
    };
    let names: Vec<&[u8]> = xobjects
        .iter()
        .filter(|(_, value)| **value == Object::Ref(ObjId::new(ap, 0)))
        .map(|(name, _)| name.as_bytes())
        .collect();
    assert_eq!(names.len(), 1, "{xobjects:?}");
    assert!(
        names[0] != b"pdfe1" && names[0] != b"pdfe2",
        "{:?}",
        String::from_utf8_lossy(names[0])
    );
}
