//! The census (`census`) against a full run (`run`). The sink collects a set of tuples of drawing
//! events: the context (the root `page` or `annotation`, inside a soft mask group `smask`), the
//! kind of drawing, `visible`, 'inside a Type 3 glyph shown in `Tr 3`/`Tr 7`', the colours by R5
//! (the family with `/N` for ICCBased and for the Indexed and Pattern base, the Separation and
//! DeviceN names), the image and font object. The `census` and `run` sets are equal; `census`
//! without a sink gives the colourants of `inks`, and the features, warnings and repairs as sets
//! lie between `inks` and `run` (R2).
mod common;

use std::collections::BTreeSet;

use common::cases;
use common::{Page, form, open, sep, stream};
use ifpdf_content::{
    Color, ColorSpace, Flow, Interpreter, NoSink, Options, Outcome, Paint, PaintKind, Scope, Sink,
    Src,
};
use ifpdf_model::{Name, Value};

/// An event tuple: the context, the kind, `visible`, inside a hidden glyph, the colours by R5, the
/// image, the font.
type Tuple = (
    &'static str,
    String,
    bool,
    bool,
    Vec<String>,
    Option<String>,
    Option<String>,
);

/// An entry of the sink region stack.
#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Annotation,
    Mask,
    HiddenGlyph,
    Other,
}

#[derive(Default)]
struct Set {
    stack: Vec<Tag>,
    seen: BTreeSet<Tuple>,
}

fn name(name: &Name) -> String {
    String::from_utf8_lossy(name.as_bytes()).into_owned()
}

/// A family by R5 with `/N` and the profile object, the base and the names.
fn family(space: &ColorSpace) -> String {
    match space {
        ColorSpace::Indexed { base, .. } => format!("Indexed/{}", family(base)),
        ColorSpace::IccBased { n, profile, .. } => match profile {
            Src::Value(value) => format!("ICCBased {n} {:?}", value.id()),
            Src::Inline(_) => format!("ICCBased {n}"),
        },
        ColorSpace::Pattern { base } => {
            format!("Pattern/{}", base.as_deref().map_or("-".into(), family))
        }
        ColorSpace::Separation { name: n, .. } => format!("Separation {}", name(n)),
        ColorSpace::DeviceN { names, .. } => format!(
            "DeviceN [{}]",
            names.iter().map(name).collect::<Vec<_>>().join(" ")
        ),
        other => other.family().to_string(),
    }
}

/// The fill or stroke colour by R5: a shading is its space, an uncoloured tiling pattern is the
/// base, a coloured tiling pattern is nothing.
fn color(color: &Color<'_>) -> Option<String> {
    match &color.pattern {
        Some(pattern) => match &pattern.shading {
            Some((space, _)) => Some(format!("shading {}", family(space))),
            None if pattern.uncolored => Some(family(&color.space)),
            None => None,
        },
        None => Some(family(&color.space)),
    }
}

fn value(value: &Value) -> String {
    format!("{:?}/{:?}", value.id(), value.holder())
}

