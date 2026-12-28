//! The render of the output of the annotations operation: the removed annotations disappear from
//! the print, the kept ones are drawn as before. The inputs — the synthetic
//! `crates/ifpdf-content/tests/edit_annots_inputs/mod.rs` without compositor flags (no `Highlight`,
//! `/CA`, `/ca`, `/BM` in the annotations); the test asserts the equality of the sides'
//! `compositor_enabled`.
#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::BTreeSet;

use ifpdf_content::edit::annots::{self, Annotations, Purpose, Types};
use ifpdf_model::{
    Bytes, Document, EditOptions, Layout, Limits, Name, ObjId, Object, Put, Repair, SaveOptions,
};
use ifpdf_render::{Composes, Options, Plates, render};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("the input opens")
}

/// Write and read again: the render is of the output as a file.
fn reopen(doc: &Document) -> Document {
    let saved = doc
        .save(&SaveOptions {
            layout: Layout::Classic,
            compress: false,
            ..SaveOptions::default()
        })
        .expect("write");
    open(&saved.bytes)
}

/// The plates of page 1 and the compositor decision.
fn rendered(doc: &Document, annotations: bool) -> (Plates, bool) {
    let page = doc.page(1).expect("page").expect("readable");
    let mut options = Options::new(72);
    let annotations = if annotations {
        ifpdf_model::AnnotationChoice::Print
    } else {
        ifpdf_model::AnnotationChoice::None
    };
    options.annotations = annotations;
    let plates = render(doc, &page, &options).expect("render").plates;
    let composes = Composes::new(doc, annotations)
        .expect("layers")
        .page(&page)
        .expect("compositor");
    (plates, composes)
}

/// The plates of page 1 with annotations in 'draft': the not-ready one (`AnnotationSynth` of a
/// field appearance with a font from `/DR`) is skipped — for the positive control.
fn drafted(doc: &Document) -> Plates {
    let page = doc.page(1).expect("page").expect("readable");
    let mut options = Options::new(72);
    options.annotations = ifpdf_model::AnnotationChoice::Print;
    options.draft = true;
    render(doc, &page, &options).expect("render").plates
}

fn run(input: &inputs::Input, keep: Types) -> Document {
    let mut doc = open(&input.bytes);
    let plan = Annotations {
        keep,
        stamp: Types::None,
        purpose: Purpose::Print,
    };
    annots::apply(&mut doc, &plan, &EditOptions::default()).expect("operation");
    reopen(&doc)
}

/// Inputs without compositor flags.
fn inputs() -> Vec<(&'static str, inputs::Input)> {
    vec![
        ("types", inputs::types_without(&["Highlight"])),
        ("flags", inputs::flags()),
        ("widgets", inputs::widgets()),
        ("pairs", inputs::pairs()),
    ]
}

/// Remove everything (`keep: None, stamp: None`): the output print = the input without annotations,
/// 0 levels.
#[test]
fn drop_all_renders_as_without_annotations() {
    for (name, input) in inputs() {
        let source = open(&input.bytes);
        let out = run(&input, Types::None);
        let (got, got_composes) = rendered(&out, true);
        let (want, want_composes) = rendered(&source, false);
        assert_eq!(got_composes, want_composes, "{name}: compositor");
        assert!(
            got == want,
            "{name}: plates of the output and the input without annotations"
        );
        // The positive control: the input's annotations are printed.
        assert!(
            drafted(&source) != want,
            "{name}: the annotations of the input are not visible"
        );
    }
}

/// The input gets `Hidden` (bit 2 of `/F`) on the annotations `ids` by a store edit.
fn hide(input: &inputs::Input, ids: &BTreeSet<u32>) -> Document {
    let mut doc = open(&input.bytes);
    doc.edit_pages(|edit| {
        for id in ids {
            edit.batch().edit(ObjId::new(*id, 0), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    let flags = match dict.get(b"F") {
                        Some(Object::Int(flags)) => *flags,
                        _ => 0,
                    };
                    dict.insert(Name::new("F"), Object::Int(flags | 2));
                }
                Ok(())
            })?;
        }
        Ok(())
    })
    .expect("twin");
    reopen(&doc)
}

