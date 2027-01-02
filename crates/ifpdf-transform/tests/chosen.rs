//! A list of chosen objects: these are converted and nothing else. The tests compare what the
//! interpreter gives before and after, and the saved bytes.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{
    Color, Flow, Interpreter, Omitted, Paint, PaintKind, Pos, Scope, Sink, Span, Src, StreamRef,
};
use ifpdf_model::{Body, Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    ColorTarget, ImageEncode, Item, Limits, Outcome, Overprint, Plan, RunOptions, RunReport,
    Selection, Side, Sources, Target, code, run, run_with,
};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";

/// RGB to CMYK.
fn plan() -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
    );
    let mut target = ColorTarget::new(profile(P), sources);
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn stream(dict: &str, data: &str) -> String {
    format!(
        "<< /Length {} {dict} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 99 99]";

/// A document of the pages `pages`, objects from 3 on, each its entries, and the objects `rest`.
fn open(pages: &[&str], rest: &[(u32, String)]) -> Document {
    let mut all: BTreeMap<u32, String> = rest.iter().cloned().collect();
    all.entry(1)
        .or_insert_with(|| "<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (3..).zip(pages).map(|(n, _)| format!("{n} 0 R")).collect();
    let node = format!(
        "<< /Type /Pages /MediaBox [0 0 99 99] /Count {} /Kids [{}] >>",
        pages.len(),
        kids.join(" ")
    );
    all.insert(2, node);
    for (number, page) in (3..).zip(pages) {
        all.insert(number, format!("<< /Type /Page /Parent 2 0 R {page} >>"));
    }
    let last = all.keys().max().copied().unwrap();
    let objects: Vec<Vec<u8>> = (1..=last)
        .map(|n| all.get(&n).map_or("null", String::as_str).into())
        .collect();
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).unwrap()
}

/// The decoded data of a stream.
fn content(doc: &Document, number: u32) -> String {
    let value = doc.value(id(number)).unwrap().unwrap();
    let mut data = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 20);
    doc.decode(value.stream().unwrap(), 1 << 20, &mut work, |chunk| {
        data.extend_from_slice(chunk)
    })
    .unwrap();
    String::from_utf8(data).unwrap()
}

/// The operator of `stream` that begins at the `n`th `text`.
fn span(doc: &Document, number: u32, text: &str, n: usize) -> Span {
    let data = content(doc, number);
    let (offset, _) = data.match_indices(text).nth(n).unwrap();
    let at = Pos {
        stream: StreamRef::Object(id(number)),
        offset: offset as u64,
    };
    Span { from: at, to: at }
}

fn saved(doc: &Document) -> Vec<u8> {
    let saved = doc.save(&SaveOptions::default()).unwrap();
    saved.bytes.to_vec()
}

fn ran(doc: &mut Document, only: Selection) -> RunReport {
    let mut options = RunOptions::default();
    options.only = Some(only);
    run_with(doc, &plan(), &options, &Limits::default()).unwrap()
}

/// T2: an item without a colour of its own, a plan with more than colours: an error that names it,
/// and the document as it was. An empty list changes nothing of what the plan would.
#[test]
fn bad_lists_and_plans() {
    let content = "1 0 0 rg 9 9 9 9 re f /Fm Do /Im Do BT /F 9 Tf (re f) Tj ET";
    let make = || {
        open(
            &[
                "/Contents 4 0 R /Resources << /XObject << /Fm 5 0 R /Im 6 0 R >> /Font << /F 7 0 \
                 R >> >>",
            ],
            &[
                (4, stream("", content)),
                (5, stream(FORM, "0 1 0 rg 1 1 2 2 re f")),
                (
                    6,
                    stream(
                        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
                         /BitsPerComponent 8",
                        "abc",
                    ),
                ),
                (
                    7,
                    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
                ),
                (8, "<< /PatternType 2 /Shading 9 0 R >>".into()),
                (
                    9,
                    "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function << \
                     /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
                        .into(),
                ),
            ],
        )
    };
    let before = saved(&make());
    let operator = |text: &str| {
        let doc = make();
        let mut list = Selection::default();
        // A good item first: the error has to come before it is changed.
        list.add_operator(span(&doc, 4, "f", 0));
        list.add_object(id(6));
        let bad = span(&doc, 4, text, 0);
        list.add_operator(bad);
        let at = bad.from.offset;
        (list, format!("stream 4 0, offset {at}"))
    };
    let object = |number| {
        let mut list = Selection::default();
        list.add_object(id(6));
        list.add_object(id(number));
        (list, format!("obj {number} 0"))
    };
    let mut lists: Vec<(Selection, String)> = ["/Fm Do", "/Im Do", "e f /Fm", "e f) Tj"]
        .map(operator)
        .into();
    lists.extend([5, 7, 8, 20].map(object));
    for (list, place) in lists {
        let mut doc = make();
        let mut options = RunOptions::default();
        options.only = Some(list);
        let error = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap_err();
        assert_eq!(error.code, code::COLOR_PLAN, "{place}: {error}");
        assert_eq!(error.places, [place.as_str()], "{error}");
        if place == "obj 8 0" {
            assert!(error.message.contains("obj 9 0"), "{error}");
        }
        assert_eq!(saved(&doc), before, "{place}");
    }

    type Set = fn(&mut Plan);
    let fields: [(&str, Set); 8] = [
        ("colors", |plan| plan.colors = None),
        ("settings", |plan| plan.settings.overprint = true),
        ("black", |plan| {
            plan.black = Some(ifpdf_transform::BlackPaint {
                text: true,
                vector: true,
                threshold_l: 20.0,
                threshold_c: 10.0,
                sources: ifpdf_color::Profiles::builtin(),
            })
        }),
        ("annotations", |plan| {
            plan.annotations = Some(ifpdf_content::edit::annots::Annotations::gs(
                &ifpdf_content::edit::annots::GsKeys {
                    preserve: true,
                    printed: true,
                    ..Default::default()
                },
            ))
        }),
        ("flatten", |plan| {
            plan.flatten = Some(ifpdf_flatten::Flatten {
                ppi: 72,
                color: ifpdf_flatten::Color {
                    gray: profile("ifpdf-color/profiles/sGrey-v4.icc"),
                    rgb: profile("ifpdf-color/profiles/sRGB.icc"),
                    cmyk: profile(P),
                    target: ifpdf_flatten::Target::Cmyk,
                    bpc: false,
                    management: Default::default(),
                },
                annotations: ifpdf_flatten::Annotations::Keep,
                unavailable: Vec::new(),
                force: Vec::new(),
                max_channels: 32,
            })
        }),
        ("inks", |plan| {
            plan.inks = Some(ifpdf_transform::InksConvert::default())
        }),
        ("blend", |plan| {
            plan.colors.as_mut().unwrap().blend = Some(ifpdf_transform::Blend::Replace)
        }),
        ("output_intent", |plan| {
            plan.colors.as_mut().unwrap().output_intent =
                Some(ifpdf_transform::OutputIntentRule::Drop)
        }),
    ];
    for (field, set) in fields {
        let mut plan = plan();
        set(&mut plan);
        // The plan is asked before the list is: an empty one shows it.
        let mut options = RunOptions::default();
        options.only = Some(Selection::default());
        let mut doc = make();
        let error = run_with(&mut doc, &plan, &options, &Limits::default()).unwrap_err();
        assert_eq!(error.code, code::COLOR_PLAN);
        assert!(error.message.contains(field), "{error}");
        assert_eq!(saved(&doc), before, "{field}");
    }

    let mut doc = make();
    let report = ran(&mut doc, Selection::default());
    assert_eq!((report.report, report.items), (Default::default(), vec![]));
    assert_eq!(saved(&doc), before);
}

/// T9: the pages of an item, each once; what no page paints is no error. The form is on page 1 and
/// twice on page 3, stream 11 is part 0 of page 1 and part 1 of page 2.
#[test]
fn the_report_names_pages() {
    let resources = "/Resources << /XObject << /Fm 20 0 R >> /Font << /F 22 0 R >> >>";
    let appearance = "/Type /Annot /Subtype /Square /Rect [0 0 9 9] /AP << /N 23 0 R >>";
    let mut doc = open(
        &[
            &format!("/Contents [11 0 R 12 0 R] {resources}"),
            &format!("/Contents [13 0 R 11 0 R] {resources} /Annots [<< {appearance} /F 0 >>]"),
            &format!("/Contents 14 0 R {resources}"),
        ],
        &[
            (11, stream("", "1 0 0 rg 9 9 9 9 re f ")),
            (12, stream("", "/Fm Do ")),
            (13, stream("", "q Q ")),
            (
                14,
                stream(
                    "",
                    "/Fm Do q /Fm Do Q 1 0 0 RG 1 1 2 2 re B BT /F 9 Tf 3 Tr (a) Tj ET 5 5 1 1 re n f",
                ),
            ),
            (20, stream(FORM, "0 1 0 rg 1 1 2 2 re f")),
            (21, stream(FORM, "0 1 0 rg 1 1 2 2 re f")),
            (
                22,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            ),
            (23, stream(FORM, "0 0 1 rg 1 1 2 2 re f")),
        ],
    );
    let mut list = Selection::default();
    let mut expected = Vec::new();
    for (number, text, pages, painted) in [
        (11, "f", vec![1, 2], true),
        (14, "B", vec![3], true),
        (14, "(a) Tj", vec![3], true),
        (14, "f", vec![3], false),
        (20, "f", vec![1, 3], true),
        (21, "f", vec![], false),
        (23, "f", vec![], false),
    ] {
        // The first `f` of stream 14 is that of `Tf`.
        let at = span(&doc, number, text, usize::from((number, text) == (14, "f")));
        match text {
            "B" => list.add_side(at, Side::Stroke),
            _ => list.add_operator(at),
        }
        let target = Target::Operator {
            stream: id(number),
            offset: at.from.offset,
        };
        expected.push((target, pages, painted));
    }
    let report = ran(&mut doc, list);
    let found: Vec<_> = report
        .items
        .into_iter()
        .map(
            |Item {
                 target,
                 pages,
                 outcome,
                 ..
             }| (target, pages, outcome != Outcome::NotPainted),
        )
        .collect();
    assert_eq!(found, expected);
}

/// The refusal of the list with `memory` bytes, if there is one: `pdf.limit`.
fn beyond(doc: &[u8], only: &Selection, memory: usize) -> bool {
    let mut options = RunOptions::default();
    options.only = Some(only.clone());
    let mut limits = Limits::default();
    limits.memory = memory;
    let mut doc = Document::open(Bytes::from(doc.to_vec()), &OpenLimits::default()).unwrap();
    let error = run_with(&mut doc, &plan(), &options, &limits).err();
    assert!(error.iter().all(|e| e.code == code::LIMIT), "{error:?}");
    error.is_some()
}

/// The least `Limits::memory` with which the list goes through.
fn least_memory(doc: &Document, only: &Selection) -> usize {
    let bytes = saved(doc);
    let (mut low, mut high) = (0, 1 << 20);
    while high - low > 1 {
        let middle = (low + high) / 2;
        match beyond(&bytes, only, middle) {
            true => low = middle,
            false => high = middle,
        }
    }
    high
}

/// T11: what the run keeps for the list counts to `Limits::memory`. 100 items in a form that 10 and
/// 40 pages draw: each has its number of every page. A `sh` keeps nothing else by page, so that all
/// other growth, that of the pages themselves, is well below the bound.
#[test]
fn records_count_to_the_memory() {
    const ITEMS: usize = 100;
    let least = |pages: usize| {
        let page = "/Contents 90 0 R /Resources << /XObject << /Fm 91 0 R >> >>";
        let form = format!("{FORM} /Resources << /Shading << /A 92 0 R >> >>");
        let doc = open(
            &vec![page; pages],
            &[
                (90, stream("", "/Fm Do")),
                (91, stream(&form, &"/A sh ".repeat(ITEMS))),
                (92, axial(RGB)),
            ],
        );
        let mut list = Selection::default();
        for n in 0..ITEMS {
            list.add_operator(span(&doc, 91, "/A sh", n));
        }
        least_memory(&doc, &list)
    };
    let (few, many) = (least(10), least(40));
    assert!(
        many >= few + ITEMS * 30 * size_of::<usize>(),
        "{few} {many}"
    );
}

/// `object` with all that it refers to written out: two are alike where nothing in them differs.
fn written_out(doc: &Document, object: &Object, depth: usize) -> String {
    let inner = |object: &Object| written_out(doc, object, depth + 1);
    let dict = |dict: &ifpdf_model::Dict| {
        let keep = |key: &[u8]| !matches!(key, b"Parent" | b"Length" | b"CS");
        let entries = dict.iter().filter(|(key, _)| keep(key.as_bytes()));
        let entry = |(key, value): (&ifpdf_model::Name, &Object)| {
            format!(
                "{}: {}",
                String::from_utf8_lossy(key.as_bytes()),
                inner(value)
            )
        };
        let mut entries: Vec<String> = entries.map(entry).collect();
        entries.sort();
        format!("<<{}>>", entries.join(" "))
    };
    assert!(depth < 30, "a loop");
    match object {
        Object::Ref(id) => match doc.get(*id).unwrap().as_ref().map(|parsed| &parsed.body) {
            Some(Body::Object(object)) => inner(object),
            Some(Body::Stream(stream)) => {
                let value = doc.value(*id).unwrap().unwrap();
                let mut data = Vec::new();
                let mut work = ifpdf_model::filter::Work::new(1 << 20);
                doc.decode(value.stream().unwrap(), 1 << 20, &mut work, |chunk| {
                    data.extend_from_slice(chunk)
                })
                .unwrap();
                format!("{} {data:?}", dict(&stream.dict))
            }
            None => "null".into(),
        },
        Object::Dict(own) => dict(own),
        Object::Array(items) => {
            let items: Vec<String> = items.iter().map(inner).collect();
            format!("[{}]", items.join(" "))
        }
        other => format!("{other:?}"),
    }
}

/// The paints of a run, each with its colours, its clip, its matrices and its overprint.
struct Paints<'a>(&'a Document, Vec<String>);