impl Sink for Set {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.stack.push(match scope {
            Scope::Annotation { .. } => Tag::Annotation,
            Scope::SoftMask { .. } => Tag::Mask,
            Scope::Glyph { render: 3 | 7, .. } => Tag::HiddenGlyph,
            _ => Tag::Other,
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.stack.pop();
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let context = if self.stack.contains(&Tag::Mask) {
            "smask"
        } else if self.stack.contains(&Tag::Annotation) {
            "annotation"
        } else {
            "page"
        };
        let hidden = self.stack.contains(&Tag::HiddenGlyph);
        let state = paint.state;
        let mut colors = Vec::new();
        let mut image = None;
        let mut font_of = None;
        let kind = match &paint.kind {
            PaintKind::Path {
                fill, stroke, clip, ..
            } => {
                if fill.is_some() {
                    colors.extend(color(&state.fill));
                }
                if *stroke {
                    colors.extend(color(&state.stroke).map(|c| format!("stroke {c}")));
                }
                format!("path {} {} {}", fill.is_some(), stroke, clip.is_some())
            }
            PaintKind::Text { font, .. } => {
                let render = state.text.render;
                if font.type3.is_none() {
                    if matches!(render, 0 | 2 | 4 | 6) {
                        colors.extend(color(&state.fill));
                    }
                    if matches!(render, 1 | 2 | 5 | 6) {
                        colors.extend(color(&state.stroke).map(|c| format!("stroke {c}")));
                    }
                }
                font_of = Some(value(&font.value));
                format!("text {render} {}", font.type3.is_some())
            }
            PaintKind::Image(img) => {
                if img.masks.stencil {
                    colors.extend(color(&state.fill));
                } else if let Some(space) = &img.space {
                    colors.push(family(space));
                }
                image = Some(match &img.dict {
                    Src::Value(found) => value(found),
                    Src::Inline(_) => "inline".to_string(),
                });
                format!("image {}", img.masks.stencil)
            }
            PaintKind::Shading { space, .. } => {
                colors.push(family(space));
                "shading".to_string()
            }
        };
        self.seen
            .insert((context, kind, paint.visible, hidden, colors, image, font_of));
        Flow::Continue
    }
}

/// Warnings without the numbers of the summary entries: '(more such cases: N)' is cut off, the
/// summary entries beyond `Limits::warnings` do not count (R2).
fn notes(outcome: &Outcome) -> BTreeSet<(&'static str, String)> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|warning| !warning.text.contains("distinct warnings of the run"))
        .map(|warning| {
            let text = match warning.text.find(" (more such cases: ") {
                Some(at) => warning.text[..at].to_string(),
                None => warning.text.clone(),
            };
            (warning.code, text)
        })
        .collect()
}

/// The differences of the census from `run` and `inks` on all pages of the file; `Ok(false)`: `run`
/// refused, no comparison.
fn compare(bytes: &[u8]) -> Result<bool, String> {
    let doc = open(bytes);
    let Ok(read) = Interpreter::new(&doc, Options::default()) else {
        return Ok(false);
    };
    let it = read.value;
    let mut compared = false;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let mut full = Set::default();
        let Ok(run) = it.run(&page, &mut full) else {
            continue;
        };
        let mut census = Set::default();
        let counted = it
            .census(&page, &mut census)
            .map_err(|error| format!("page {number}: census refused: {error}"))?;
        if full.seen != census.seen {
            let lost: Vec<_> = full.seen.difference(&census.seen).collect();
            let extra: Vec<_> = census.seen.difference(&full.seen).collect();
            return Err(format!(
                "page {number}: the sets differ; not in census: {lost:?}; extra: {extra:?}"
            ));
        }
        let bare = it
            .census(&page, &mut NoSink)
            .map_err(|error| format!("стр. {number}: census без приёмника: {error}"))?;
        let inks = it
            .inks(&page)
            .map_err(|error| format!("page {number}: inks refused: {error}"))?;
        if bare.inks != inks.inks || counted.inks != inks.inks {
            return Err(format!("page {number}: census inks ≠ inks"));
        }
        if !(inks.features.is_subset(&bare.features) && bare.features.is_subset(&run.features)) {
            return Err(format!(
                "page {number}: the features are not between inks and run"
            ));
        }
        let (a, b, c) = (notes(&inks), notes(&bare), notes(&run));
        if !(a.is_subset(&b) && b.is_subset(&c)) {
            return Err(format!(
                "page {number}: the warnings are not between inks and run: inks − census {:?}; census − run {:?}",
                a.difference(&b).collect::<Vec<_>>(),
                b.difference(&c).collect::<Vec<_>>()
            ));
        }
        compared = true;
    }
    Ok(compared)
}

fn check(name: &str, bytes: &[u8]) {
    match compare(bytes) {
        Ok(compared) => assert!(compared, "{name}: there was no comparison"),
        Err(problem) => panic!("{name}: {problem}"),
    }
}

/// The set of `run` events of the first page.
fn run_set(bytes: &[u8]) -> BTreeSet<Tuple> {
    let doc = open(bytes);
    let it = Interpreter::new(&doc, Options::default())
        .expect("layers")
        .value;
    let page = doc.page(1).expect("page").expect("page");
    let mut set = Set::default();
    it.run(&page, &mut set).expect("run");
    set.seen
}