/// Remove a part (`keep: Only{Square, Text}`, `stamp: None`): the output print = the print of the
/// twin where the other annotations are hidden.
#[test]
fn drop_part_renders_as_hidden_twin() {
    let keep: BTreeSet<Name> = ["Square", "Text"].into_iter().map(Name::new).collect();
    for (name, input) in inputs() {
        let others: BTreeSet<u32> = input
            .annots
            .iter()
            .filter(|a| !keep.contains(&Name::new(a.subtype.as_str())))
            .map(|a| a.id)
            .collect();
        let twin = hide(&input, &others);
        let out = run(&input, Types::Only(keep.clone()));
        let (got, got_composes) = rendered(&out, true);
        let (want, want_composes) = rendered(&twin, true);
        assert_eq!(got_composes, want_composes, "{name}: compositor");
        assert!(got == want, "{name}: plates of the output and the twin");
    }
}

/// Part 2, render (a): gs mode `-dPreserveAnnots=false` — `render(output, true)` = `render(input,
/// true)`, 0 levels, on inputs with the same compositor flag of both sides (the test asserts this).
/// The visible are stamped, the invisible removed.
#[test]
fn stamp_all_renders_as_input() {
    let plan = Annotations::gs(&annots::GsKeys {
        preserve: false,
        ..annots::GsKeys::default()
    });
    for (name, input) in [
        ("types", inputs::types_without(&["Highlight"])),
        ("pairs", inputs::pairs()),
        ("order", inputs::order()),
        ("geom", inputs::geom()),
        (
            "flags without Link without an appearance",
            inputs::flags_with(false),
        ),
    ] {
        let source = open(&input.bytes);
        let mut doc = open(&input.bytes);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(
            report.stamped.values().sum::<usize>() > 0,
            "{name}: {report:?}"
        );
        let out = reopen(&doc);
        assert!(
            out.page(1)
                .expect("page")
                .expect("readable")
                .dict()
                .get(b"Annots")
                .is_none(),
            "{name}: /Annots removed"
        );
        let (got, got_composes) = rendered(&out, true);
        let (want, want_composes) = rendered(&source, true);
        assert_eq!(got_composes, want_composes, "{name}: compositor");
        assert!(got == want, "{name}: plates of the output and the input");
        assert!(
            drafted(&source) != rendered(&source, false).0,
            "{name}: the annotations of the input are visible"
        );
    }
}

// ------------------------------------------------------------ part 2: cases (a)

/// Stamp everything in gs mode `-dPreserveAnnots=false` (with `View` — with `-dPrinted=false`); the
/// output is written and re-read.
fn stamp(bytes: &[u8], purpose: Purpose) -> (Document, annots::Report) {
    let mut plan = Annotations::gs(&annots::GsKeys {
        preserve: false,
        ..annots::GsKeys::default()
    });
    plan.purpose = purpose;
    let mut doc = open(bytes);
    let report = annots::apply(&mut doc, &plan, &EditOptions::default())
        .unwrap_or_else(|e| panic!("operation: {e:?}"));
    (reopen(&doc), report)
}

/// The compositor flag of the sides: equal — the plates are equal; otherwise — the class
/// 'compositor', the test asserts exactly the pair `(input, output)`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sides {
    Same,
    Class(bool, bool),
}

/// The output print against the input print; the positive control — the input's annotations are
/// visible.
fn check(name: &str, bytes: &[u8], sides: Sides) -> annots::Report {
    let source = open(bytes);
    let (out, report) = stamp(bytes, Purpose::Print);
    assert!(
        report.stamped.values().sum::<usize>() > 0,
        "{name}: nothing stamped: {report:?}"
    );
    assert!(
        out.page(1)
            .expect("page")
            .expect("readable")
            .dict()
            .get(b"Annots")
            .is_none(),
        "{name}: /Annots removed"
    );
    let (got, got_composes) = rendered(&out, true);
    let (want, want_composes) = rendered(&source, true);
    match sides {
        Sides::Same => {
            assert_eq!(
                (want_composes, got_composes),
                (want_composes, want_composes),
                "{name}: the compositor flag of the sides"
            );
            assert!(got == want, "{name}: plates of the output and the input");
        }
        Sides::Class(input, output) => {
            assert_eq!(
                (want_composes, got_composes),
                (input, output),
                "{name}: the 'compositor' class"
            );
        }
    }
    assert!(
        drafted(&source) != rendered(&source, false).0,
        "{name}: the annotations of the input are visible"
    );
    report
}

/// One `Square` with the appearance `ap_extra` (the stream dictionary) and the data `data`;
/// `page_extra` — the page keys, `annot_extra` — the annotation's.
fn single(page_extra: &str, ap_dict: &str, data: &[u8], annot_extra: &str) -> Vec<u8> {
    let mut d = inputs::Doc::new();
    d.page_extra = page_extra.to_string();
    let ap = d.add(inputs::stream(ap_dict, data));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [40 50 100 90] /F 4 {annot_extra} \
             /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    d.build("").bytes
}