impl Sink for Paints<'_> {
    fn enter(&mut self, _: &Scope<'_>) -> Flow {
        Flow::Continue
    }

    fn omitted(&mut self, _: Omitted) {}

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let (doc, state) = (self.0, paint.state);
        let color = |color: &Color<'_>| {
            let pattern = color.pattern.as_ref().map(|pattern| {
                let own = pattern.pattern.object().map(|own| written_out(doc, own, 0));
                format!("{own:?} {:?}", pattern.base)
            });
            format!("{:?} {:?} {pattern:?}", color.space, color.components)
        };
        let what = match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => format!(
                "path {path:?} {fill:?} {stroke} | {} | {} |",
                color(&state.fill),
                color(&state.stroke)
            ),
            PaintKind::Text { glyphs, .. } => {
                format!("text {} {}", glyphs.len(), color(&state.fill))
            }
            PaintKind::Image(image) => {
                let dict = match &image.dict {
                    Src::Inline(dict) => written_out(doc, dict, 0),
                    Src::Value(value) => written_out(doc, &Object::Ref(value.holder()), 0),
                };
                let stencil = image.masks.stencil.then(|| color(&state.fill));
                let data = image.inline_data();
                format!("image {dict} {:?} {data:?} {stencil:?}", image.space)
            }
            PaintKind::Shading { shading, space } => {
                let shading = match (shading.stream().is_some(), shading.object()) {
                    (false, Some(own)) => written_out(doc, own, 0),
                    _ => written_out(doc, &Object::Ref(shading.holder()), 0),
                };
                format!("shading {shading} {space:?}")
            }
        };
        let text = format!(
            "{what} {:?} {:?} {:?} {:?} {}",
            state.ctm, state.clip, state.overprint, state.intent, paint.visible
        );
        // A space names the place of its table in the file, which is another in each file.
        let mut parts = text.split("data: Slice(");
        let first = parts.next().unwrap().to_string();
        let text = parts.fold(first, |text, part| text + part.split_once(')').unwrap().1);
        self.1.push(text);
        Flow::Continue
    }
}

/// The paints of each page.
fn paints(doc: &Document) -> Vec<Vec<String>> {
    let interpreter = Interpreter::new(doc, Default::default()).unwrap().value;
    let page = |number| {
        let mut paints = Paints(doc, Vec::new());
        // A page beyond a limit gives no paints to compare.
        match interpreter.run(&doc.page(number)?.ok()?, &mut paints) {
            Ok(_) => Some(paints.1),
            Err(_) => Some(Vec::new()),
        }
    };
    (1..=doc.page_count())
        .map(|n| page(n).unwrap_or_default())
        .collect()
}

/// An item: an object, or the operator of a stream that begins at the `n`th text.
#[derive(Clone, Copy, Debug)]
enum At {
    Obj(u32),
    Op(u32, &'static str, usize),
}
use At::{Obj, Op};

impl At {
    fn target(self, doc: &Document) -> Target {
        match self {
            Obj(number) => Target::Object(id(number)),
            Op(number, text, n) => Target::Operator {
                stream: id(number),
                offset: span(doc, number, text, n).from.offset,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Want {
    Changed,
    Unchanged,
    NotPainted,
    Shared(At),
    Left(&'static str),
}
use Want::{Changed, Left, NotPainted, Shared, Unchanged};

/// A list on a document: what becomes of each item, and which paints change, by page and place.
struct Case<'a> {
    name: &'a str,
    make: &'a dyn Fn() -> Document,
    copy: bool,
    items: &'a [(At, Want)],
    changed: &'a [(usize, usize)],
    /// The same pages with nothing beside the items that hinders `run`; `make` where absent.
    like: Option<&'a dyn Fn() -> Document>,
}

impl Case<'_> {
    /// Runs the list. The changed paints are those that `run` gives, all others are as before; a
    /// second save and a saved file read again give the same.
    fn check(&self) -> (Document, RunReport) {
        self.check_with(&plan())
    }

    fn check_with(&self, plan: &Plan) -> (Document, RunReport) {
        let name = self.name;
        let mut doc = (self.make)();
        let before = paints(&doc);
        let bytes = saved(&doc);
        let mut options = RunOptions::default();
        options.copy_shared = self.copy;
        let mut list = Selection::default();
        for (at, _) in self.items {
            match *at {
                Obj(number) => list.add_object(id(number)),
                Op(number, text, n) => list.add_operator(span(&doc, number, text, n)),
            }
        }
        let wanted = self.items.iter().map(|(at, want)| {
            let want = match want {
                Shared(with) => format!("Shared({:?})", with.target(&doc)),
                Left(code) => format!("Left({code:?})"),
                want => format!("{want:?}"),
            };
            (at.target(&doc), want)
        });
        let wanted: BTreeMap<Target, String> = wanted.collect();
        options.only = Some(list);
        let report = run_with(&mut doc, plan, &options, &Limits::default())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let found = report.items.iter().map(|item| {
            let outcome = match &item.outcome {
                Outcome::Left { code, text } => {
                    assert!(!text.is_empty(), "{name}");
                    format!("Left({code:?})")
                }
                outcome => format!("{outcome:?}"),
            };
            (item.target, outcome)
        });
        let found: BTreeMap<Target, String> = found.collect();
        assert_eq!(found, wanted, "{name}: {:?}", report.items);
        let after = paints(&doc);
        let whole = (!self.changed.is_empty()).then(|| {
            let mut whole = self.like.map_or_else(self.make, |like| like());
            run(&mut whole, plan, &Limits::default())
                .unwrap_or_else(|error| panic!("{name}, run: {error}"));
            paints(&whole)
        });
        for (page, (before, after)) in before.iter().zip(&after).enumerate() {
            assert_eq!(before.len(), after.len(), "{name}, page {}", page + 1);
            for (n, (old, new)) in before.iter().zip(after).enumerate() {
                let place = format!("{name}, page {}, paint {n}", page + 1);
                match whole
                    .as_ref()
                    .filter(|_| self.changed.contains(&(page + 1, n)))
                {
                    Some(whole) => {
                        assert_eq!(new, &whole[page][n], "{place}");
                        assert_ne!(new, old, "{place}");
                    }
                    None => assert_eq!(new, old, "{place}"),
                }
            }
        }
        let out = saved(&doc);
        if self.changed.is_empty() {
            assert!(out == bytes, "{name}: the file is as it was");
        }
        let again = Document::open(Bytes::from(out), &OpenLimits::default()).unwrap();
        assert!(paints(&again) == after, "{name}: read again");
        (doc, report)
    }
}

/// An axial shading in RGB; `space` in its place.
fn axial(space: &str) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 99 0] /Function << /FunctionType 2 \
         /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>"
    )
}

const RGB: &str = "/DeviceRGB";
/// A triangle with a colour at each corner.
fn mesh() -> String {
    stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [0 99 0 99 0 1 0 1 0 1]",
        "\0AAzAA\0zAAzA\0AzAAz",
    )
}