/// Form F (object 10) with its own empty resources: draws with the inherited colour.
fn inheriting() -> Vec<u8> {
    form(b"0 0 10 10 re f", Some(b"<<>>"), b"")
}

/// A Type 3 font (object 14) with the glyph `a` (object 15, code 97) and the resources `resources`.
fn type3(resources: &[u8], glyph: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 15 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources ".to_vec();
    font.extend_from_slice(resources);
    font.extend_from_slice(b">>");
    vec![(14, font), (15, stream(b"", glyph))]
}

/// A printed annotation (object 7) with an appearance, object 11.
const ANNOT: &[u8] = b" /Annots [7 0 R]";
const ANNOT_OBJ: &[u8] =
    b"<</Type /Annot /Subtype /Square /Rect [100 0 150 50] /F 4 /AP <</N 11 0 R>>>>";

//
//
fn k_cases() -> Vec<(&'static str, Vec<u8>)> {
    let icc = |n: u32| stream(format!("/N {n}").as_bytes(), b"x");
    let mask_gs = b"/ExtGState <</GS <</SMask <</S /Luminosity /G 12 0 R>>>>>>";
    let mask_group = form(
        b"0 0 1 rg 0 0 5 5 re f",
        Some(b"<<>>"),
        b" /Group <</S /Transparency /CS /DeviceRGB>>",
    );
    let uncolored = stream(
        b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 5 5 re f",
    );
    vec![
        (
            "K1 Indexed над RGB и CMYK",
            Page::new(
                b"/I0 cs 0 sc /F Do /I1 cs 0 sc /F Do",
                b"<</ColorSpace <</I0 [/Indexed /DeviceRGB 0 <000000>] /I1 [/Indexed /DeviceCMYK 0 <00000000>]>> /XObject <</F 10 0 R>>>>",
            )
            .obj(10, &inheriting())
            .bytes(),
        ),
        (
            "K2 форма на странице и в виде аннотации",
            Page::new(b"/F Do", b"<</XObject <</F 10 0 R>>>>")
                .page_extra(ANNOT)
                .obj(10, &form(b"0 0 1 rg 0 0 10 10 re f", Some(b"<<>>"), b""))
                .obj(7, ANNOT_OBJ)
                .obj(
                    11,
                    &form(b"/F Do", Some(b"<</XObject <</F 10 0 R>>>>"), b""),
                )
                .bytes(),
        ),
        (
            "K3 ICCBased 3 и 4",
            Page::new(
                b"/C3 cs 0 0 0 sc /F Do /C4 cs 0 0 0 0 sc /F Do",
                b"<</ColorSpace <</C3 [/ICCBased 20 0 R] /C4 [/ICCBased 21 0 R]>> /XObject <</F 10 0 R>>>>",
            )
            .obj(10, &inheriting())
            .obj(20, &icc(3))
            .obj(21, &icc(4))
            .bytes(),
        ),
        (
            "K7 two ICCBased of 4 components",
            Page::new(
                b"/C4 cs 0 0 0 0 sc /F Do /C5 cs 0 0 0 0 sc /F Do",
                b"<</ColorSpace <</C4 [/ICCBased 20 0 R] /C5 [/ICCBased 21 0 R]>> /XObject <</F 10 0 R>>>>",
            )
            .obj(10, &inheriting())
            .obj(20, &icc(4))
            .obj(21, &icc(4))
            .bytes(),
        ),
        (
            "K4 глиф d0 в Tr 3",
            Page::new(
                b"0 g BT /T3 12 Tf 3 Tr 10 10 Td (a) Tj ET",
                b"<</Font <</T3 14 0 R>>>>",
            )
            .objs(&type3(b"<<>>", b"10 0 d0 1 0 0 rg 0 0 10 10 re f"))
            .bytes(),
        ),
        (
            "K5 Separation A и B",
            Page::new(
                b"/A cs 1 sc /F Do /B cs 1 sc /F Do",
                &[
                    b"<</ColorSpace <</A ".as_slice(),
                    &sep("SpotA", "0 1 0 0"),
                    b" /B ",
                    &sep("SpotB", "1 0 0 0"),
                    b">> /XObject <</F 10 0 R>>>>",
                ]
                .concat(),
            )
            .obj(10, &inheriting())
            .bytes(),
        ),
        (
            "K6 форма из глифа в Tr 3, затем со страницы",
            Page::new(
                b"BT /T3 1 Tf 3 Tr (a) Tj ET /F Do",
                b"<</Font <</T3 14 0 R>> /XObject <</F 10 0 R>>>>",
            )
            .objs(&type3(b"<</XObject <</F 10 0 R>>>>", b"10 0 d0 /F Do"))
            .obj(10, &form(b"0 0 1 rg 0 0 10 10 re f", Some(b"<<>>"), b""))
            .bytes(),
        ),
        (
            "обводка формы под Separation A и B",
            Page::new(
                b"/A CS 1 SC /F Do /B CS 1 SC /F Do",
                &[
                    b"<</ColorSpace <</A ".as_slice(),
                    &sep("SpotA", "0 1 0 0"),
                    b" /B ",
                    &sep("SpotB", "1 0 0 0"),
                    b">> /XObject <</F 10 0 R>>>>",
                ]
                .concat(),
            )
            .obj(10, &form(b"0 0 10 10 re S", Some(b"<<>>"), b""))
            .bytes(),
        ),
        (
            "форма из глифа в Tr 3 через промежуточную форму, затем со страницы",
            Page::new(
                b"BT /T3 1 Tf 3 Tr (a) Tj ET /F Do",
                b"<</Font <</T3 14 0 R>> /XObject <</F 10 0 R>>>>",
            )
            .objs(&type3(b"<</XObject <</G 18 0 R>>>>", b"10 0 d0 /G Do"))
            .obj(
                18,
                &form(b"/F Do", Some(b"<</XObject <</F 10 0 R>>>>"), b""),
            )
            .obj(10, &form(b"0 0 1 rg 0 0 10 10 re f", Some(b"<<>>"), b""))
            .bytes(),
        ),
        (
            "маска из глифа в Tr 3, затем со страницы",
            Page::new(
                b"BT /T3 1 Tf 3 Tr (a) Tj ET /GS gs 0 0 10 10 re f",
                &[b"<</Font <</T3 14 0 R>> ".as_slice(), mask_gs, b">>"].concat(),
            )
            .objs(&type3(
                &[b"<<".as_slice(), mask_gs, b">>"].concat(),
                b"10 0 d0 /GS gs 0 0 10 10 re f",
            ))
            .obj(12, &mask_group)
            .bytes(),
        ),
        (
            "маска на странице и в виде аннотации",
            Page::new(
                b"/GS gs 0 0 10 10 re f",
                &[b"<<".as_slice(), mask_gs, b">>"].concat(),
            )
            .page_extra(ANNOT)
            .obj(12, &mask_group)
            .obj(7, ANNOT_OBJ)
            .obj(
                11,
                &form(
                    b"/GS gs 0 0 10 10 re f",
                    Some(&[b"<<".as_slice(), mask_gs, b">>"].concat()),
                    b"",
                ),
            )
            .bytes(),
        ),
        (
            "неокрашенный паттерн над RGB и CMYK",
            Page::new(
                b"/P0 cs 1 0 0 /P scn 0 0 20 20 re f /P1 cs 0 0 0 1 /P scn 0 0 20 20 re f",
                b"<</ColorSpace <</P0 [/Pattern /DeviceRGB] /P1 [/Pattern /DeviceCMYK]>> /Pattern <</P 13 0 R>>>>",
            )
            .obj(13, &uncolored)
            .bytes(),
        ),
        (
            "неокрашенный паттерн над Separation A и B",
            Page::new(
                b"/P0 cs 1 /P scn 0 0 20 20 re f /P1 cs 1 /P scn 0 0 20 20 re f",
                &[
                    b"<</ColorSpace <</P0 [/Pattern ".as_slice(),
                    &sep("SpotA", "0 1 0 0"),
                    b"] /P1 [/Pattern ",
                    &sep("SpotB", "1 0 0 0"),
                    b"]>> /Pattern <</P 13 0 R>>>>",
                ]
                .concat(),
            )
            .obj(13, &uncolored)
            .bytes(),
        ),
        (
            "глиф d1 под Indexed RGB и CMYK",
            Page::new(
                b"/I0 cs 0 sc BT /T3 1 Tf (a) Tj ET /I1 cs 0 sc BT /T3 1 Tf (a) Tj ET",
                b"<</Font <</T3 14 0 R>> /ColorSpace <</I0 [/Indexed /DeviceRGB 0 <000000>] /I1 [/Indexed /DeviceCMYK 0 <00000000>]>>>>",
            )
            .objs(&type3(b"<<>>", b"10 0 0 0 10 10 d1 0 0 10 10 re f"))
            .bytes(),
        ),
        (
            "трафарет в форме под DeviceN и Lab",
            Page::new(
                b"/N cs 1 1 sc /F Do /L cs 50 0 0 sc /F Do",
                b"<</ColorSpace <</N [/DeviceN [/SpotA /SpotB] /DeviceCMYK 17 0 R] /L [/Lab <</WhitePoint [0.9505 1 1.089]>>]>> /XObject <</F 10 0 R>>>>",
            )
            .obj(
                17,
                &stream(
                    b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{pop pop 0 0 0 0}",
                ),
            )
            .obj(
                10,
                &form(
                    b"/M Do",
                    Some(b"<</XObject <</M 16 0 R>>>>"),
                    b"",
                ),
            )
            .obj(
                16,
                &stream(
                    b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true",
                    b"\x00",
                ),
            )
            .bytes(),
        ),
    ]
}