/// One annotation of the keys `annot` with the appearance `ap_dict`, `data`, over a filled part of
/// the page, in a file of `version`.
fn marked(version: &str, page_extra: &str, ap_dict: &str, data: &[u8], annot: &str) -> Vec<u8> {
    let mut d = inputs::Doc::with_content(b"0.2 0.6 0.9 rg 20 30 120 80 re f");
    d.version = version.to_string();
    d.page_extra = page_extra.to_string();
    let ap = d.add(inputs::stream(ap_dict, data));
    let body = format!("<< /Type /Annot {annot} /AP << /N {ap} 0 R >> >>");
    d.annot(body, "", Some(1), true);
    d.build("").bytes
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>";
const SQUARE: &[u8] = b"0.25 0.5 0.75 rg 2 2 16 16 re f";

/// The page and the appearance: `/Rotate`, `/UserUnit`, `/CropBox`, `/Matrix` with `/BBox` away
/// from the origin, an appearance from `/AS`, an appearance without `/Subtype` (T8), `BM /Multiply`
/// inside the appearance, the page `/Group /CS`, `/OC` on and off. What the page run places:
/// `NoRotate`, `/BM`, `/FixedPrint`.
#[test]
fn stamp_cases_render_as_input() {
    let mut cases: Vec<(String, Vec<u8>, Sides)> = Vec::new();
    for rotate in [90, 180, 270] {
        cases.push((
            format!("/Rotate {rotate}"),
            single(&format!("/Rotate {rotate}"), FORM, SQUARE, ""),
            Sides::Same,
        ));
    }
    cases.push((
        "/UserUnit 2".into(),
        single("/UserUnit 2", FORM, SQUARE, ""),
        Sides::Same,
    ));
    cases.push((
        "/CropBox со смещением".into(),
        single("/CropBox [15 12 190 195]", FORM, SQUARE, ""),
        Sides::Same,
    ));
    cases.push((
        "/Matrix поворота, /BBox вне начала".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [5 5 45 25] /Matrix [0 1 -1 0 30 5] \
             /Resources << >>",
            b"0.25 0.5 0.75 rg 0 0 50 30 re f 1 0 0 rg 6 6 10 10 re f",
            "",
        ),
        Sides::Same,
    ));
    cases.push((
        "вид без /Subtype".into(),
        single("", "/BBox [0 0 20 20] /Resources << >>", SQUARE, ""),
        Sides::Same,
    ));
    cases.push((
        "BM /Multiply внутри вида".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
             /Resources << /ExtGState << /G << /BM /Multiply >> >> >>",
            b"/G gs 0.25 0.5 0.75 rg 2 2 16 16 re f",
            "",
        ),
        Sides::Same,
    ));
    cases.push((
        "/Group /CS страницы".into(),
        single(
            "/Group << /S /Transparency /CS /DeviceRGB >>",
            FORM,
            SQUARE,
            "",
        ),
        Sides::Same,
    ));
    // An appearance from the `/AS` state.
    {
        let mut d = inputs::Doc::new();
        let (on, off) = (d.ap(1, ""), d.ap(2, ""));
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /V /On /AS /On /F 4 \
                 /Rect [40 50 60 70] /AP << /N << /On {on} 0 R /Off {off} 0 R >> >> >>"
            ),
            "Widget",
            Some(1),
            true,
        );
        cases.push(("вид из /AS".into(), d.build("").bytes, Sides::Same));
    }
    // The annotation's `/OC`: the layer is off (input `oc`) and on.
    cases.push(("/OC выкл.".into(), inputs::oc().bytes, Sides::Same));
    {
        let mut d = inputs::Doc::new();
        let ocg = d.add(b"<< /Type /OCG /Name (on) >>".to_vec());
        d.cat_extra = format!("/OCProperties << /OCGs [{ocg} 0 R] /D << /ON [{ocg} 0 R] >> >>");
        let ap = d.ap(1, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [40 50 60 70] /F 4 /OC {ocg} 0 R \
                 /AP << /N {ap} 0 R >> >>"
            ),
            "Square",
            Some(1),
            true,
        );
        cases.push(("/OC вкл.".into(), d.build("").bytes, Sides::Same));
    }
    // The 'compositor' classes: the flag is in the input and not in the output — `Highlight` and
    // `/CA 0.5` in PDF 1.7. An appearance with an isolated group and knockout composes both.
    //
    {
        let mut d = inputs::Doc::new();
        let ap = d.ap(1, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Highlight /Rect [40 50 60 70] /F 4 \
                 /QuadPoints [40 70 60 70 40 50 60 50] /AP << /N {ap} 0 R >> >>"
            ),
            "Highlight",
            Some(1),
            true,
        );
        cases.push((
            "Highlight".into(),
            d.build("").bytes,
            Sides::Class(true, false),
        ));
    }
    cases.push((
        "/CA 0.5 в PDF 1.7".into(),
        single("", FORM, SQUARE, "/CA 0.5"),
        Sides::Class(true, false),
    ));
    cases.push((
        "/Group изолированная с выбиванием".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >> \
             /Group << /S /Transparency /I true /K true >>",
            SQUARE,
            "",
        ),
        Sides::Same,
    ));
    cases.push((
        "a state with /ca".into(),
        single(
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
             /Resources << /ExtGState << /G << /ca 0.5 >> >> >>",
            b"/G gs 0.25 0.5 0.75 rg 2 2 16 16 re f",
            "",
        ),
        Sides::Same,
    ));
    // `widgets` without `Tx` without an appearance; an appearance with a font only in `/DR` is not
    // drawn by the input render (`NotReady`, its expectation is only (b)): in the input it is
    // hidden.
    {
        let widgets = inputs::widgets_with(false);
        let twin = hide(&widgets, &BTreeSet::from([widgets.by_view(7)]));
        let bytes = twin
            .save(&SaveOptions {
                layout: Layout::Classic,
                compress: false,
                ..SaveOptions::default()
            })
            .expect("write")
            .bytes
            .to_vec();
        cases.push((
            "widgets without Tx without an appearance".into(),
            bytes,
            Sides::Same,
        ));
    }
    // The turn comes before the scale of the appearance onto `/Rect`; a `/Rect` of zero width has
    // no scale.
    for (name, rect) in [
        ("NoRotate, scaled", "[40 50 100 90]"),
        ("NoRotate, zero width", "[40 50 40 90]"),
    ] {
        let annot = format!("/Subtype /Square /Rect {rect} /F 20");
        let bytes = marked("1.7", "/Rotate 90", FORM, SQUARE, &annot);
        cases.push((name.into(), bytes, Sides::Same));
    }
    // Two paints that overlap meet the page once, as one group.
    let twice = b"0.25 0.5 0.75 rg 2 2 12 12 re f 0.75 0.5 0.25 rg 6 6 12 12 re f";
    for (name, version, group) in [
        ("/BM of 2.0, no group", "2.0", ""),
        (
            "/BM of 2.0, a group",
            "2.0",
            "/Group << /S /Transparency >>",
        ),
        ("/BM in 1.7, no group", "1.7", ""),
    ] {
        let annot = "/Subtype /Square /Rect [40 50 100 90] /F 4 /BM /Multiply";
        let bytes = marked(version, "", &format!("{FORM} {group}"), twice, annot);
        cases.push((name.into(), bytes, Sides::Same));
    }
    // The media is the `/MediaBox`, its origin away from 0, its unit 2.
    {
        let annot = "/Subtype /Watermark /Rect [40 50 100 90] /F 4 \
                     /FixedPrint << /Type /FixedPrint /H 0.25 /V 0.5 >>";
        let mut bytes = marked("1.7", "/UserUnit 2", FORM, SQUARE, annot);
        let (from, to) = (b"/MediaBox [0 0 200 200]", b"/MediaBox [9 7 160 170]");
        let at = bytes
            .windows(from.len())
            .position(|part| part == from)
            .expect("the page box");
        bytes[at..at + to.len()].copy_from_slice(to);
        cases.push(("/FixedPrint".into(), bytes, Sides::Same));
    }
    for (name, bytes, sides) in &cases {
        let report = check(name, bytes, *sides);
        let opacity = report
            .warnings
            .iter()
            .any(|w| w.code == "annots.opacity_1x");
        assert_eq!(
            opacity,
            name.starts_with("/CA"),
            "{name}: annots.opacity_1x"
        );
    }
}