/// T3: a chosen shading is converted for all who draw it, one written as a dictionary and one as a
/// stream; the space that another shading has too stays; masks and intents.
#[test]
fn shading_objects() {
    let plain = || {
        let resources = "/Resources << /Shading << /A 20 0 R /M 21 0 R /B 22 0 R /I 26 0 R >> \
                         /Pattern << /P 23 0 R /D 24 0 R >> >>";
        open(
            &[
                &format!("/Contents 10 0 R {resources}"),
                &format!("/Contents 11 0 R {resources}"),
            ],
            &[
                (
                    10,
                    stream(
                        "",
                        "/A sh /M sh /B sh /Pattern cs /P scn 1 1 5 5 re f /D scn 1 1 5 5 re f",
                    ),
                ),
                (11, stream("", "/A sh /M sh /B sh /I sh")),
                (20, axial("25 0 R")),
                (21, mesh()),
                (22, axial("25 0 R")),
                (23, "<< /PatternType 2 /Shading 20 0 R >>".into()),
                (24, format!("<< /PatternType 2 /Shading {} >>", axial(RGB))),
                (25, "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]".into()),
                (
                    26,
                    stream(
                        "/ShadingType 4 /ColorSpace [/Indexed /DeviceRGB 1 <FF00000000FF>] \
                         /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 99 0 99 0 \
                         1]",
                        "\0AA\0\0zA\0\0Az\0",
                    ),
                ),
            ],
        )
    };
    let case = Case {
        name: "in place",
        make: &plain,
        copy: false,
        items: &[
            (Obj(20), Changed),
            (Obj(21), Changed),
            (Obj(24), Changed),
            (Obj(26), Changed),
        ],
        changed: &[(1, 0), (1, 1), (1, 3), (1, 4), (2, 0), (2, 1), (2, 3)],
        like: None,
    };
    let (_, report) = case.check();
    assert_eq!(report.report.copies, 0);

    // A mask and two intents. The group of the mask draws 20 and 21, the page 21 and 22.
    let other = || {
        open(
            &[
                "/Contents 10 0 R /Resources << /Shading << /B 21 0 R /C 22 0 R >> /ExtGState << /G << \
               /SMask << /S /Luminosity /G 12 0 R >> >> >> >>",
            ],
            &[
                (
                    10,
                    stream(
                        "",
                        "/B sh q /Perceptual ri /C sh Q /AbsoluteColorimetric ri /C sh /G gs 0 0 9 9 re f",
                    ),
                ),
                (
                    12,
                    stream(
                        &format!(
                            "{FORM} /Group << /S /Transparency /CS /DeviceRGB >> /Resources << \
                             /Shading << /A 20 0 R /B 21 0 R >> >>"
                        ),
                        "/A sh /B sh",
                    ),
                ),
                (20, axial(RGB)),
                (21, axial(RGB)),
                (22, axial(RGB)),
            ],
        )
    };
    Case {
        name: "masks and intents",
        make: &other,
        copy: true,
        items: &[
            (Obj(20), Unchanged),
            (Obj(21), Left(code::CONTEXT)),
            (Obj(22), Left(code::CONTEXT)),
        ],
        changed: &[],
        like: None,
    }
    .check();
}

/// T4: a chosen `sh` is converted with its shading where all who have it are chosen; else it is
/// left, or with the flag takes a copy. Where all items stay the file is as it was (T2).
#[test]
fn shading_operators() {
    // Form 14 is called by no page, or is a pattern that no page has.
    let users = |more: &'static str, form: bool| {
        move || {
            let form = match form {
                true => stream(
                    &format!("{FORM} /Resources << /Shading << /X 20 0 R >> >>"),
                    "/X sh",
                ),
                false if more.is_empty() => "<< /PatternType 15 0 R /Shading 20 0 R >>".into(),
                false => "null".into(),
            };
            let pattern = match more.contains("scn") {
                true => "/Pattern << /P << /PatternType 2 /Shading 20 0 R >> >>",
                false => "",
            };
            open(
                &[&format!(
                    "/Contents 10 0 R /Resources << /Shading << /A 20 0 R /M 21 0 R >> {pattern} >>"
                )],
                &[
                    (10, stream("", &format!("/A sh {more}"))),
                    (14, form),
                    (15, "2".into()),
                    (20, axial(RGB)),
                    (21, mesh()),
                ],
            )
        }
    };
    let (one, two) = (Op(10, "/A sh", 0), Op(10, "/A sh", 1));
    let case = |name, make: &dyn Fn() -> Document, copy, items: &[(At, Want)], changed: &[_]| {
        let (doc, report) = Case {
            name,
            make,
            copy,
            items,
            changed,
            like: None,
        }
        .check();
        let copied = items.iter().any(|(_, want)| matches!(want, Changed)) && copy;
        assert_eq!(report.report.copies, usize::from(copied), "{name}");
        doc
    };
    case(
        "all chosen",
        &users("/A sh", false),
        false,
        &[(one, Changed), (two, Changed)],
        &[(1, 0), (1, 1)],
    );
    let path = "/Pattern cs /P scn 1 1 5 5 re f";
    let unnamed = [
        ("an unnamed sh", users("/A sh", false), two),
        ("a path in a pattern", users(path, false), Op(10, "f", 0)),
        ("a form no page calls", users("", true), Obj(14)),
        ("a pattern no page has", users("", false), Obj(14)),
    ];
    for (name, make, with) in &unnamed {
        case(name, make, false, &[(one, Shared(*with))], &[]);
        let doc = case(name, make, true, &[(one, Changed)], &[(1, 0)]);
        let text = written_out(&doc, &Object::Ref(id(10)), 0);
        assert_eq!(
            text.matches("67, 86, 48").count(),
            1,
            "{name}: /CV0 in {text}"
        );
    }
    let mesh = users("/M sh q /M sh Q", false);
    case(
        "a mesh",
        &mesh,
        true,
        &[(Op(10, "/M sh", 1), Changed)],
        &[(1, 2)],
    );

    // A shading written in the entry.
    let direct = || {
        open(
            &[&format!(
                "/Contents 10 0 R /Resources << /Shading << /A {} >> >>",
                axial(RGB)
            )],
            &[(10, stream("", "/A sh /A sh"))],
        )
    };
    case(
        "direct, all",
        &direct,
        false,
        &[(one, Changed), (two, Changed)],
        &[(1, 0), (1, 1)],
    );
    case("direct, one", &direct, false, &[(one, Shared(two))], &[]);
    case(
        "direct, a copy",
        &direct,
        true,
        &[(one, Changed)],
        &[(1, 0)],
    );

    // The names of a dictionary that stands in the stream itself are taken too.
    let names = "/Resources << /Shading << /A 20 0 R /CV0 20 0 R >> >>";
    let within = || {
        open(
            &["/Contents 10 0 R /Resources << /XObject << /Fm 14 0 R >> >>"],
            &[
                (10, stream("", "/Fm Do")),
                (14, stream(&format!("{FORM} {names}"), "/A sh /CV0 sh")),
                (20, axial(RGB)),
            ],
        )
    };
    case(
        "a name in a form",
        &within,
        true,
        &[(Op(14, "/A sh", 0), Changed)],
        &[(1, 0)],
    );
}

/// T4: one stream on two pages that give its name two shadings.
#[test]
fn shading_operators_that_find_two() {
    // Stream 10 finds 20 on page 1 and 21 on page 2; 11 and 12 find the second and the first.
    let make = || {
        open(
            &[
                "/Contents [10 0 R 12 0 R] /Resources << /Shading << /Sh0 20 0 R >> >>",
                "/Contents [10 0 R 11 0 R] /Resources << /Shading << /Sh0 21 0 R /CV0 22 0 R >> >>",
            ],
            &[
                (10, stream("", "/Sh0 sh ")),
                (11, stream("", "/Sh0 sh ")),
                (12, stream("", "/Sh0 sh ")),
                (20, axial(RGB)),
                (21, mesh()),
                (22, axial(RGB)),
            ],
        )
    };
    let (both, second, first) = (Op(10, "/Sh0", 0), Op(11, "/Sh0", 0), Op(12, "/Sh0", 0));
    let case = |name, copy, items: &[(At, Want)], changed: &[_]| {
        Case {
            name,
            make: &make,
            copy,
            items,
            changed,
            like: None,
        }
        .check()
    };
    let all = [(both, Changed), (second, Changed), (first, Changed)];
    let (_, report) = case("all", false, &all, &[(1, 0), (1, 1), (2, 0), (2, 1)]);
    assert_eq!((report.report.copies, report.report.operators), (0, 0));
    // The second shading has an unnamed user: with it stays the first, and who finds that alone.
    let linked = [(both, Shared(second)), (first, Shared(both))];
    case("linked", false, &linked, &[]);
    let (doc, report) = case("copies", true, &[(both, Changed)], &[(1, 0), (2, 0)]);
    assert_eq!((report.report.copies, report.report.operators), (2, 1));
    let text = written_out(&doc, &Object::Ref(id(10)), 0);
    assert!(
        text.contains(&format!("{:?}", b"/CV1 sh ".to_vec())),
        "{text}"
    );
}