#[test]
fn k_cases_census_equals_run() {
    for (name, bytes) in k_cases() {
        check(name, &bytes);
    }
}

/// The cases K1–K3, K5, K6 differ in `run`: without the key field the census would lose them.
#[test]
fn k_cases_differ_in_run() {
    let cases = k_cases();
    let get = |prefix: &str| {
        let (_, bytes) = cases
            .iter()
            .find(|(name, _)| name.starts_with(prefix))
            .expect("case");
        run_set(bytes)
    };
    let has = |set: &BTreeSet<Tuple>, context: &str, color: &str| {
        set.iter().any(|tuple| {
            tuple.0 == context && tuple.4.iter().any(|c| c.starts_with(color)) && !tuple.3
        })
    };
    let k1 = get("K1");
    assert!(has(&k1, "page", "Indexed/DeviceRGB") && has(&k1, "page", "Indexed/DeviceCMYK"));
    let k2 = get("K2");
    assert!(has(&k2, "page", "DeviceRGB") && has(&k2, "annotation", "DeviceRGB"));
    let k3 = get("K3");
    assert!(has(&k3, "page", "ICCBased 3") && has(&k3, "page", "ICCBased 4"));
    let k5 = get("K5");
    assert!(has(&k5, "page", "Separation SpotA") && has(&k5, "page", "Separation SpotB"));
    let k6 = get("K6");
    assert!(has(&k6, "page", "DeviceRGB"));
    assert!(
        k6.iter()
            .any(|tuple| tuple.3 && tuple.4.iter().any(|c| c == "DeviceRGB"))
    );
}