/// A common appearance for three annotations: one name in the page resources, three `Do` calls; the
/// appearance stream is the former object.
#[test]
fn shared_view_is_one_name() {
    let mut d = inputs::Doc::new();
    let ap = d.ap(1, "");
    for x in [20, 80, 140] {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [{x} 50 {} 70] /F 4 \
                 /AP << /N {ap} 0 R >> >>",
                x + 20
            ),
            "Square",
            Some(1),
            true,
        );
    }
    let bytes = d.build("").bytes;
    let (out, _) = stamp(&bytes, Purpose::Print);
    let page = out.page(1).expect("page").expect("readable");
    let resources = match page.dict().get(b"Resources") {
        Some(Object::Dict(dict)) => dict.clone(),
        Some(Object::Ref(id)) => match out.get(*id).expect("resources").as_deref().map(|p| &p.body)
        {
            Some(ifpdf_model::Body::Object(Object::Dict(dict))) => dict.clone(),
            other => panic!("resources: {other:?}"),
        },
        other => panic!("resources: {other:?}"),
    };
    let xobjects = match resources.get(b"XObject") {
        Some(Object::Dict(dict)) => dict.clone(),
        other => panic!("/XObject: {other:?}"),
    };
    let views: Vec<_> = xobjects
        .iter()
        .filter(|(_, value)| **value == Object::Ref(ObjId::new(ap, 0)))
        .collect();
    assert_eq!(views.len(), 1, "one appearance name: {xobjects:?}");
    let name = views[0].0.as_bytes().to_vec();
    let mut call = b"/".to_vec();
    call.extend_from_slice(&name);
    call.extend_from_slice(b" Do");
    // Writing without compression: the new content parts are read as is.
    let text = out
        .save(&SaveOptions {
            layout: Layout::Classic,
            compress: false,
            ..SaveOptions::default()
        })
        .expect("write")
        .bytes
        .to_vec();
    let calls = text
        .windows(call.len())
        .filter(|w| *w == call.as_slice())
        .count();
    assert_eq!(calls, 3, "three calls of the appearance");
    check("common appearance", &bytes, Sides::Same);
}