/// T4: one shading under two intents.
#[test]
fn shading_operators_in_two_ways() {
    let page = |content: &'static str, second: u32| {
        move || {
            open(
                &[&format!(
                    "/Contents 10 0 R /Resources << /Shading << /A 20 0 R /B {second} 0 R >> /XObject \
                     << /Fm 12 0 R >> >>"
                )],
                &[
                    (10, stream("", content)),
                    (
                        12,
                        stream(
                            &format!("{FORM} /Resources << /Shading << /A 20 0 R >> >>"),
                            "/A sh",
                        ),
                    ),
                    (20, axial(RGB)),
                    (21, axial(RGB)),
                ],
            )
        }
    };
    let two = "q /Perceptual ri /A sh Q /AbsoluteColorimetric ri /B sh";
    let items = |want| [(Op(10, "/A sh", 0), want), (Op(10, "/B sh", 0), want)];
    let case = |name, make: &dyn Fn() -> Document, copy, items: &[_], changed: &[_]| {
        let like = page(two, 21);
        let like: Option<&dyn Fn() -> Document> = Some(&like);
        Case {
            name,
            make,
            copy,
            items,
            changed,
            like,
        }
        .check()
    };
    let make = page(two, 20);
    case("two ways", &make, false, &items(Left(code::CONTEXT)), &[]);
    let (_, report) = case(
        "two copies",
        &make,
        true,
        &items(Changed),
        &[(1, 0), (1, 1)],
    );
    assert_eq!(report.report.copies, 2);
    let form = page(
        "q /Perceptual ri /Fm Do Q /AbsoluteColorimetric ri /Fm Do",
        21,
    );
    for copy in [false, true] {
        let item = [(Op(12, "/A sh", 0), Left(code::CONTEXT))];
        case("one sh in two ways", &form, copy, &item, &[]);
    }
}

/// T5: a chosen inline image is written anew alone, and names its space itself.
#[test]
fn inline_images() {
    let image = |space: &str, data: &str| format!("BI /W 1 /H 1 /BPC 8 {space} ID {data} EI ");
    let content = [
        image("/CS /RGB", "zAA"),
        image("/CS /N", "AzA"),
        image("/CS /N", "AAz"),
        image("/CS [/I /RGB 1 <FF00000000FF>]", "\u{1}"),
        image("/CS /RGB /Mask [0 1 0 1 0 1]", "zAA"),
        image("/CS /RGB /W 3", "AB EI zAB"),
        image("/CS /RGB", "zzA"),
    ]
    .concat();
    // `/W 3` stands behind `/W 1`: the image with `EI` in its data.
    let content = content.replace(
        "/W 1 /H 1 /BPC 8 /CS /RGB /W 3",
        "/W 3 /H 1 /BPC 8 /CS /RGB",
    );
    let page = |key: bool| {
        let content = match key {
            true => content.clone(),
            false => content.replace(" /Mask [0 1 0 1 0 1]", ""),
        };
        move || {
            open(
                &[
                    "/Contents 10 0 R /Resources << /ColorSpace << /N [/CalRGB << /WhitePoint [0.9505 1 \
                   1.089] >>] >> >>",
                ],
                &[(10, stream("", &content))],
            )
        }
    };
    let (make, like) = (page(true), page(false));
    let (doc, _) = Case {
        name: "inline",
        make: &make,
        copy: false,
        items: &[
            (Op(10, "BI", 0), Changed),
            (Op(10, "BI", 1), Changed),
            (Op(10, "BI", 3), Changed),
            (Op(10, "BI", 4), Left(code::COLOR_KEY)),
            (Op(10, "BI", 5), Changed),
        ],
        changed: &[(1, 0), (1, 1), (1, 3), (1, 5)],
        like: Some(&like),
    }
    .check();
    let _ = doc;
}

/// Bytes as a stream.
fn hex(dict: &str, filter: &str, data: &[u8]) -> String {
    let data: String = data.iter().map(|byte| format!("{byte:02x}")).collect();
    stream(
        &format!("{dict} /Filter [/ASCIIHexDecode{filter}]"),
        &format!("{data}>"),
    )
}

/// T8: an item that cannot be converted is left, for its reason, and the rest of the list changes.
/// What `run` refuses in an unnamed paint is nothing to the list.
#[test]
fn left_beside_changed() {
    let tint = |space: &str, n: usize| {
        format!(
            "[/Separation /Gold {space} << /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>]",
            ["0"; 4][..n].join(" "),
            ["1"; 4][..n].join(" ")
        )
    };
    let spot = |space: String| axial(&space).replace("/C0 [1 0 0] /C1 [0 0 1]", "/C0 [0] /C1 [1]");
    // The other CMYK profile differs in a letter of its description.
    let mut other = profile(P).to_vec();
    let at = other.windows(3).position(|own| own == b"ISO").unwrap();
    other[at] = b'X';
    let icc = |data: &[u8]| hex("/N 4", "", data);
    let form = |more: &str, content: &str| {
        let own =
            "/Resources << /Shading << /A 20 0 R /B 21 0 R /S 23 0 R /T 24 0 R >> /ColorSpace <<";
        stream(
            &format!("{FORM} {own} {more} >> /Font << /F 16 0 R >> >>"),
            content,
        )
    };
    let unnamed = "BI /W 1 /H 1 /BPC 8 /CS /RGB /Mask [0 1 0 1 0 1] ID zAA EI /Gold cs 1 scn 1 1 2 2 \
                   re f /L sh ";
    let page = |group: &str, other_in: &str, rest: &str| {
        let (group, other_in) = (group.to_string(), other_in.to_string());
        let (other, unnamed) = (other.clone(), rest.to_string());
        move || {
            let content = format!(
                "/S sh /T sh /Fm Do /Fo Do /Fp Do /Fg Do /Gold cs 1 scn 1 1 3 3 re f 0 0 1 rg 1 1 \
                 4 4 re f {unnamed}"
            );
            open(
                &[&format!(
                    "/Contents 10 0 R /Resources << /Shading << /S 23 0 R /T 24 0 R /L 25 0 R >> \
                     /ColorSpace << /Gold {} >> /XObject << /Fm 12 0 R /Fo 13 0 R /Fp 14 0 R /Fg 15 0 \
                     R >> >>",
                    tint("/DeviceRGB", 3)
                )],
                &[
                    (10, stream("", &content)),
                    (12, form("", "/A sh")),
                    (13, form(&other_in, "/A sh /B sh")),
                    (14, form("/DefaultCMYK [/ICCBased 31 0 R]", "/A sh")),
                    (
                        15,
                        form("", "/B sh 1 0 0 rg 1 1 2 2 re f BT /F 9 Tf (a) Tj ET")
                            .replace("/BBox", &format!("{group} /BBox")),
                    ),
                    (
                        16,
                        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
                    ),
                    (20, axial(RGB)),
                    (21, axial(RGB)),
                    (23, spot(tint("/DeviceRGB", 3))),
                    (24, spot(tint("/DeviceCMYK", 4))),
                    (25, axial("[/Lab << /WhitePoint [0.9505 1 1.089] >>]")),
                    (30, icc(&other)),
                    (31, icc(&profile(P))),
                ],
            )
        }
    };
    let cie = "/Group << /S /Transparency /I true /CS [/ICCBased 30 0 R] >>";
    let make = page(cie, "/DefaultCMYK [/ICCBased 30 0 R]", unnamed);
    let (_, report) = Case {
        name: "refusals",
        make: &make,
        copy: true,
        items: &[
            (Op(10, "/S sh", 0), Left(code::SPOT_DEFINITION)),
            (Op(10, "/T sh", 0), Unchanged),
            (Op(12, "/A sh", 0), Changed),
            (Op(13, "/A sh", 0), Left(code::NOT_READY)),
            (Op(14, "/A sh", 0), Changed),
            (Op(15, "/B sh", 0), Left(code::GROUP_SPACE)),
            (Op(15, "f", 0), Left(code::GROUP_SPACE)),
            (Op(15, "(a)", 0), Left(code::GROUP_SPACE)),
            (Op(10, "f", 0), Left(code::SPOT_DEFINITION)),
            (Op(10, "f", 1), Changed),
        ],
        changed: &[(1, 2), (1, 5), (1, 10)],
        like: Some(&page("", "", "")),
    }
    .check();
    assert_eq!(report.report.warnings, [], "nothing of the unnamed paints");

    // One setting for a path that its group refuses and one on the page: no second colour.
    Case {
        name: "a refused paint beside a good one",
        make: &|| {
            open(
                &["/Contents 10 0 R /Resources << /XObject << /Fm 12 0 R >> >>"],
                &[
                    (10, stream("", "1 0 0 rg 1 1 2 2 re f /Fm Do")),
                    (12, stream(&format!("{FORM} {cie}"), "1 1 3 3 re f")),
                    (30, icc(&other)),
                ],
            )
        },
        copy: false,
        items: &[
            (Op(10, "f", 0), Shared(Op(12, "f", 0))),
            (Op(12, "f", 0), Left(code::GROUP_SPACE)),
        ],
        changed: &[],
        like: None,
    }
    .check();

    // Page 1 has an output intent of its own; the last stream of page 2 has an
    // item and ends inside a string.
    let pages = |intent: &str, end: &str| {
        let (intent, end, other) = (intent.to_string(), end.to_string(), other.clone());
        move || {
            open(
                &[
                    &format!("/Contents 10 0 R /Resources << /Shading << /A 20 0 R >> >> {intent}"),
                    "/Contents [12 0 R 11 0 R] /Resources << /Shading << /B 21 0 R >> >>",
                ],
                &[
                    (10, stream("", "/A sh")),
                    (
                        11,
                        stream("", &format!("BI /W 1 /H 1 /BPC 8 /CS /RGB ID zAA EI {end}")),
                    ),
                    (
                        12,
                        stream("", "/B sh BI /W 1 /H 1 /BPC 8 /CS /RGB ID AAz EI "),
                    ),
                    (20, axial(RGB)),
                    (21, axial(RGB)),
                    (30, icc(&other)),
                ],
            )
        }
    };
    let intent = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) \
                  /DestOutputProfile 30 0 R >>]";
    Case {
        name: "an intent and a torn stream",
        make: &pages(intent, "(torn"),
        copy: false,
        items: &[
            (Op(10, "/A sh", 0), Left(code::INTENT_MISMATCH)),
            (Op(11, "BI", 0), Left("pdf.unsupported")),
            (Op(12, "/B sh", 0), Changed),
            (Op(12, "BI", 0), Changed),
        ],
        changed: &[(2, 0), (2, 1)],
        like: Some(&pages("", "")),
    }
    .check();

    // A page names a form that does not read and that nothing draws. It hinders no edit, and its
    // bytes stay.
    let torn = stream("/Subtype /Form /BBox [-3e-05 0 9 9]", "");
    let pages = |rest: &[(&'static str, &'static str)]| {
        let (rest, torn) = (rest.to_vec(), torn.clone());
        move || {
            let page = |(parts, more): &(&str, &str)| {
                let names = format!("/Shading << /A 20 0 R >> /XObject << /Im 21 0 R {more} >>");
                format!("/Contents [10 0 R {parts}] /Resources << {names} >>")
            };
            let pages: Vec<String> = rest.iter().map(page).collect();
            let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
            let own = "/A sh /Im Do 1 0 0 rg 1 1 2 2 re f BI /W 1 /H 1 /BPC 8 /CS /RGB ID zAA EI ";
            open(
                &pages,
                &[
                    (10, stream("", own)),
                    (11, stream("", "1 1 3 3 re f")),
                    (12, stream("", "/Fm Do")),
                    (20, axial(RGB)),
                    (21, image("/DeviceRGB", "", "\u{1}\u{2}\u{3}")),
                    (22, torn.clone()),
                ],
            )
        }
    };
    let malformed = Left("pdf.malformed");
    let first = [(1, 0), (1, 1), (1, 2), (1, 3)];
    // Another page has the form and shares the stream. What it paints is known, as it runs: a path
    // in the colour of the item hinders it. Where the form is drawn, the page fails.
    let second = [(1, 0), (1, 1), (1, 3), (2, 0), (2, 1), (2, 3)];
    for (name, with, without, wanted, changed) in [
        (
            "an object that does not read",
            pages(&[("", "/Fm 22 0 R")]),
            pages(&[("", "")]),
            [Changed; 4],
            &first[..],
        ),
        (
            "another page names it",
            pages(&[("", ""), ("11 0 R", "/Fm 22 0 R")]),
            pages(&[("", ""), ("11 0 R", "")]),
            [Changed, Changed, Shared(Op(11, "f", 0)), Changed],
            &second,
        ),
        (
            "another page draws it",
            pages(&[("", ""), ("12 0 R", "/Fm 22 0 R")]),
            pages(&[("", ""), ("", "")]),
            [malformed; 4],
            &[],
        ),
    ] {
        let items = [Obj(21), Op(10, "/A sh", 0), Op(10, "f", 0), Op(10, "BI", 0)];
        let items: Vec<(At, Want)> = items.into_iter().zip(wanted).collect();
        let (doc, _) = Case {
            name,
            make: &with,
            copy: false,
            items: &items,
            changed,
            like: Some(&without),
        }
        .check();
        let (bytes, torn) = (saved(&doc), torn.as_bytes());
        assert!(bytes.windows(torn.len()).any(|own| own == torn), "{name}");
    }
}