#[test]
fn table_cases_census_equals_run() {
    let mut compared = 0;
    let mut refused = Vec::new();
    for case in cases::all() {
        match compare(&case.bytes) {
            Ok(true) => compared += 1,
            Ok(false) => refused.push(case.name),
            Err(problem) => panic!("{} ({}): {problem}", case.name, case.table),
        }
    }
    println!(
        "A2: table rows compared {compared}, without a comparison (run refused) {}: {refused:?}",
        refused.len()
    );
    assert!(compared > 300, "compared {compared}");
}

#[test]
fn mask_rows_census_equals_run() {
    let bodies: [(&[u8], &[u8]); 3] = [
        (b"1 g 0 0 25 100 re f", b"1 g 0 0 75 100 re f"),
        (b"0 0 1 rg 0 0 10 10 re f", b"1 0 0 rg 0 0 10 10 re f"),
        (b"0 0 10 10 re f", b"0 0 0 1 k 0 0 10 10 re f"),
    ];
    let mut rows = 0;
    for (left, right) in bodies {
        for (case, _, _) in cases::mask_rows(left, right) {
            check(case.name, &case.bytes);
            rows += 1;
        }
    }
    assert!(rows > 0);
}

//
#[derive(Default)]
struct Regions {
    /// The region stack: an annotation with its object, a form, or another region.
    stack: Vec<(Option<Option<ifpdf_model::ObjId>>, bool)>,
    /// Each `form_region`: the form's object and `skipped`.
    regions: Vec<(Option<ifpdf_model::ObjId>, bool)>,
    /// Each `oc_mark`: the object of its evaluated `/OC`, `None` for a neutral level.
    marks: Vec<Option<Option<ifpdf_model::ObjId>>>,
    unmarks: usize,
    /// A paint ran in a form region inside the annotation of this object.
    own_form_paint: Option<ifpdf_model::ObjId>,
}