/// The input gets `/F` by the annotation numbers by a store edit; the output is re-read.
fn with_flags(bytes: &[u8], flags: &[(u32, i64)]) -> Document {
    let mut doc = open(bytes);
    doc.edit_pages(|edit| {
        for (id, value) in flags {
            edit.batch().edit(ObjId::new(*id, 0), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("F"), Object::Int(*value));
                }
                Ok(())
            })?;
        }
        Ok(())
    })
    .expect("twin");
    reopen(&doc)
}

/// Screen (`purpose: View`, gs mode `-dPreserveAnnots=false -dPrinted=false`): the output print =
/// the print of the twin where for those visible on screen (Table 167: without `Hidden` and
/// `NoView`) `/F` = `Print`, for the others — `Hidden`.
#[test]
fn view_stamp_renders_as_print_twin() {
    let input = inputs::flags_with(false);
    let source = open(&input.bytes);
    let mut twin = Vec::new();
    for annot in &input.annots {
        let dict = match source
            .get(ObjId::new(annot.id, 0))
            .expect("object")
            .as_deref()
        {
            Some(parsed) => match &parsed.body {
                ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
                other => panic!("annotation {}: {other:?}", annot.id),
            },
            None => panic!("annotation {}", annot.id),
        };
        let flags = match dict.get(b"F") {
            Some(Object::Int(flags)) => *flags,
            _ => 0,
        };
        let screen = flags & (2 | 32) == 0;
        twin.push((annot.id, if screen { 4 } else { 2 }));
    }
    assert!(twin.iter().any(|(_, f)| *f == 2) && twin.iter().any(|(_, f)| *f == 4));
    let twin = with_flags(&input.bytes, &twin);
    let (out, report) = stamp(&input.bytes, Purpose::View);
    assert!(report.stamped.values().sum::<usize>() > 0, "{report:?}");
    let (got, got_composes) = rendered(&out, true);
    let (want, want_composes) = rendered(&twin, true);
    assert_eq!(got_composes, want_composes, "compositor");
    assert!(got == want, "plates of the output and the twin");
    // The positive control: the screen and the print of the input differ.
    let (print, _) = stamp(&input.bytes, Purpose::Print);
    assert!(
        rendered(&print, true).0 != got,
        "screen and print give the same"
    );
}