/// T8: a page that fails takes with it the items that it reaches, and no others; a page that does
/// not open takes all.
#[test]
fn failed_pages() {
    let pages = |first: &str| {
        let first = first.to_string();
        move || {
            open(
                &[
                    "/Contents [10 0 R 11 0 R] /Resources << /Shading << /A 20 0 R /C 22 0 R >> /XObject << \
                     /Parent 12 0 R /Back 13 0 R >> >>",
                    "/Contents 14 0 R /Resources << /Shading << /B 21 0 R /C 22 0 R >> /XObject << /Fm 12 \
                     0 R >> >>",
                ],
                &[
                    (10, stream("", "/A sh ")),
                    (11, stream("", &first)),
                    (
                        12,
                        stream(
                            &format!("{FORM} /Resources << /Shading << /X 23 0 R >> >>"),
                            "/X sh",
                        ),
                    ),
                    (13, stream(&format!("{FORM} /Tree 2 0 R"), "")),
                    (14, stream("", "/B sh /C sh /Fm Do")),
                    (20, axial(RGB)),
                    (21, axial(RGB)),
                    (22, axial(RGB)),
                    (23, axial(RGB)),
                ],
            )
        }
    };
    let (failing, plain) = (pages(&"q ".repeat(100_001)), pages(""));
    Case {
        name: "a page that fails",
        make: &failing,
        copy: false,
        items: &[
            (Op(10, "/A sh", 0), Left("pdf.limit")),
            (Op(12, "/X sh", 0), Left("pdf.limit")),
            (Op(14, "/B sh", 0), Changed),
            (Op(14, "/C sh", 0), Shared(Obj(3))),
        ],
        changed: &[(2, 0)],
        like: Some(&plain),
    }
    .check();
    // The setting of the content stream serves a form that the page which fails does not draw.
    let shared = |first: &str| {
        let first = first.to_string();
        move || {
            open(
                &[
                    "/Contents [10 0 R 11 0 R] /Resources << /XObject << /Fm 12 0 R >> >>",
                    "/Contents 10 0 R /Resources << /XObject << /Fm 13 0 R >> >>",
                ],
                &[
                    (10, stream("", "1 0 0 rg /Fm Do ")),
                    (11, stream("", &first)),
                    (12, stream(FORM, "")),
                    (13, stream(FORM, "1 1 2 2 re f")),
                ],
            )
        }
    };
    for (first, want, changed) in [
        ("q ".repeat(100_001), Shared(Obj(3)), &[][..]),
        (String::new(), Changed, &[(2, 0)]),
    ] {
        Case {
            name: "a setting in a page that fails",
            make: &shared(&first),
            copy: false,
            items: &[(Op(13, "f", 0), want)],
            changed,
            like: None,
        }
        .check();
    }
    let closed = || {
        open(
            &[
                "/MediaBox /None",
                "/Contents 10 0 R /Resources << /Shading << /A 20 0 R >> >>",
            ],
            &[(10, stream("", "/A sh ")), (20, axial(RGB))],
        )
    };
    let error = closed().page(1).unwrap().unwrap_err();
    Case {
        name: "a page that does not open",
        make: &closed,
        copy: false,
        items: &[(Op(10, "/A sh", 0), Left(error.kind.code()))],
        changed: &[],
        like: None,
    }
    .check();
}

/// T8: a reader makes the appearances of fields anew where the file asks for it.
#[test]
fn appearances_to_be_made_anew() {
    let make = |anew: bool| {
        move || {
            let form = |own: u32| {
                stream(
                    &format!("{FORM} /Resources << /Shading << /A {own} 0 R >> >>"),
                    "/A sh",
                )
            };
            open(
                &[
                    "/Contents 10 0 R /Resources << /Shading << /A 20 0 R >> /XObject << /Fm 13 0 R >> >> \
                   /Annots [<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /F 4 /Rect [0 0 9 9] /AP << /N 12 0 \
                   R >> >> << /Type /Annot /Subtype /Widget /FT /Tx /T (a) /F 4 /Rect [0 0 9 9] /AP << /N 13 0 \
                   R >> >>]",
                ],
                &[
                    (
                        1,
                        format!(
                            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /NeedAppearances {anew} >> >>"
                        ),
                    ),
                    (10, stream("", "/A sh /Fm Do")),
                    (12, form(21)),
                    (13, form(22)),
                    (14, form(22)),
                    (20, axial(RGB)),
                    (21, axial(RGB)),
                    (22, axial(RGB)),
                ],
            )
        }
    };
    let (anew, plain) = (make(true), make(false));
    for (make, field) in [(&anew, Left(code::NOT_READY)), (&plain, Changed)] {
        let mut changed = vec![(1, 0)];
        if matches!(field, Changed) {
            changed.push((1, 2));
        }
        Case {
            name: "fields",
            make,
            copy: false,
            items: &[
                (Op(10, "/A sh", 0), Changed),
                (Op(12, "/A sh", 0), field),
                (Op(13, "/A sh", 0), Shared(Obj(14))),
                (Op(14, "/A sh", 0), NotPainted),
            ],
            changed: &changed,
            like: Some(&plain),
        }
        .check();
    }
}

/// T5: one inline image in a form that runs under two sets of `/DefaultRGB`, and one in a mask.
#[test]
fn inline_images_in_two_contexts() {
    let image = "BI /W 1 /H 1 /BPC 8 /CS /RGB ID zAA EI ";
    let make = || {
        let gamma = |gamma: &str| {
            format!(
                "/Resources << /ColorSpace << /DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] \
                 /Gamma [{gamma}] >>] >> /XObject << /Fm 12 0 R >> /ExtGState << /G << /SMask << /S \
                 /Luminosity /G 13 0 R >> >> >> >>"
            )
        };
        open(
            &[
                &format!("/Contents 10 0 R {}", gamma("1 1 1")),
                &format!("/Contents 10 0 R {}", gamma("2 2 2")),
            ],
            &[
                (10, stream("", &format!("/Fm Do /G gs {image}"))),
                (12, stream(FORM, image)),
                (
                    13,
                    stream(
                        &format!("{FORM} /Group << /S /Transparency /CS /DeviceRGB >>"),
                        image,
                    ),
                ),
            ],
        )
    };
    Case {
        name: "two contexts",
        make: &make,
        copy: true,
        items: &[
            (Op(12, "BI", 0), Left(code::CONTEXT)),
            (Op(13, "BI", 0), Unchanged),
        ],
        changed: &[],
        like: None,
    }
    .check();
}