impl Sink for Regions {
    fn omitted(&mut self, _: ifpdf_model::Omitted) {}

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.stack.push(match scope {
            Scope::Annotation { annotation, .. } => (Some(annotation.id), false),
            Scope::Form { .. } => (None, true),
            _ => (None, false),
        });
        Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        self.stack.pop();
    }

    fn paint(&mut self, _: &Paint<'_>) -> Flow {
        let annotation = self.stack.iter().position(|(annot, _)| annot.is_some());
        if let Some(at) = annotation
            && self.stack[at + 1..].iter().any(|(_, form)| *form)
        {
            self.own_form_paint = self.stack[at].0.flatten();
        }
        Flow::Continue
    }

    fn form_region(&mut self, region: &ifpdf_content::FormRegion<'_>) {
        let id = match region.scope {
            Scope::Form { form, .. } => form.id(),
            _ => None,
        };
        self.regions.push((id, region.skipped));
    }

    fn oc_mark(&mut self, oc: Option<ifpdf_content::OcValue<'_>>) {
        self.marks.push(oc.map(|oc| oc.object));
    }

    fn oc_unmark(&mut self) {
        self.unmarks += 1;
    }
}

/// The form region events come from a form's `Do` and an annotation's `/AP` stream only, not
/// from the grouped own appearance of a `Highlight`, and only under the switch; the `BDC /OC`
/// level gives one mark and one unmark.
#[test]
fn form_region_sites() {
    let id = |num: u32| Some(ifpdf_model::ObjId::new(num, 0));
    let bytes = Page::new(
        b"/OC /L1 BDC /F Do EMC",
        b"<</Properties <</L1 20 0 R>> /XObject <</F 10 0 R>>>>",
    )
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <<>>>>")
    .page_extra(b" /Annots [7 0 R 8 0 R]")
    .obj(7, ANNOT_OBJ)
    .obj(
        8,
        b"<</Type /Annot /Subtype /Highlight /F 4 /Rect [10 30 60 40] /C [1 1 0] /QuadPoints [10 40 60 40 10 30 60 30]>>",
    )
    .obj(10, &form(b"0 0 1 1 re f", Some(b"<<>>"), b""))
    .obj(11, &form(b"0 0 1 1 re f", Some(b"<<>>"), b""))
    .obj(20, b"<</Type /OCG /Name (L1)>>")
    .bytes();
    let doc = open(&bytes);
    let page = doc.page(1).expect("page").expect("page");
    for on in [true, false] {
        let mut it = Interpreter::new(&doc, Options::default())
            .expect("layers")
            .value;
        it.set_viewer_appearances(true);
        it.set_census_forms(on);
        let mut sink = Regions::default();
        it.census(&page, &mut sink).expect("census");
        // The grouped own appearance of the `Highlight` ran: a form region inside its annotation.
        assert_eq!(sink.own_form_paint, id(8), "switch {on}");
        if on {
            assert_eq!(sink.regions, vec![(id(10), false), (id(11), false)]);
            assert_eq!(sink.marks, vec![Some(id(20))]);
            assert_eq!(sink.unmarks, 1);
        } else {
            assert!(sink.regions.is_empty() && sink.marks.is_empty() && sink.unmarks == 0);
        }
    }
}