/// Part: `keep: Only{Square}`, `stamp: All`. A kept one after a stamped one — equality (a); a kept
/// one before an intersecting `Stamp` — `annots.order`, the pixels outside the intersection are
/// equal (T7).
#[test]
fn part_stamp_keeps_order() {
    let plan = Annotations {
        keep: Types::Only(BTreeSet::from([Name::new("Square")])),
        stamp: Types::All,
        purpose: Purpose::Print,
    };
    let run = |bytes: &[u8]| {
        let mut doc = open(bytes);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).expect("operation");
        (reopen(&doc), report)
    };
    let order = |report: &annots::Report| report.warnings.iter().any(|w| w.code == "annots.order");
    // `Stamp` before `Square`: the drawing order is as before.
    let mut d = inputs::Doc::new();
    let (a1, a2) = (d.ap(1, ""), d.ap(2, ""));
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [30 30 70 70] /F 4 /AP << /N {a1} 0 R >> >>"
        ),
        "Stamp",
        Some(1),
        true,
    );
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N {a2} 0 R >> >>"
        ),
        "Square",
        Some(2),
        true,
    );
    let after = d.build("");
    let (out, report) = run(&after.bytes);
    assert!(!order(&report), "{report:?}");
    assert_eq!(report.kept.values().sum::<usize>(), 1);
    assert_eq!(report.stamped.values().sum::<usize>(), 1);
    let source = open(&after.bytes);
    let (got, gc) = rendered(&out, true);
    let (want, wc) = rendered(&source, true);
    assert_eq!(gc, wc, "compositor");
    assert!(got == want, "plates of the output and the input");
    // `Square` before `Stamp` (input `order`): the kept one is now above the stamped one.
    let before = inputs::order();
    let (out, report) = run(&before.bytes);
    assert!(order(&report), "{report:?}");
    let source = open(&before.bytes);
    let (got, _) = rendered(&out, true);
    let (want, _) = rendered(&source, true);
    assert!(got != want, "the intersection must differ");
    // The intersection of `/Rect` [30 30 50 50] in pixels at 72 ppi: rows from top to bottom.
    let (w, h) = (got.width as usize, got.height as usize);
    let inside = |x: usize, y: usize| {
        let (px, py) = (x as f64 + 0.5, h as f64 - (y as f64 + 0.5));
        (29.0..=51.0).contains(&px) && (29.0..=51.0).contains(&py)
    };
    for (g, wnt) in got.planes.iter().zip(&want.planes) {
        let (ifpdf_render::Samples::U8(g), ifpdf_render::Samples::U8(wnt)) =
            (&g.samples, &wnt.samples)
        else {
            panic!("8 bits");
        };
        for y in 0..h {
            for x in 0..w {
                if !inside(x, y) {
                    assert_eq!(
                        g[y * w + x],
                        wnt[y * w + x],
                        "pixel ({x}, {y}) outside the intersection"
                    );
                }
            }
        }
    }
}