/// T11: each kind of record counts: the finds of the chosen `sh`, the written bytes, what failed
/// pages reach, a name that is not there.
#[test]
fn records_of_each_kind_count_to_the_memory() {
    let list = |doc: &Document, number, text, count| {
        let mut list = Selection::default();
        for n in 0..count {
            list.add_operator(span(doc, number, text, n));
        }
        list
    };
    let row =
        |name: &str, make: &dyn Fn(usize) -> (Document, Selection), sizes: [usize; 2], grows| {
            let (few, many) = (make(sizes[0]), make(sizes[1]));
            let report = ran(&mut make(sizes[1]).0, many.1.clone());
            let changed = |item: &Item| item.outcome == Outcome::Changed;
            assert!(
                report.items.iter().all(changed),
                "{name}: {:?}",
                report.items
            );
            let least = least_memory(&few.0, &few.1);
            assert!(
                beyond(&saved(&many.0), &many.1, least + grows - 1),
                "{name}: {least}"
            );
        };
    // 50 operators in 12 dictionaries: each find has the dictionary, the shading and the context,
    // once without a context and once with one.
    row(
        "finds",
        &|pages| {
            let page = "/Contents 90 0 R /Resources << /Shading << /A 91 0 R >> >>";
            let rest = [(90, stream("", &"/A sh ".repeat(50))), (91, axial(RGB))];
            let doc = open(&vec![page; pages], &rest);
            let list = list(&doc, 90, "/A", 50);
            (doc, list)
        },
        [2, 12],
        50 * 10 * 2 * 40,
    );
    // The new text is kept as the result and as the edit.
    let noise = |length: usize| {
        let mut seed = 1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            char::from(b'0' + (seed >> 16) as u8 % 75)
        };
        (0..length).map(|_| next()).collect::<String>()
    };
    row(
        "inserted bytes",
        &|width| {
            let data = noise(3 * width);
            let content = format!("BI /W {width} /H 1 /BPC 8 /CS /RGB ID {data} EI");
            let doc = open(&["/Contents 90 0 R"], &[(90, stream("", &content))]);
            let list = list(&doc, 90, "BI", 1);
            (doc, list)
        },
        [1, 3000],
        2 * 3 * 3000,
    );
    row(
        "what failed pages reach",
        &|forms| {
            let names: String = (0..forms)
                .map(|n| format!("/F{n} {} 0 R ", 100 + n))
                .collect();
            let failing = format!("/Contents 91 0 R /Resources << /XObject << {names} >> >>");
            let mut rest: Vec<_> = (0..1000).map(|n| (100 + n, stream(FORM, ""))).collect();
            rest.push((90, stream("", "/A sh")));
            rest.push((91, stream("", &"[".repeat(5000))));
            rest.push((92, axial(RGB)));
            let page = "/Contents 90 0 R /Resources << /Shading << /A 92 0 R >> >>";
            let doc = open(&[page, &failing], &rest);
            let list = list(&doc, 90, "/A", 1);
            (doc, list)
        },
        [1, 1000],
        999 * 2 * size_of::<ObjId>(),
    );
    // A setting has its links and its resources, an item its settings.
    row(
        "settings",
        &|settings| {
            let own = "1 0 0 rg 1 1 2 2 re f ".to_string();
            let content = own + &"0 1 0 rg ".repeat(settings);
            let doc = open(&["/Contents 90 0 R"], &[(90, stream("", &content))]);
            let list = list(&doc, 90, "f", 1);
            (doc, list)
        },
        [1, 1000],
        999 * 400,
    );
    row(
        "items of a setting",
        &|items| {
            let content = format!("1 0 0 rg {}", "1 1 2 2 re f ".repeat(items));
            let doc = open(&["/Contents 90 0 R"], &[(90, stream("", &content))]);
            let list = list(&doc, 90, "f", items);
            (doc, list)
        },
        [1, 300],
        299 * 1_100,
    );
    // Each has its ways, its new dictionary, and its place among those that have the mask.
    row(
        "images",
        &|images| {
            let names: String = (0..images)
                .map(|n| format!("/I{n} {} 0 R ", 100 + n))
                .collect();
            let calls: String = (0..images).map(|n| format!("/I{n} Do ")).collect();
            let page = format!("/Contents 90 0 R /Resources << /XObject << {names} >> >>");
            let mask = image("/DeviceGray", "/Matte [0 0 0]", "z");
            let mut rest = vec![(90, stream("", &calls)), (91, mask)];
            let own = || image(RGB, "/SMask 91 0 R", "zAz");
            rest.extend((0..images as u32).map(|n| (100 + n, own())));
            let mut list = Selection::default();
            (0..images as u32).for_each(|n| list.add_object(id(100 + n)));
            (open(&[&page], &rest), list)
        },
        [1, 100],
        99 * 2_000,
    );
    row(
        "a name that is not there",
        &|length| {
            let name = "N".repeat(length);
            let rest = [
                (90, stream("", &format!("/A sh /{name} sh"))),
                (91, axial(RGB)),
            ];
            let page = "/Contents 90 0 R /Resources << /Shading << /A 91 0 R >> >>";
            let doc = open(&[page], &rest);
            let list = list(&doc, 90, "/A", 1);
            (doc, list)
        },
        [1, 30_000],
        29_999,
    );
}

/// A page of the content `content`, with the spaces, patterns, a Type 3 font and a form `form` that
/// the colour tests need.
fn colours(content: &str, form: &str) -> Document {
    let glyph = |own: &str| stream("", own);
    open(
        &[
            "/Contents 10 0 R /Resources << /ColorSpace << /I [/ICCBased 30 0 R] /L [/Lab << \
             /WhitePoint [0.9642 1 0.8249] /Range [-99 99 -99 99] >>] /P [/Pattern /DeviceRGB] >> \
             /XObject << /Fm 20 0 R /Im 26 0 R /Ir 31 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 20 0 R >> >> \
             /V << /OP true /op true /OPM 1 >> >> /Pattern << /U 21 0 R /W 22 0 R /R 28 0 R >> /Font << /T 23 0 \
             R /F 27 0 R >> >>",
        ],
        &[
            (10, stream("", content)),
            (
                20,
                stream(
                    &format!("{FORM} /Group << /S /Transparency /CS /DeviceRGB >>"),
                    form,
                ),
            ),
            (21, stream(&tiling(2), "1 1 2 2 re f")),
            (22, stream(&tiling(1), "0 1 0 rg 1 1 2 2 re f")),
            // An uncoloured cell and an image mask, known by the values behind the references.
            (
                28,
                stream(
                    &tiling(2).replace("/PaintType 2", "/PaintType 29 0 R"),
                    "1 1 2 2 re f",
                ),
            ),
            (29, "2".into()),
            (
                31,
                stream(
                    "/Subtype 32 0 R /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
                    "a",
                ),
            ),
            (32, "/Image".into()),
            (
                23,
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [.1 0 0 .1 0 0] \
                 /FirstChar 97 /LastChar 98 /Widths [9 9] /Encoding << /Differences [97 /a /b] >> \
                 /CharProcs << /a 24 0 R /b 25 0 R >> /Resources << >> >>"
                    .into(),
            ),
            (24, glyph("9 0 d0 1 1 5 5 re f")),
            (25, glyph("9 0 0 0 9 9 d1 1 1 5 5 re f")),
            (
                26,
                stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true \
                     /BitsPerComponent 1",
                    "a",
                ),
            ),
            (
                27,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            ),
            (
                30,
                hex("/N 3", "", &profile("ifpdf-color/profiles/sRGB.icc")),
            ),
        ],
    )
}

fn tiling(paint: u8) -> String {
    format!(
        "/Type /Pattern /PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 9 9] /XStep 99 \
         /YStep 99 /Resources << >>"
    )
}

/// A row of the colour tests: the name, the content of the page and of its form, the items, the
/// paints that change.
type Row<'a> = (&'a str, &'a str, &'a str, &'a [(At, Want)], &'a [usize]);