/// A `Tx` field without an appearance and without `/V` — its own appearance `Empty`,
/// `stamped_empty`, the output print equals the input print (nothing to draw). The same field with
/// `/V` the render would draw (the input print is `NotReady`, the pixels cannot be compared) — the
/// refusal `annots.own_view`, not removal as an empty one.
#[test]
fn own_without_marks_renders_as_input() {
    for value in ["", "/V (Abc)"] {
        let name = format!("Tx field without an appearance {value}");
        let mut d = inputs::Doc::new();
        let ap = d.add(inputs::stream(FORM, SQUARE));
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [40 50 100 90] /F 4 \
                 /AP << /N {ap} 0 R >> >>"
            ),
            "Square",
            Some(1),
            true,
        );
        let widget = d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (e) /F 4 /Rect [40 120 160 140] \
                 /MK << >> /DA (/Helv 10 Tf 0 g) {value} >>"
            ),
            "Widget",
            None,
            true,
        );
        d.fields.push(widget);
        let font = d.add(
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_vec(),
        );
        let bytes = d
            .build(&format!("/DR << /Font << /Helv {font} 0 R >> >>"))
            .bytes;
        let mut plan = Annotations::gs(&annots::GsKeys {
            preserve: false,
            ..annots::GsKeys::default()
        });
        plan.purpose = Purpose::Print;
        let mut doc = open(&bytes);
        let result = annots::apply(&mut doc, &plan, &EditOptions::default());
        if !value.is_empty() {
            let error = result.expect_err(&name);
            assert!(
                error.message.starts_with("annots.own_view: "),
                "{name}: {error:?}"
            );
            continue;
        }
        match result {
            Ok(report) => {
                let out = reopen(&doc);
                assert!(
                    rendered(&out, true).0 == rendered(&open(&bytes), true).0,
                    "{name}: plates of the output and the input"
                );
                assert_eq!(
                    report.stamped_empty.get(&Name::new("Widget")),
                    Some(&1),
                    "{name}: {report:?}"
                );
            }
            Err(error) => panic!("{name}: {error:?}"),
        }
    }
    // The flattening writes the run's drawing with its turn and its mode. The rectangles of the
    // turned ones reach over the page edge and are turned onto the page: a `/BBox` turned with
    // them would clip.
    let highlight = |rect: [i32; 4], keys: &str| {
        let [l, b, r, t] = rect;
        format!(
            "/Subtype /Highlight /Rect [{l} {b} {r} {t}] /C [1 0.8 0] \
             /QuadPoints [{l} {t} {r} {t} {l} {b} {r} {b}] {keys}"
        )
    };
    let square = |rect: &str, color: &str, keys: &str| {
        format!("/Subtype /Square /Rect [{rect}] /C [{color}] /BS << /W 4 >> {keys}")
    };
    let states = "/ExtGState << /pdfe0 << /BM /Screen >> /pdfe1 << /ca 0.5 >> >>";
    let page = |version: &str, page_extra: &str, resources: &str, annotations: &[String]| {
        let content: &[u8] = match resources {
            "" => b"0.6 0.8 0.3 rg 20 20 90 120 re f",
            _ => b"0.6 0.8 0.3 rg 20 20 90 120 re f /pdfe0 gs 60 60 90 90 re f /pdfe1 gs 0 0 50 50 re f",
        };
        let listed: Vec<String> = annotations
            .iter()
            .map(|keys| format!("<< /Type /Annot {keys} >>"))
            .collect();
        inputs::pdf(
            &[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                     /Resources << {resources} >> {page_extra} /Annots [{}] >>",
                    listed.join(" ")
                )
                .into_bytes(),
                inputs::stream("", content),
            ],
            version,
        )
    };
    for (name, version, page_extra, resources, annotations) in [
        (
            "NoRotate Square and Highlight, /Rotate 270",
            "1.7",
            "/Rotate 270",
            "",
            vec![
                square("150 100 260 130", "1 0 0", "/F 20"),
                highlight([130, 160, 240, 180], "/F 20"),
            ],
        ),
        (
            "a /BM of PDF 2.0 in place of the group's Multiply",
            "2.0",
            "",
            "",
            // The builder gives Multiply to the groups after the first: two quadrilaterals.
            vec![
                "/Subtype /Highlight /Rect [30 30 120 60] /C [1 0.8 0.4] /F 4 /BM /Darken \
                 /QuadPoints [30 60 90 60 30 30 90 30 60 60 120 60 60 30 120 30]"
                    .to_owned(),
            ],
        ),
        (
            "one mode twice, its name taken by the page",
            "2.0",
            "",
            states,
            vec![
                square("30 30 120 60", "1 0.2 0", "/F 4 /BM /Darken"),
                square("40 80 130 110", "0 0.2 1", "/F 4 /BM /Darken"),
            ],
        ),
        (
            "two direct dictionaries",
            "1.7",
            "",
            "",
            vec![
                square("30 30 120 60", "1 0 0", "/F 4"),
                square("40 80 130 110", "0 0 1", "/F 4"),
            ],
        ),
    ] {
        let bytes = page(version, page_extra, resources, &annotations);
        let report = check(name, &bytes, Sides::Same);
        assert_eq!(
            report.stamped.values().sum::<usize>(),
            annotations.len(),
            "{name}: {report:?}"
        );
    }
    // A drawing under `/BM` meets the fill of the page as one group. The mode is read: the picture
    // is not that of the twin without the key.
    let marker = "/Subtype /Highlight /Rect [30 30 100 90] /C [1 0.8 0.4] /F 4 \
                  /QuadPoints [30 50 100 50 30 30 100 30 30 90 100 90 30 70 100 70]";
    for (name, keys) in [
        (
            "two pieces that overlap under /BM",
            "/Subtype /Square /Rect [30 30 100 90] /C [1 0 0] /IC [0 1 0.5] /BS << /W 8 >> \
             /ca 0.5 /F 4",
        ),
        ("two quadrilaterals under /BM", marker),
        (
            "the border of a Link under /BM",
            "/Subtype /Link /Rect [30 30 100 90] /C [1 0.5 0.5] /Border [0 0 6] /F 4",
        ),
    ] {
        let with = |more: &str| page("1.7", "", "", &[format!("{keys} {more}")]);
        let bytes = with("/BM /Multiply");
        check(name, &bytes, Sides::Same);
        let drawn = rendered(&open(&bytes), true).0;
        let plain = rendered(&open(&with("")), true).0;
        assert!(drawn != plain, "{name}: the twin without /BM");
        if keys == marker {
            // The builder's Multiply of the later line is not once more in the group's.
            for plane in &drawn.planes {
                let at = |y: usize| {
                    let place = (200 - y) * drawn.width as usize + 65;
                    match &plane.samples {
                        ifpdf_render::Samples::U8(samples) => u32::from(samples[place]),
                        ifpdf_render::Samples::U16(samples) => u32::from(samples[place]),
                    }
                };
                assert_eq!(at(40), at(80), "{name}: two lines of one colour");
            }
        }
    }
}

/// `-dPreserveAnnots=false` on one page whose `/Annots` are a `Stamp` with `/AP`, a plain print
/// `Link` without `/AP` with the `/OC` of a layer that is on and a `Stamp` with `/AP`, the three
/// overlapping, then a `/BS 5` `Link` (D4) and a `/BS null` `Link` (D3) apart. The output render
/// equals the input render at 72 ppi, tolerance 0 (the order does not change with resolution),
/// `/Annots` is gone, the content holds the plain border's twin operators inside `/OC … BDC …
/// EMC`, and the D3 note is in the report. Catches the `Link` removed with nothing written, the
/// border written after the stamps, the D4 `Link` refused as a gs repair of its own appearance,
/// the wrapper left out (a layer that is on draws the same: only the bytes show it), the note
/// dropped.
#[test]
fn link_border_is_flattened_in_its_place() {
    let mut d = inputs::Doc::new();
    let ocg = d.add(b"<< /Type /OCG /Name (on) >>".to_vec());
    d.cat_extra = format!("/OCProperties << /OCGs [{ocg} 0 R] /D << /ON [{ocg} 0 R] >> >>");
    let below = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [40 50 100 90] /F 4 /AP << /N {below} 0 R >> >>"
        ),
        "Stamp",
        Some(1),
        true,
    );
    d.annot(
        format!("<< /Type /Annot /Subtype /Link /Rect [50 60 110 100] /F 4 /OC {ocg} 0 R >>"),
        "Link",
        None,
        true,
    );
    let above = d.ap(2, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [70 70 130 110] /F 4 /AP << /N {above} 0 R >> >>"
        ),
        "Stamp",
        Some(2),
        true,
    );
    d.annot(
        "<< /Type /Annot /Subtype /Link /Rect [10 130 60 180] /F 4 /BS 5 >>".into(),
        "Link",
        None,
        true,
    );
    let null = d.annot(
        "<< /Type /Annot /Subtype /Link /Rect [120 130 190 180] /F 4 /BS null >>".into(),
        "Link",
        None,
        true,
    );
    let bytes = d.build("").bytes;
    let report = check("Link borders between stamps", &bytes, Sides::Same);
    assert!(
        report
            .warnings
            .iter()
            .any(|note| note.code == "pdf.by_standard"
                && note.object == Some(ObjId::new(null, 0))
                && note.text.starts_with("/BS is null")),
        "the D3 note: {:?}",
        report.warnings
    );
    let (out, _) = stamp(&bytes, Purpose::Print);
    let saved = out
        .save(&SaveOptions {
            layout: Layout::Classic,
            compress: false,
            ..SaveOptions::default()
        })
        .expect("write")
        .bytes;
    // The twin of `/Rect [50 60 110 100]`, width 1, no `/C`: the rectangle reduced by 0.5 on each
    // side.
    let wrapped = b"BDC\nq 0 G 1 w [] 0 d 50.5 60.5 59 39 re S Q\nEMC\n";
    assert!(
        saved.windows(wrapped.len()).any(|window| window == wrapped),
        "the border inside /OC … BDC … EMC"
    );
    // The border the page run draws, turned or of its style.
    for (name, page_extra, keys) in [
        ("NoRotate, /Rotate 90", "/Rotate 90", "/F 20 /BS << /W 3 >>"),
        ("an underline", "", "/F 4 /BS << /S /U /W 3 >>"),
        ("round corners", "", "/F 4 /Border [12 8 3]"),
    ] {
        let mut d = inputs::Doc::new();
        d.page_extra = page_extra.into();
        d.annot(
            format!("<< /Type /Annot /Subtype /Link /Rect [90 60 160 100] /C [0 0.5 1] {keys} >>"),
            "Link",
            None,
            true,
        );
        check(name, &d.build("").bytes, Sides::Same);
    }
    // The same beside a widget with no field: the raster reads its page as gs does, the flattening
    // as the standard says, where the list of such a page is refused.
    let mut d = inputs::Doc::new();
    d.annot(
        "<< /Type /Annot /Subtype /Link /Rect [90 60 160 100] /F 4 >>".into(),
        "Link",
        None,
        true,
    );
    d.annot(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /F 4 /Rect [20 20 60 40] >>".into(),
        "Widget",
        None,
        true,
    );
    let bytes = d.build("").bytes;
    let (out, report) = stamp(&bytes, Purpose::Print);
    assert_eq!(report.stamped.get(&Name::new("Link")), Some(&1));
    let source = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("the input opens");
    assert!(
        rendered(&out, true).0 == rendered(&source, true).0,
        "a Link beside a widget with no field"
    );
}