fn rows(copy: bool, rows: &[Row<'_>]) {
    for (name, content, form, items, changed) in rows {
        let changed: Vec<(usize, usize)> = changed.iter().map(|n| (1, *n)).collect();
        Case {
            name,
            make: &|| colours(content, form),
            copy,
            items,
            changed: &changed,
            like: None,
        }
        .check();
    }
}

/// T6: an operator that sets a colour is converted in place where all that it paints is chosen and
/// needs one colour; what it painted or led to beside them is as before.
#[test]
fn colours_in_place() {
    let shared = |text, n| Shared(Op(10, text, n));
    rows(
        false,
        &[
            (
                "operators",
                "1 0 0 rg 1 1 2 2 re f /I cs 1 0 0 sc 1 1 3 3 re f /L cs 50 20 20 sc 1 1 4 4 re f \
                 .5 g 1 1 5 5 re f",
                "",
                &[
                    (Op(10, "f", 0), Changed),
                    (Op(10, "f", 1), Changed),
                    (Op(10, "f", 2), Changed),
                ],
                &[0, 1, 2],
            ),
            (
                "an unnamed paint",
                "1 0 0 rg 1 1 2 2 re f 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), shared("f", 1))],
                &[],
            ),
            (
                "the next sc",
                "/I cs 1 0 0 sc 1 1 2 2 re f 0 1 0 sc 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), Changed)],
                &[0],
            ),
            (
                "the cs outside",
                "/I cs /Fm Do",
                "1 0 0 sc 1 1 2 2 re f 0 1 0 sc 1 1 3 3 re f",
                &[(Op(20, "f", 0), Shared(Op(20, "0 1 0 sc", 0)))],
                &[],
            ),
            (
                "painted in the form",
                "1 0 0 rg /Fm Do",
                "1 1 2 2 re f",
                &[(Op(20, "f", 0), Changed)],
                &[0],
            ),
            (
                "two settings",
                "1 0 0 rg 0 1 0 RG 1 1 2 2 re B 1 1 3 3 re f 1 1 4 4 re S",
                "",
                &[
                    (Op(10, "B", 0), shared("f", 0)),
                    (Op(10, "S", 0), shared("B", 0)),
                ],
                &[],
            ),
            (
                "glyphs",
                "1 0 0 rg BT /T 9 Tf (b) Tj (a) Tj ET",
                "",
                &[(Op(10, "(b)", 0), Changed), (Op(10, "(a)", 0), Changed)],
                &[0, 1, 2, 3],
            ),
            (
                "drawn and a mask",
                "/Fm Do /M gs 0 0 9 9 re f",
                "1 0 0 rg 1 1 2 2 re f",
                &[(Op(20, "f", 0), Left(code::CONTEXT))],
                &[],
            ),
            (
                "patterns",
                "/P cs 1 0 0 /U scn 1 1 5 5 re f /Pattern cs /W scn 1 1 5 5 re f",
                "",
                &[
                    (Op(10, "f", 0), Changed),
                    (Op(10, "f", 1), Left(code::NOT_READY)),
                ],
                &[0, 1],
            ),
            // Without a pattern nothing is painted (ISO 32000-2, 8.6.8, CS).
            (
                "the initial colour of a pattern space",
                "/P cs 1 1 2 2 re f",
                "",
                &[(Op(10, "f", 0), Unchanged)],
                &[],
            ),
            (
                "a pattern space without a name",
                "/P cs 1 0 0 scn 1 1 2 2 re f",
                "",
                &[(Op(10, "f", 0), Unchanged)],
                &[],
            ),
            (
                "a pattern that is not there",
                "/P cs 1 0 0 /Zz scn 1 1 2 2 re f",
                "",
                &[(Op(10, "f", 0), Unchanged)],
                &[],
            ),
            (
                "an image mask with its type behind a reference",
                "1 0 0 rg /Ir Do",
                "",
                &[(Op(10, "/Ir", 0), Changed)],
                &[0],
            ),
            (
                "two intents",
                "1 0 0 rg /Perceptual ri 1 1 2 2 re f /AbsoluteColorimetric ri 1 1 3 3 re f",
                "",
                &[
                    (Op(10, "f", 0), Left(code::CONTEXT)),
                    (Op(10, "f", 1), Left(code::CONTEXT)),
                ],
                &[],
            ),
        ],
    );
}

/// T6: one setting that ends in another part of `/Contents` on each page is one.
#[test]
fn a_setting_over_two_parts() {
    let make = || {
        open(
            &["/Contents [10 0 R 11 0 R]", "/Contents [10 0 R 12 0 R]"],
            &[
                (10, stream("", "1 0 0")),
                (11, stream("", " rg 1 1 2 2 re f")),
                (12, stream("", " rg 1 1 3 3 re f")),
            ],
        )
    };
    Case {
        name: "two parts",
        make: &make,
        copy: false,
        items: &[(Op(11, "f", 0), Shared(Op(12, "f", 0)))],
        changed: &[],
        like: None,
    }
    .check();
}

/// T6: a mask inside a glyph or an uncoloured cell takes its colour from the show or the path: that one
/// is painted in a mask and outside, with a colour of its own too. Beside it one without a mask.
#[test]
fn a_mask_in_the_colour_of_a_show() {
    let state = "/Resources << /ExtGState << /M << /SMask << /S /Luminosity /G 20 0 R >> >> >> >>";
    let masked = "/M gs 1 1 5 5 re f";
    let cell = tiling(2).replace("/Resources << >>", state);
    let content = "0 1 0 rg 1 1 2 2 re f 1 0 0 rg BT /T 9 Tf (a) Tj ET /P cs 1 0 0 /U scn 1 1 9 9 re f \
                   0 0 1 /U scn 1 1 8 8 re f";
    let make = || {
        open(
            &[
                "/Contents 10 0 R /Resources << /ColorSpace << /P [/Pattern /DeviceRGB] >> /Pattern << /U \
              21 0 R >> /Font << /T 23 0 R >> >>",
            ],
            &[
                (10, stream("", content)),
                (
                    20,
                    stream(
                        &format!("{FORM} /Group << /S /Transparency /CS /DeviceRGB >>"),
                        "1 1 4 4 re f",
                    ),
                ),
                (21, stream(&cell, masked)),
                (
                    23,
                    format!(
                        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [.1 0 0 .1 0 0] \
                         /FirstChar 97 /LastChar 97 /Widths [9] /Encoding << /Differences [97 /a] >> \
                         /CharProcs << /a 24 0 R >> {state} >>"
                    ),
                ),
                (24, stream("", "9 0 d0 /M gs 0 0 0 1 k 1 1 5 5 re f")),
            ],
        )
    };
    // `run` refuses a mask that takes the colour from outside.
    let alone = || colours("0 1 0 rg 1 1 2 2 re f", "");
    let masked = Left(code::CONTEXT);
    for copy in [false, true] {
        Case {
            name: "a mask inside",
            make: &make,
            copy,
            items: &[
                (Op(10, "(a) Tj", 0), masked),
                (Op(10, "f", 0), Changed),
                (Op(10, "f", 2), masked),
                (Op(10, "f", 3), masked),
                (Op(20, "f", 0), Unchanged),
            ],
            changed: &[(1, 0)],
            like: Some(&alone),
        }
        .check();
    }
}

/// T6: an index between two is that of the nearest entry, as 8.6.6.3 says; the half goes up.
#[test]
fn an_index_between_two() {
    let space =
        "/Resources << /ColorSpace << /X [/Indexed /DeviceRGB 2 <FF000000FF000000FF>] >> >>";
    let text = "/X cs 1 sc 1 1 2 2 re f 0.5 sc 1 1 3 3 re f 1.4 sc 1 1 4 4 re f";
    let mut doc = open(
        &[&format!("/Contents 10 0 R {space}")],
        &[(10, stream("", text))],
    );
    let mut list = Selection::default();
    for n in 0..3 {
        list.add_operator(span(&doc, 10, "f", n));
    }
    let report = ran(&mut doc, list);
    assert_eq!(report.items.len(), 3);
    assert!((report.items.iter()).all(|item| item.outcome == Outcome::Changed));
    let content = content(&doc, 10);
    let colours: Vec<&str> = content.split(" k").collect();
    let last = |text: &str| {
        let words: Vec<&str> = text.split_whitespace().rev().take(4).collect();
        words.join(" ")
    };
    assert_eq!(colours.len(), 4, "{content}");
    assert_eq!(last(colours[1]), last(colours[0]), "{content}");
    assert_eq!(last(colours[2]), last(colours[0]), "{content}");
}

/// T6: with `gray: KOnly` a grey over ICCBased is the Device grey of the same number, unless
/// `/DefaultGray` stands in the way.
#[test]
fn a_grey_that_is_kept() {
    let mut plan = plan();
    plan.colors.as_mut().unwrap().keep_black.gray = ifpdf_color::KeepGray::KOnly;
    let grey = || hex("/N 1", "", &profile("ifpdf-color/profiles/sGrey-v4.icc"));
    let page = |default: &str, grey: String| {
        let page = format!(
            "/Contents 10 0 R /Resources << /ColorSpace << /CS0 [/ICCBased 30 0 R] {default} >> >>"
        );
        let content = stream("", "/CS0 cs .5 sc 1 1 2 2 re f");
        open(&[&page], &[(10, content), (30, grey)])
    };
    let case = |default: &str, want, changed| {
        let case = Case {
            name: "kept grey",
            make: &|| page(default, grey()),
            copy: false,
            items: &[(Op(10, "f", 0), want)],
            changed,
            like: None,
        };
        case.check_with(&plan).0
    };
    let doc = case("", Changed, &[(1, 0)]);
    span(&doc, 10, "0.5 g", 0);
    let default = "/DefaultGray [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2 >>]";
    case(default, Left(code::NOT_READY), &[]);

    // A cell in a kept grey and one in DeviceCMYK: two new spaces in one dictionary.
    let cells = || {
        let spaces = "/P1 [/Pattern [/ICCBased 30 0 R]] /P2 [/Pattern /DeviceRGB]";
        let page = format!(
            "/Contents 10 0 R /Resources << /ColorSpace << {spaces} >> /Pattern << /T 31 0 R >> >>"
        );
        let paint = "/P1 cs .5 /T scn 1 1 2 2 re f /P2 cs 1 0 0 /T scn 1 1 3 3 re f";
        let cell = stream(&tiling(2), "1 1 4 4 re f");
        open(
            &[&page],
            &[(10, stream("", paint)), (30, grey()), (31, cell)],
        )
    };
    let case = Case {
        name: "two new spaces",
        make: &cells,
        copy: false,
        items: &[(Op(10, "f", 0), Changed), (Op(10, "f", 1), Changed)],
        // Each path, and what the cell draws in its colour.
        changed: &[(1, 0), (1, 1), (1, 2), (1, 3)],
        like: None,
    };
    case.check_with(&plan);
}

/// T6: with the flag an item whose setting serves others has a colour of its own, and what stands
/// behind it has the old one, its clip and its place.
#[test]
fn colours_of_their_own() {
    let left = Left(code::NOT_READY);
    rows(
        true,
        &[
            (
                "a path",
                "1 0 0 rg 1 1 2 2 re f 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), Changed)],
                &[0],
            ),
            (
                "a path that clips",
                "/I cs 1 0 0 sc 1 1 5 5 re W f 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), Changed)],
                &[0],
            ),
            (
                "in a cell",
                "/P cs 1 0 0 /U scn 1 1 5 5 re f",
                "",
                &[(Op(21, "f", 0), left)],
                &[],
            ),
            (
                "in a cell with its type behind a reference",
                "/P cs 1 0 0 /R scn 1 1 5 5 re f",
                "",
                &[(Op(28, "f", 0), left)],
                &[],
            ),
            // The old colour is written again without what stands between its parts.
            (
                "a setting with more in it",
                "9 8 +1 %a\n .250 %b\n 007 rg 1 1 5 5 re W f 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), Changed)],
                &[0],
            ),
            (
                "a space with more in it",
                "/#49 %a\n cs 9 1. %b\n -.0 +0 sc 1 1 5 5 re W f 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), Changed)],
                &[0],
            ),
            (
                "image masks",
                "1 0 0 rg /Im Do BI /IM true /W 1 /H 1 ID a EI 1 1 3 3 re f",
                "",
                &[(Op(10, "/Im", 0), Changed), (Op(10, "BI", 0), Changed)],
                &[0, 1],
            ),
            (
                "no name for the old colour",
                "1 0 0 rg /Fm Do",
                "1 1 2 2 re W f 1 1 3 3 re f",
                &[(Op(20, "f", 0), left)],
                &[],
            ),
            (
                "a width inside the path",
                "1 0 0 rg 1 1 2 2 re 20 w f 1 1 3 3 re S 1 1 4 4 re f",
                "",
                &[(Op(10, "f", 0), left)],
                &[],
            ),
            (
                "a colour inside the path",
                "1 1 2 2 re 0 0 1 rg f 1 1 3 3 re f",
                "",
                &[(Op(10, "f", 0), left)],
                &[],
            ),
        ],
    );
    // `run` refuses one setting for two intents.
    let paths = |own: &str| {
        let second = "/AbsoluteColorimetric ri 1 1 3 3 re f";
        colours(
            &format!("1 0 0 rg /Perceptual ri 1 1 2 2 re f {own} {second}"),
            "",
        )
    };
    Case {
        name: "two intents",
        make: &|| paths(""),
        copy: true,
        items: &[(Op(10, "f", 0), Changed), (Op(10, "f", 1), Changed)],
        changed: &[(1, 0), (1, 1)],
        like: Some(&|| paths("1 0 0 rg")),
    }
    .check();

    // The initial colour is DeviceGray, also under `/DefaultGray`, and no model converts that.
    let grey = "/Contents 10 0 R /Resources << /ColorSpace << /DefaultGray [/CalGray << \
                /WhitePoint [0.9505 1 1.089] /Gamma 2 >>] >> >>";
    Case {
        name: "the initial colour",
        make: &|| open(&[grey], &[(10, stream("", "1 1 2 2 re f"))]),
        copy: true,
        items: &[(Op(10, "f", 0), Unchanged)],
        changed: &[],
        like: None,
    }
    .check();

    // The interpreter does not show that `Q` brings the text matrix back: no `q` in the bytes.
    let shows = "BT /F 9 Tf 1 0 0 rg (a) Tj (b) Tj (c) Tj 0 -9 Td (d) Tj ET";
    let (doc, _) = Case {
        name: "shows",
        make: &|| colours(shows, ""),
        copy: true,
        items: &[(Op(10, "(b)", 0), Changed)],
        changed: &[(1, 1)],
        like: None,
    }
    .check();
    let bytes = content(&doc, 10);
    assert!(!bytes.contains('q'), "{bytes}");

    // A part of two pages that ends inside a path; painted in the next part, named on one page.
    Case {
        name: "a path over two parts",
        make: &|| {
            open(
                &["/Contents [10 0 R 11 0 R]", "/Contents [10 0 R 12 0 R]"],
                &[
                    (10, stream("", "1 0 0 rg 1 1 2 2 re")),
                    (11, stream("", " f")),
                    (12, stream("", " f")),
                ],
            )
        },
        copy: true,
        items: &[(Op(11, "f", 0), left)],
        changed: &[],
        like: None,
    }
    .check();
}

/// T6: of a path that fills and strokes one side is named, the other keeps its colour.
#[test]
fn one_side_of_a_path() {
    let make = || {
        colours(
            "1 0 0 rg 0 1 0 RG 1 1 2 2 re B 1 1 3 3 re f 1 1 3 3 re S",
            "",
        )
    };
    let (mut doc, mut whole) = (make(), make());
    let before = paints(&doc);
    let mut options = RunOptions::default();
    options.copy_shared = true;
    let mut list = Selection::default();
    list.add_side(span(&doc, 10, "B", 0), Side::Fill);
    options.only = Some(list);
    let report = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap();
    assert_eq!(report.items[0].outcome, Outcome::Changed);
    run(&mut whole, &plan(), &Limits::default()).unwrap();
    let (after, whole) = (paints(&doc), paints(&whole));
    let parts = |paints: &[Vec<String>]| {
        let parts: Vec<String> = paints[0][0].split('|').map(String::from).collect();
        parts
    };
    let (old, new, all) = (parts(&before), parts(&after), parts(&whole));
    assert_eq!((&new[1], &new[2]), (&all[1], &old[2]));
    assert_ne!(new[1], old[1]);
    assert_eq!(after[0][1..], before[0][1..]);
}

/// T6: a colour that paints all plates still does under overprint mode 1, or it is said that it
/// does not (ISO 32000-2, 8.6.7).
#[test]
fn colours_under_overprint() {
    let own = "0 1 0 0 k 1 1 9 9 re f /V gs 1 1 1 rg 1 1 5 5 re f";
    for (name, content, copy) in [
        ("in place", own.to_string(), false),
        ("of its own", format!("{own} 1 1 6 6 re f"), true),
    ] {
        for overprint in [Overprint::Visible, Overprint::Gs] {
            let mut plan = plan();
            plan.colors.as_mut().unwrap().overprint = overprint;
            let (_, report) = Case {
                name,
                make: &|| colours(&content, ""),
                copy,
                items: &[(Op(10, "f", 1), Changed)],
                changed: &[(1, 1)],
                like: None,
            }
            .check_with(&plan);
            let codes: Vec<&str> = (report.report.warnings.iter())
                .map(|own| own.code.as_str())
                .collect();
            let wanted: &[&str] = match overprint {
                Overprint::Gs => &[code::OPM_ZERO],
                _ => &[],
            };
            assert_eq!(codes, wanted, "{name}");
        }
    }
}

/// An image of one sample of 8 bits for each component.
fn image(space: &str, more: &str, data: &str) -> String {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
             {space} {more}"
        ),
        data,
    )
}

/// T7: a chosen image is converted for all that draw it; its space is its own then; a mask stays as
/// the images that have it need it.
#[test]
fn image_objects() {
    let page = |content: u32| {
        format!(
            "/Contents {content} 0 R /Resources << /XObject << /A 20 0 R /B 21 0 R /C 22 0 R /D 23 0 R \
             /E 24 0 R /F 26 0 R /G 27 0 R /H 29 0 R >> >>"
        )
    };
    let grey = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2 >>]";
    // `run` writes an array of two images once, the list one in the image.
    let indexed = "[/Indexed /DeviceRGB 1 <FF00000000FF>]";
    // Mask 25 is of image 24, which is drawn, and of 28, which no page draws.
    let over = |space: &str| {
        open(
            &[&page(10), &page(11)],
            &[
                (
                    10,
                    stream("", "/A Do /B Do /C Do /D Do /E Do /F Do /G Do /H Do"),
                ),
                (11, stream("", "/A Do /E Do")),
                // Drawn with its type in an object of its own, as any value may be.
                (
                    20,
                    image(RGB, "", "zAz").replace("/Subtype /Image", "/Subtype 32 0 R"),
                ),
                (21, image(space, "", "\u{1}")),
                (22, image("30 0 R", "", "\u{1}")),
                (
                    23,
                    stream(
                        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true",
                        "a",
                    ),
                ),
                (24, image(RGB, "/SMask 25 0 R", "zAz")),
                (25, image("/DeviceGray", "/Matte [0 0 0]", "z")),
                (26, image(RGB, "/SMask 27 0 R", "zAz")),
                (27, image(grey, "", "z")),
                (
                    28,
                    image(RGB, "/SMask 25 0 R", "AzA")
                        .replace("/Subtype /Image", "/Subtype 32 0 R"),
                ),
                (29, image(RGB, "/SMask 31 0 R", "zAz")),
                (30, indexed.into()),
                (31, image("/DeviceGray", "", "A")),
                (32, "/Image".into()),
                // Not drawn, and known by the values behind the references.
                (
                    33,
                    image(RGB, "", "zAz").replace("/Subtype /Image", "/Subtype 32 0 R"),
                ),
                (
                    34,
                    format!("<< /PatternType 35 0 R /Shading {} >>", axial(RGB)),
                ),
                (35, "2".into()),
            ],
        )
    };
    let all = [
        (Obj(20), Changed),
        (Obj(21), Changed),
        (Obj(23), Unchanged),
        (Obj(24), Shared(Obj(28))),
        (Obj(27), Shared(Obj(26))),
        (Obj(31), Unchanged),
        (Obj(33), NotPainted),
        (Obj(34), NotPainted),
    ];
    let (_, report) = Case {
        name: "images",
        make: &|| over("30 0 R"),
        copy: true,
        items: &all,
        changed: &[(1, 0), (1, 1), (2, 0)],
        like: Some(&|| over(indexed)),
    }
    .check();
    let pages: Vec<&[usize]> = report.items.iter().map(|item| &item.pages[..]).collect();
    assert_eq!(
        pages,
        [&[1, 2][..], &[1], &[1], &[1, 2], &[1], &[1], &[], &[]]
    );

    // Both images of the mask are named and drawn: the mask is written with them.
    let both = || {
        open(
            &["/Contents 10 0 R /Resources << /XObject << /A 24 0 R /B 28 0 R >> >>"],
            &[
                (10, stream("", "/A Do /B Do")),
                (24, image(RGB, "/SMask 25 0 R", "zAz")),
                (25, image("/DeviceGray", "/Matte [0 0 0]", "z")),
                (28, image(RGB, "/SMask 25 0 R", "AzA")),
            ],
        )
    };
    Case {
        name: "one mask",
        make: &both,
        copy: false,
        items: &[(Obj(24), Changed), (Obj(28), Changed)],
        changed: &[(1, 0), (1, 1)],
        like: None,
    }
    .check();

    // One image in two ways.
    let ways = || {
        open(
            &["/Contents 10 0 R /Resources << /XObject << /A 20 0 R >> >>"],
            &[
                (
                    10,
                    stream("", "/Perceptual ri /A Do /AbsoluteColorimetric ri /A Do"),
                ),
                (20, image(RGB, "", "zAz")),
            ],
        )
    };
    Case {
        name: "two ways",
        make: &ways,
        copy: true,
        items: &[(Obj(20), Left(code::CONTEXT))],
        changed: &[],
        like: None,
    }
    .check();
}

/// One object is both `/ColorSpace` and `/Shading` of the resources: a new space and a new shading
/// get two names in it.
#[test]
fn one_dictionary_of_spaces_and_shadings() {
    let make = || {
        open(
            &[
                "/Contents 10 0 R /Resources << /ColorSpace 12 0 R /Shading 12 0 R \
               /Pattern << /P 13 0 R >> >>",
            ],
            &[
                (
                    10,
                    stream(
                        "",
                        "/C cs 1 0 0 /P scn 1 1 9 9 re f 20 1 9 9 re f /A sh q 0 0 9 9 re W n /A sh Q",
                    ),
                ),
                (
                    12,
                    format!("<< /C [/Pattern /DeviceRGB] /A {} >>", axial(RGB)),
                ),
                (
                    13,
                    stream(
                        "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 5 \
                         /YStep 5 /Resources << >>",
                        "0 0 2 2 re f",
                    ),
                ),
            ],
        )
    };
    Case {
        name: "one dictionary",
        make: &make,
        copy: true,
        items: &[(Op(10, "f", 0), Changed), (Op(10, "/A sh", 0), Changed)],
        // Each fill is followed by the paint of its cell.
        changed: &[(1, 0), (1, 1), (1, 4)],
        like: None,
    }
    .check();
}
