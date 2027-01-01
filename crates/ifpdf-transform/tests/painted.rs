//! What a page paints and the conversion cannot read stops the run, though the interpreter draws
//! nothing of it. The same object that only a `/D` appearance paints, or that a page only selects,
//! stays as written and is named.
use std::sync::Arc;

use ifpdf_color::{Profiles, transform_api};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId};
use ifpdf_transform::{ColorTarget, ImageEncode, Limits, Model, Plan, Sources, code, run};

/// A document of `objects` by number; the catalog is 1, the pages 2, the page 3 with the content 4.
fn document(page: &str, content: &str, objects: &[(usize, String)]) -> Vec<u8> {
    let mut all = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]{page}>>"),
        stream("", content),
    ];
    for (num, body) in objects {
        if all.len() < *num {
            all.resize(*num, "null".to_string());
        }
        all[num - 1] = body.clone();
    }
    let all: Vec<Vec<u8>> = all.into_iter().map(String::into_bytes).collect();
    ifpdf_cos::testing::document(&all)
}

fn stream(dict: &str, data: &str) -> String {
    format!(
        "<<{dict}/Length {}>>\nstream\n{data}\nendstream",
        data.len()
    )
}

fn form(dict: &str, content: &str) -> String {
    let dict = format!("/Type/XObject/Subtype/Form/BBox[0 0 150 50]{dict}");
    stream(&dict, content)
}

/// One DeviceCMYK sample.
fn image(dict: &str) -> String {
    let dict = format!(
        "/Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceCMYK\
         /Filter/ASCIIHexDecode{dict}"
    );
    stream(&dict, "10203040>")
}

const TILE: &str = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]";
const STEPS: &str = "/XStep 9/YStep 9";
/// A paint that no walk of a hidden stream converts.
const INLINE: &str = "q 9 0 0 9 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /CMYK /F /AHx ID 10203040> EI Q";
/// With it the interpreter does not enter the form.
const DAMAGED: &str = "/Matrix[1 0 0]";
/// A shading pattern of a type that is none.
const SHADING: &str = "<</PatternType 2/Shading<</ShadingType 9/ColorSpace/DeviceCMYK\
     /Coords[0 0 9 0]/Function<</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]/C1[0 1 0 0]>>>>>>";

fn type3(matrix: &str, more: &str) -> String {
    format!(
        "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]{matrix}/FirstChar 97/LastChar 97/Widths[9]\
         /Encoding<</Differences[97/a]>>/CharProcs<</a 7 0 R>>{more}>>"
    )
}

/// An image whose data are not in the file.
fn absent(dict: &str) -> String {
    image(dict).replace("/Filter/ASCIIHexDecode", "/F(absent.raw)")
}

fn tile(more: &str, content: &str) -> String {
    stream(&format!("{TILE}{more}"), content)
}

/// The name, the resources and the content, the objects, the number of the one that stops the run,
/// and what is named where a `/D` alone paints it: the appearance 8 that met it, or the cell or image
/// that was tried apart.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    Vec<(usize, String)>,
    usize,
    &'static [usize],
);

const XOBJECT: &str = "/XObject<</X 5 0 R>>";
const DRAW: &str = "q 9 0 0 9 0 0 cm /X Do Q";
const PATTERN: &str = "/Pattern<</X 5 0 R>>";
const FILL: &str = "/Pattern cs /X scn 0 0 50 50 re f";

fn images() -> Vec<Row> {
    let one =
        |name, hidden: &'static [usize], image| (name, XOBJECT, DRAW, vec![(5, image)], 5, hidden);
    let own = "/Resources<</XObject<</I 6 0 R>>>>";
    vec![
        one("external file", &[5, 8], absent("")),
        one(
            "damaged space",
            &[5],
            image("").replace("/DeviceCMYK", "[/Indexed/DeviceCMYK 0 7]"),
        ),
        one(
            "bits that no image has",
            &[5, 8],
            image("").replace("Component 8", "Component 5"),
        ),
        one(
            "no width",
            &[5, 8],
            image("").replace("/Width 1", "/Width 0"),
        ),
        (
            "in a form",
            XOBJECT,
            "/X Do",
            vec![(5, form(own, "/I Do")), (6, absent(""))],
            6,
            &[6, 8],
        ),
        (
            "in a tiling pattern",
            PATTERN,
            FILL,
            vec![
                (5, tile(&format!("{STEPS}{own}"), "/I Do")),
                (6, absent("")),
            ],
            6,
            &[5],
        ),
        (
            "in a glyph",
            "/Font<</X 5 0 R>>",
            "BT /X 9 Tf (a) Tj ET",
            vec![
                (5, type3("/FontMatrix[.1 0 0 .1 0 0]", own)),
                (6, absent("")),
                (7, stream("", "9 0 d0 /I Do")),
            ],
            6,
            &[8],
        ),
        (
            "beside an inline image",
            XOBJECT,
            "q 9 0 0 9 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /CMYK /F /AHx ID 10203040> EI /X Do Q",
            vec![(5, absent(""))],
            5,
            &[8],
        ),
        (
            "in a form that is not entered",
            XOBJECT,
            "/X Do",
            vec![
                (5, form(&format!("{DAMAGED}{own}"), "/I Do")),
                (6, absent("")),
            ],
            6,
            &[6, 8],
        ),
    ]
}

fn others() -> Vec<Row> {
    let cell = "/Resources<</Pattern<</P 6 0 R>>>>";
    let own = "/Resources<</XObject<</I 7 0 R>>>>";
    let nested = "/Pattern cs /P scn 0 0 9 9 re f";
    let (damaged, no_step) = (
        format!("{DAMAGED}{cell}"),
        format!("/XStep 0/YStep 9{cell}"),
    );
    let one = |name, hidden: &'static [usize], resources, content, object| {
        (name, resources, content, vec![(5, object)], 5, hidden)
    };
    vec![
        one(
            "form, external file",
            &[8],
            XOBJECT,
            "/X Do",
            form("/F(absent.bin)", "0 1 0 0 k 0 0 5 5 re f"),
        ),
        one(
            "form, damaged matrix",
            &[8],
            XOBJECT,
            "/X Do",
            form(DAMAGED, INLINE),
        ),
        (
            "shading pattern in a form",
            XOBJECT,
            "/X Do",
            vec![(5, form(cell, nested)), (6, SHADING.to_string())],
            6,
            &[8],
        ),
        one("shading pattern", &[8], PATTERN, FILL, SHADING.to_string()),
        one(
            "shading pattern, stroked",
            &[8],
            PATTERN,
            "/Pattern CS /X SCN 0 0 50 50 re S",
            SHADING.to_string(),
        ),
        one(
            "tiling pattern, no step",
            &[5],
            PATTERN,
            FILL,
            tile("/XStep 0/YStep 9", INLINE),
        ),
        one(
            "tiling pattern, damaged paint type",
            &[5],
            PATTERN,
            FILL,
            tile(STEPS, INLINE).replace("PaintType 1", "PaintType 5"),
        ),
        (
            "Type 3 font",
            "/Font<</X 5 0 R>>",
            "BT /X 9 Tf (a) Tj ET",
            vec![
                (5, type3("", "")),
                (7, stream("", &format!("9 0 d0 {INLINE}"))),
            ],
            7,
            &[8],
        ),
        (
            "cell in a form that is not entered",
            XOBJECT,
            "/X Do",
            vec![(5, form(&damaged, nested)), (6, tile(STEPS, INLINE))],
            6,
            &[6],
        ),
        (
            "image of a cell in a form that is not entered",
            XOBJECT,
            "/X Do",
            vec![
                (5, form(&damaged, nested)),
                (6, tile(&format!("{STEPS}{own}"), "/I Do")),
                (7, absent("")),
            ],
            7,
            &[6],
        ),
        (
            "cell in a cell without a step",
            PATTERN,
            FILL,
            vec![(5, tile(&no_step, nested)), (6, tile(STEPS, INLINE))],
            6,
            &[6],
        ),
        (
            "image of a cell without a step",
            PATTERN,
            FILL,
            vec![
                (5, tile(&format!("/XStep 0/YStep 9{own}"), "/I Do")),
                (7, absent("")),
            ],
            7,
            &[5],
        ),
        (
            "image of the page and of a cell without a step",
            "/Pattern<</X 5 0 R>>/XObject<</I 7 0 R>>",
            "/I Do /Pattern cs /X scn 0 0 50 50 re f",
            vec![
                (5, tile(&format!("/XStep 0/YStep 9{own}"), "/I Do")),
                (7, absent("")),
            ],
            7,
            &[7, 8],
        ),
        (
            "stencil with a cell without a step",
            "/Pattern<</X 5 0 R>>/XObject<</I 6 0 R>>",
            "/Pattern cs /X scn q 9 0 0 9 0 0 cm /I Do Q",
            vec![
                (5, tile("/XStep 0/YStep 9", INLINE)),
                (
                    6,
                    image("").replace("8/ColorSpace/DeviceCMYK", "1/ImageMask true"),
                ),
            ],
            5,
            &[5],
        ),
    ]
}

fn plan() -> Plan {
    let builtin = Profiles::builtin();
    let cmyk: Arc<[u8]> = transform_api::output(&builtin).to_vec().into();
    let rgb: Arc<[u8]> = Arc::from(transform_api::rgb(&builtin));
    let gray = Arc::from(transform_api::gray(&builtin));
    let mut target = ColorTarget::new(rgb.clone(), Sources::new(gray, rgb, cmyk));
    target.model = Model::Rgb;
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

/// The objects named as shown by no page, or the places of the refusal.
fn outcome(
    page: &str,
    content: &str,
    objects: &[(usize, String)],
) -> Result<Vec<String>, Vec<String>> {
    let file = document(page, content, objects);
    let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
    match run(&mut doc, &plan(), &Limits::default()) {
        Ok(report) => {
            let named = report.warnings.into_iter().filter(|warning| {
                warning.code == code::UNCALLED && warning.message.starts_with("not converted")
            });
            Ok(named.flat_map(|warning| warning.places).collect())
        }
        Err(error) => {
            assert_eq!(error.code, code::NOT_READY, "{error}");
            Err(error.places)
        }
    }
}

/// With the objects left as written: what the run tells of those, and the ones shown by no page.
fn kept(page: &str, content: &str, objects: &[(usize, String)]) -> (String, Vec<String>) {
    let file = document(page, content, objects);
    let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
    let mut plan = plan();
    plan.keep_unconverted = true;
    let report = run(&mut doc, &plan, &Limits::default());
    let report = report.unwrap_or_else(|error| panic!("{content}: {error}, {:?}", error.places));
    let (mut left, mut named) = (String::new(), Vec::new());
    for warning in report.warnings {
        match warning.code.as_str() {
            code::NOT_READY => left.push_str(&warning.message),
            _ => named.extend(warning.places),
        }
    }
    (left, named)
}

/// The page's annotation with the appearances `ap`; the empty form is 9.
fn stamp(ap: &str) -> String {
    format!(
        "/Contents 4 0 R/Annots[<</Type/Annot/Subtype/Stamp/F 4/Rect[20 20 170 70]/AP<<{ap}>>>>]"
    )
}

/// `content` in the page, there with the objects left as written too, then in a `/D` alone.
fn both((name, resources, content, mut objects, stops, hidden): Row) {
    let page = format!("/Contents 4 0 R/Resources<<{resources}>>");
    let places = outcome(&page, content, &objects).expect_err(name);
    let place = format!("obj {stops} 0");
    assert!(
        places.iter().any(|at| at.starts_with(&place)),
        "{name}: {places:?}"
    );
    let (left, named) = kept(&page, content, &objects);
    assert!(
        left.contains(&place) && named.is_empty(),
        "{name}, left as written: {left}, {named:?}"
    );
    let dict = format!("/Resources<<{resources}>>");
    objects.extend([(8, form(&dict, content)), (9, form("", ""))]);
    let named = outcome(&stamp("/N 9 0 R/D 8 0 R"), "", &objects);
    let hidden = hidden.iter().map(|id| format!("obj {id} 0")).collect();
    assert_eq!(named, Ok(hidden), "{name}, /D");
}

#[test]
fn painted_images_that_cannot_be_read() {
    images().into_iter().for_each(both);
}

#[test]
fn painted_forms_patterns_and_fonts_that_cannot_be_read() {
    others().into_iter().for_each(both);
}

/// The alternate for printing is painted in place of its base (ISO 32000-2, 8.9.5.4), and a printed
/// appearance is painted; one whose `/BBox` has no height is not (8.10.1).
#[test]
fn painted_without_a_name() {
    let base = image("/Alternates[<</Image 6 0 R/DefaultForPrinting true>>]");
    let page = format!("/Contents 4 0 R/Resources<<{XOBJECT}>>");
    let alternate = [(5, base), (6, absent(""))];
    assert_eq!(
        outcome(&page, DRAW, &alternate),
        Err(vec!["obj 6 0".to_string()])
    );
    let (left, named) = kept(&page, DRAW, &alternate);
    assert!(
        left.contains("obj 6 0") && named.is_empty(),
        "{left}, {named:?}"
    );
    let nested = format!("{DAMAGED}/Resources<<{}>>", PATTERN.replace('5', "6"));
    // Also where a `/D` is the same form, which is walked as one that no page shows.
    let (one, two) = (stamp("/N 5 0 R"), stamp("/N 5 0 R/D 5 0 R"));
    for (stamp, content, dict, stops) in [
        (&one, INLINE, DAMAGED, "obj 5 0"),
        (&one, FILL, &nested, "obj 6 0"),
        (&two, INLINE, DAMAGED, "obj 5 0"),
        (&two, FILL, &nested, "obj 6 0"),
    ] {
        let objects = [(5, form(dict, content)), (6, tile(STEPS, INLINE))];
        let places = outcome(stamp, "", &objects).expect_err(content);
        assert!(places.iter().all(|at| at.starts_with(stops)), "{places:?}");
        let (left, named) = kept(stamp, "", &objects);
        assert!(
            left.contains(stops) && named.is_empty(),
            "{left}, {named:?}"
        );
    }
    let flat = form("", INLINE).replace("150 50]", "150 0]");
    assert_eq!(
        outcome(&one, "", &[(5, flat)]),
        Ok(vec!["obj 5 0".to_string()])
    );
}

/// A pattern and a font that the interpreter skips are painted where the state should hold them at
/// a painting; one that is only selected is not.
#[test]
fn selected_and_painted() {
    let resources = "/Pattern<</X 5 0 R/Y 6 0 R>>/Font<</T 8 0 R/H 9 0 R>>\
        /ExtGState<</T<</Font[8 0 R 9]>>/H<</Font[9 0 R 9]>>/W<</LW 1>>>>";
    let page = format!("/Contents 4 0 R/Resources<<{resources}>>");
    let objects = [
        (5, SHADING.to_string()),
        (6, tile(STEPS, "0 g 0 0 5 5 re f")),
        (7, stream("", &format!("9 0 d0 {INLINE}"))),
        (8, type3("", "")),
        (
            9,
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
        ),
    ];
    // The glyph of the font and the pattern are named unless the content paints with one of them.
    for (content, painted) in [
        ("/Pattern cs /X scn", false),
        ("/Pattern cs /X scn 0 g 0 0 5 5 re f", false),
        ("/Pattern cs /X scn 0 0 5 5 re S", false),
        ("/Pattern CS /X SCN 0 0 5 5 re f", false),
        ("q /Pattern cs /X scn Q 0 0 5 5 re f", false),
        ("/Pattern cs /Y scn /X scn 0 0 5 5 re f", true),
        ("q /Pattern cs /X scn q Q 0 0 5 5 re f Q", true),
        ("BT /H 9 Tf /Pattern cs /X scn (a) Tj ET", true),
        ("BT /H 9 Tf 3 Tr /Pattern cs /X scn (a) Tj ET", false),
        ("BT /T 9 Tf ET", false),
        ("BT /T 9 Tf /H 9 Tf (a) Tj ET", false),
        ("BT /H 9 Tf /T 9 Tf (a) Tj ET", true),
        ("BT /H 9 Tf /T 9 Tf /W gs (a) Tj ET", true),
        ("BT /H 9 Tf /T 9 Tf /H gs (a) Tj ET", false),
        ("BT /H 9 Tf /T gs (a) Tj ET", true),
        ("BT /H 9 Tf /T gs /H 9 Tf (a) Tj ET", false),
        ("BT /H 9 Tf q /T gs Q (a) Tj ET", false),
    ] {
        let named = vec!["obj 5 0".to_string(), "obj 7 0".to_string()];
        match outcome(&page, content, &objects) {
            Ok(places) => assert!(!painted && places == named, "{content}: {places:?}"),
            Err(places) => assert!(painted, "{content}: {places:?}"),
        }
        let (left, rest) = kept(&page, content, &objects);
        let told = |at: &String| left.contains(at.as_str()) != rest.contains(at);
        assert!(
            left.is_empty() != painted && named.iter().all(told),
            "{content}: {left}, {rest:?}"
        );
    }
}

/// An image that a page and a `/D` paint is the page's, also where the page paints it from a form
/// that the interpreter does not enter, and whether the `/D` can be converted or not.
#[test]
fn painted_by_a_page_and_a_hidden_appearance() {
    let resources = "/XObject<</X 5 0 R/Y 6 0 R>>";
    let page = format!("{}/Resources<<{resources}>>", stamp("/N 9 0 R/D 8 0 R"));
    for (content, hidden) in [
        ("/X Do", INLINE),
        ("/X Do", ""),
        ("/Y Do", INLINE),
        ("/Y Do", ""),
    ] {
        let down = form(
            &format!("/Resources<<{resources}>>"),
            &format!("/X Do /Y Do {hidden}"),
        );
        let own = format!("{DAMAGED}/Resources<<{XOBJECT}>>");
        let objects = [
            (5, absent("")),
            (6, form(&own, "/X Do")),
            (8, down),
            (9, form("", "")),
        ];
        let places = outcome(&page, content, &objects).expect_err(content);
        assert!(
            places.contains(&"obj 5 0".to_string()),
            "{content}, {hidden}: {places:?}"
        );
        let (left, _) = kept(&page, content, &objects);
        assert!(left.contains("obj 5 0"), "{content}, {hidden}: {left}");
    }
}

/// Of what one object holds, written in it, each is painted or not by itself.
#[test]
fn direct_objects_of_one_holder() {
    let glyph = |content: &str| (7, stream("", &format!("9 0 d0 {content}")));
    let sound = (
        9,
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    );
    let font = type3("", "");
    let page = format!(
        "/Contents 4 0 R/Resources<</Font<</T {font}/H 9 0 R>>/Pattern<</X {SHADING}/Y {SHADING}>>>>"
    );
    let vector = "0 1 0 0 k 0 0 5 5 re f";
    let page_named = || Ok(vec!["obj 3 0".to_string()]);
    let text = "BT /H 9 Tf /T 9 Tf (a) Tj ET /Pattern cs /X scn";
    let objects = [glyph(vector), sound.clone()];
    assert_eq!(outcome(&page, text, &objects), page_named(), "text");
    let fill = "BT /H 9 Tf /T 9 Tf ET /Pattern cs /X scn 0 0 5 5 re f";
    let objects = [glyph(INLINE), sound];
    assert_eq!(
        outcome(&page, fill, &objects),
        Err(vec!["obj 3 0".to_string()]),
        "fill"
    );
    // Two annotations written in the page: the first is damaged and can be converted, the second
    // paints nothing: its appearance has no height, in itself or by its matrix.
    let flat = form("", INLINE).replace("150 50]", "150 0]");
    let one = |rect: &str, id: usize| {
        format!("<</Type/Annot/Subtype/Stamp/F 4/Rect[{rect}]/AP<</N {id} 0 R>>>>")
    };
    for (second, rect) in [
        (flat, "20 20 170 70"),
        (form("/Matrix[1 0 0 0 0 0]", INLINE), "20 80 170 90"),
    ] {
        let annotations = [one("20 20 170 70", 5), one(rect, 6)].concat();
        let page = format!("/Contents 4 0 R/Annots[{annotations}]");
        let named = outcome(&page, "", &[(5, form(DAMAGED, vector)), (6, second)]);
        assert_eq!(named, Ok(vec!["obj 6 0".to_string()]), "{rect}");
    }
}

/// A cell without a step and the one that it paints share their resources, which are read once:
/// the inner one is found whichever is tried first. So are a glyph of two fonts that are painted.
#[test]
fn painted_twice_or_found_late() {
    let shared = "/Resources 7 0 R";
    let resources = "<</Pattern<</X 5 0 R/P 6 0 R>>>>".to_string();
    for (outer, inner) in [(5, 6), (6, 5)] {
        let name = |id| if id == 5 { "/X" } else { "/P" };
        let paint = |id| format!("/Pattern cs {} scn 0 0 9 9 re f", name(id));
        let objects = [
            (
                outer,
                tile(&format!("/XStep 0/YStep 9{shared}"), &paint(inner)),
            ),
            (inner, tile(&format!("{STEPS}{shared}"), INLINE)),
            (7, resources.clone()),
        ];
        let page = format!("/Contents 4 0 R{shared}");
        let places = outcome(&page, &paint(outer), &objects).expect_err("cells");
        let place = format!("obj {inner} 0");
        assert!(places.iter().all(|at| at.starts_with(&place)), "{places:?}");
    }
    let page = "/Contents 4 0 R/Resources<</Font<</S 5 0 R/T 6 0 R>>>>";
    let own = |name: &str| type3("", &format!("/Resources<</Font<</{name} 5 0 R>>>>"));
    let objects = [
        (5, own("A")),
        (6, own("B")),
        (7, stream("", "9 0 d0 0 1 0 0 k 0 0 5 5 re f")),
    ];
    let text = "BT /S 9 Tf (a) Tj /T 9 Tf (a) Tj ET";
    assert_eq!(
        outcome(page, text, &objects),
        Err(vec!["obj 7 0".to_string()])
    );
}

/// The cell 10 of the chains below, which no walk converts.
fn last_cell() -> (usize, String) {
    (10, tile(STEPS, INLINE))
}

fn fill(name: &str) -> String {
    format!("/Pattern cs /{name} scn 0 0 9 9 re f")
}

/// A page paints through a form that is not entered, then through two cells that convert. The second
/// is found by another road too, as one that no page shows, before or after the first: what it
/// paints is painted all the same.
#[test]
fn painted_through_cells_that_convert() {
    let own = |name: &str, id: usize| format!("/Resources<</Pattern<</{name} {id} 0 R>>>>");
    let damaged = |more: &str| format!("{DAMAGED}{more}");
    let page = "/XObject<</F 5 0 R>>";
    both((
        "the page names the middle cell",
        "/XObject<</F 5 0 R>>/Pattern<</B 7 0 R>>",
        "/F Do",
        vec![
            (5, form(&damaged(&own("A", 6)), &fill("A"))),
            (6, tile(&format!("{STEPS}{}", own("B", 7)), &fill("B"))),
            (7, tile(&format!("{STEPS}{}", own("C", 10)), &fill("C"))),
            last_cell(),
        ],
        10,
        &[10],
    ));
    // The streams share their resources, which are read once.
    let shared = "/Resources 11 0 R";
    let step = format!("{STEPS}{shared}");
    for (name, a, b) in [("B after A", 6, 7), ("B before A", 7, 6)] {
        let names = format!("<</Pattern<</A {a} 0 R/B {b} 0 R/C 10 0 R>>>>");
        both((
            name,
            page,
            "/F Do",
            vec![
                (5, form(&damaged(shared), &fill("A"))),
                (a, tile(&step, &fill("B"))),
                (b, tile(&step, &fill("C"))),
                last_cell(),
                (11, names),
            ],
            10,
            &[10],
        ));
    }
}

/// The same through a form that a cell draws and that the run has already as one that no page shows.
#[test]
fn painted_through_a_form_that_converts() {
    let shared = "/Resources 11 0 R";
    let page = "/XObject<</F 5 0 R>>";
    let through = |sound: String| {
        let names = "<</Pattern<</A 6 0 R/C 10 0 R>>/XObject<</G 7 0 R>>>>";
        vec![
            (5, form(&format!("{DAMAGED}{shared}"), &fill("A"))),
            (6, tile(&format!("{STEPS}{shared}"), "/G Do")),
            (7, sound),
            last_cell(),
            (11, names.to_string()),
        ]
    };
    let row = through(form(shared, &fill("C")));
    both(("a form that a cell draws", page, "/F Do", row, 10, &[10]));
    // A `/D` draws it too, and is walked first: it converts, in whole or but for a name that its
    // resources lack, it is held, or its image is.
    let page = format!("{}/Resources<<{page}>>", stamp("/N 9 0 R/D 8 0 R"));
    let image = "/Resources<</XObject<</I 12 0 R>>>>";
    for (sound, stops, unpainted) in [
        (form(shared, &fill("C")), "obj 10 0", None),
        (form("", "0 g /N gs"), "obj 7 0", Some("obj 10 0")),
        (form("", INLINE), "obj 7 0", Some("obj 10 0")),
        (form(image, "/I Do"), "obj 12 0", Some("obj 10 0")),
    ] {
        let mut objects = through(sound);
        let down = form(shared, "/G Do");
        objects.extend([(8, down), (9, form("", "")), (12, absent(""))]);
        let places = outcome(&page, "/F Do", &objects).expect_err(stops);
        assert!(
            places.iter().all(|at| at.starts_with(stops)),
            "{stops}: {places:?}"
        );
        let (left, named) = kept(&page, "/F Do", &objects);
        assert!(
            left.contains(stops) && named.iter().map(String::as_str).eq(unpainted),
            "{stops}, left as written: {left}, {named:?}"
        );
    }
}

/// The alternate for printing of an image that the page reaches only through what the interpreter
/// does not run is painted too: it converts with its base, or stops the run.
#[test]
fn painted_alternates_of_what_is_not_run() {
    let base = "/Alternates[<</Image 14 0 R/DefaultForPrinting true>>]";
    let own = "/Resources<</XObject<</I 12 0 R>>>>";
    let down = "/Resources<</XObject<</G 7 0 R>>>>";
    let cell = format!("{STEPS}{own}");
    let defaults = own.replace(">>>>", ">>/ColorSpace<</DefaultCMYK[/ICCBased 13 0 R]>>>>");
    let damaged = format!(
        "{DAMAGED}/Resources<<{}>>",
        PATTERN.replace("5 0 R", "6 0 R")
    );
    let page = |ap: &str| match ap {
        "" => format!("/Contents 4 0 R/Resources<<{XOBJECT}>>"),
        ap => format!("{}/Resources<<{XOBJECT}>>", stamp(ap)),
    };
    let through = |more: &str, content: &str| {
        vec![
            (5, form(&damaged, FILL)),
            (6, tile(more, content)),
            (7, form(own, "/I Do")),
            (8, form(down, "/G Do")),
            (9, form("", "")),
        ]
    };
    let draws = |content| vec![(5, tile(&format!("/XStep 0/YStep 9{own}"), content))];
    let (pattern, appearance) = (
        format!("/Contents 4 0 R/Resources<<{PATTERN}>>"),
        stamp("/N 5 0 R"),
    );
    for (name, page, content, objects) in [
        ("cell", page(""), "/X Do", through(&cell, "/I Do")),
        (
            "form",
            page(""),
            "/X Do",
            through(&format!("{STEPS}{down}"), "/G Do"),
        ),
        (
            "form of a /D",
            page("/N 9 0 R/D 8 0 R"),
            "/X Do",
            through(&format!("{STEPS}{down}"), "/G Do"),
        ),
        ("cell not run", pattern, FILL, draws("/I Do")),
        (
            "appearance",
            appearance,
            "",
            vec![(5, form(&format!("{DAMAGED}{own}"), "/I Do"))],
        ),
    ] {
        let with = |alternate: String| {
            let mut objects = objects.clone();
            let gray = image(base).replace("/DeviceCMYK", "/DeviceGray");
            objects.extend([(12, gray), (14, alternate)]);
            objects
        };
        let absent = with(absent(""));
        let stops = vec!["obj 14 0".to_string()];
        assert_eq!(outcome(&page, content, &absent), Err(stops), "{name}");
        let (left, named) = kept(&page, content, &absent);
        assert!(
            left.contains("obj 14 0") && named.is_empty(),
            "{name}, left as written: {left}, {named:?}"
        );
        let sound = with(image(""));
        assert_eq!(outcome(&page, content, &sound), Ok(Vec::new()), "{name}");
        let file = document(&page, content, &sound);
        let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
        run(&mut doc, &plan(), &Limits::default()).expect(name);
        let written = doc.value(ObjId::new(14, 0)).expect("value").expect("image");
        let space = written.stream().expect("stream").dict.get(b"ColorSpace");
        let space = space.and_then(|space| space.as_name());
        assert_eq!(space, Some(&b"DeviceRGB"[..]), "{name}");
    }
    // Under a `/Default*` of the cell its colours are not those of its space.
    let mut objects = through(&format!("{STEPS}{defaults}"), "/I Do");
    let gray = "[/CalGray<</WhitePoint[.95 1 1.09]>>]";
    let gray = image(base).replace("/DeviceCMYK", gray);
    objects.extend([(12, gray), (14, image(""))]);
    let places = outcome(&page(""), "/X Do", &objects);
    assert_eq!(places, Err(vec!["obj 14 0".to_string()]));
    // One that a soft mask draws too keeps its colours.
    let mut objects = through(&cell, "/I Do");
    let gray = image(base).replace("/DeviceCMYK", "/DeviceGray");
    let mask = "/Group<</S/Transparency/CS/DeviceGray>>/Resources<</XObject<</M 14 0 R>>>>";
    let mask = form(mask, "/M Do");
    objects.extend([(12, gray), (13, mask), (14, image(""))]);
    let states = "/ExtGState<</M<</SMask<</S/Luminosity/G 13 0 R>>>>>>";
    let page = format!("/Contents 4 0 R/Resources<<{XOBJECT}{states}>>");
    let places = outcome(&page, "q /M gs 0 0 5 5 re f Q /X Do", &objects);
    assert_eq!(places, Err(vec!["obj 14 0".to_string()]));
}

/// What a page paints and a soft mask draws too is the page's, whichever `/Resources` has the lower
/// number and so is read first.
#[test]
fn painted_beside_a_mask_that_is_read_first() {
    let base = "/Alternates[<</Image 14 0 R/DefaultForPrinting true>>]";
    let gray = image(base).replace("/DeviceCMYK", "/DeviceGray");
    let untyped = absent("").replace("/Subtype/Image", "");
    let rgb = image("").replace("/DeviceCMYK", "/DeviceRGB");
    let damaged = form(DAMAGED, INLINE).replace("/Subtype/Form", "/Subtype 15 0 R");
    let mask = "/Group<</S/Transparency/CS/DeviceGray>>/Resources<</XObject<</I 12 0 R>>>>";
    let names = "<</XObject<</I 12 0 R>>/ExtGState<</M<</SMask<</S/Luminosity/G 13 0 R>>>>>>>>";
    for (name, painted, alternate, stops) in [
        ("alternate", &gray, absent(""), Some(14)),
        ("alternate without a type", &gray, untyped, Some(14)),
        ("image", &absent(""), image(""), Some(12)),
        ("form", &damaged, image(""), Some(12)),
        ("base", &image(base), rgb, None),
    ] {
        for (order, resources) in [("page", names), ("mask", "20 0 R")] {
            let name = format!("{name}, the {order} first");
            let page = format!("/Contents 4 0 R/Resources {resources}");
            let content = "q /M gs 0 0 5 5 re f Q /I Do";
            let objects = [
                (12, painted.clone()),
                (13, form(mask, "/I Do")),
                (14, alternate.clone()),
                (15, "/Form".to_string()),
                (20, names.to_string()),
            ];
            let Some(stops) = stops else {
                let file = document(&page, content, &objects);
                let mut doc =
                    Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
                run(&mut doc, &plan(), &Limits::default()).expect(&name);
                let holder = if order == "page" { 3 } else { 20 };
                let holder = doc
                    .value(ObjId::new(holder, 0))
                    .expect("value")
                    .expect("dict");
                let dict = holder
                    .object()
                    .and_then(|object| object.as_dict())
                    .expect("dict");
                let own = dict.get(b"Resources").and_then(|own| own.as_dict());
                let images = own
                    .unwrap_or(dict)
                    .get(b"XObject")
                    .and_then(|own| own.as_dict());
                let id = images.and_then(|images| images.get(b"I")?.as_ref_id());
                let written = doc
                    .value(id.expect("image"))
                    .expect("value")
                    .expect("image");
                let space = written.stream().expect("stream").dict.get(b"ColorSpace");
                let space = space.and_then(|space| space.as_name());
                assert_eq!(space, Some(&b"DeviceRGB"[..]), "{name}");
                continue;
            };
            let place = format!("obj {stops} 0");
            let places = outcome(&page, content, &objects).expect_err(&name);
            assert!(
                places.iter().all(|at| at.starts_with(&place)),
                "{name}: {places:?}"
            );
            let (left, named) = kept(&page, content, &objects);
            assert!(
                left.contains(&place) && named.is_empty(),
                "{name}, left as written: {left}, {named:?}"
            );
        }
    }
}

/// The page's own content does not call the image that a soft mask draws too: a content without
/// `/Resources` does, through the names of the page.
#[test]
fn painted_beside_a_mask_by_a_content_without_resources() {
    let mask = "/Group<</S/Transparency/CS/DeviceGray>>/Resources<</XObject<</I 12 0 R>>>>";
    let font = type3("/FontMatrix[.1 0 0 .1 0 0]", "");
    let direct = format!("/Font<</X {font}>>");
    let show = "BT /X 9 Tf (a) Tj ET";
    let glyph = (7, stream("", "9 0 d0 /I Do"));
    let cell = (5, tile(STEPS, "/I Do"));
    let inner = (6, form("", "/I Do"));
    let outer = form("/Resources<</XObject<</G 6 0 R>>>>", "/G Do");
    let printed = stamp("/N 6 0 R").replace("/Contents 4 0 R", "");
    let off = "<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[8 0 R]/D<</OFF[8 0 R]>>>>>>";
    let layer = format!("{PATTERN}/Properties<</L 8 0 R>>");
    let in_layer = format!("/OC /L BDC {FILL} EMC");
    let font_object = vec![(5, font.clone()), glyph.clone()];
    let in_layer_objects = vec![
        (1, off.to_string()),
        cell.clone(),
        (8, "<</Type/OCG/Name(off)>>".to_string()),
    ];
    // The entries of the page beside its `/XObject`, one more in it, the other resources.
    for (name, page, form_entry, names, content, mut objects) in [
        ("cell", "", "", PATTERN, FILL, vec![cell]),
        ("glyph", "", "", "/Font<</X 5 0 R>>", show, font_object),
        ("glyph, direct font", "", "", &direct, show, vec![glyph]),
        (
            "form in a form",
            "",
            "/X 5 0 R",
            "",
            "/X Do",
            vec![(5, outer), inner.clone()],
        ),
        ("appearance", &printed, "", "", "", vec![inner]),
        (
            "cell, layer off",
            "",
            "",
            &layer,
            &in_layer,
            in_layer_objects,
        ),
    ] {
        let page = format!(
            "/Contents 4 0 R{page}/Resources<</XObject<</I 12 0 R{form_entry}>>\
             /ExtGState<</M<</SMask<</S/Luminosity/G 13 0 R>>>>>>{names}>>"
        );
        let content = format!("q /M gs 0 0 5 5 re f Q {content}");
        objects.extend([(12, absent("")), (13, form(mask, "/I Do"))]);
        let places = outcome(&page, &content, &objects);
        assert_eq!(places, Err(vec!["obj 12 0".to_string()]), "{name}");
        let (left, named) = kept(&page, &content, &objects);
        assert!(
            left.contains("obj 12 0") && named.is_empty(),
            "{name}, left as written: {left}, {named:?}"
        );
    }
}

/// The `/Default*` beside the names of a soft mask are not those of the page, whichever `/Resources`
/// is read first: a content without its own looks in those of the page.
#[test]
fn painted_beside_a_mask_with_a_default_of_its_own() {
    let names = "/Resources<</XObject<</I 12 0 R>>/ColorSpace<</DefaultGray/DeviceGray>>>>";
    let mask = format!("/Group<</S/Transparency/CS/DeviceGray>>{names}");
    let states = "/ExtGState<</M<</SMask<</S/Luminosity/G 13 0 R>>>>>>";
    let names = format!("<</XObject<</I 12 0 R>>{states}{PATTERN}>>");
    let objects = [
        (5, tile(STEPS, "/I Do")),
        (12, absent("").replace("/DeviceCMYK", "/DeviceGray")),
        (13, form(&mask, "/I Do")),
        (20, names.clone()),
    ];
    let content = format!("q /M gs 0 0 5 5 re f Q {FILL}");
    for (order, resources) in [("page", names.as_str()), ("mask", "20 0 R")] {
        let page = format!("/Contents 4 0 R/Resources {resources}");
        let places = outcome(&page, &content, &objects);
        assert_eq!(places, Ok(Vec::new()), "the {order} first");
    }
}

/// A form without `/Resources` finds its names in those of the page, which ran it: that the walks of
/// a `/D` and of a cell that is not run miss them refuses nothing.
#[test]
fn painted_with_the_names_of_the_page() {
    let down = "/Resources<</XObject<</G 7 0 R>>>>";
    let names = "/XObject<</G 7 0 R>>/ExtGState<</W<</LW 1>>>>/Pattern<</X 6 0 R>>";
    let page = format!("{}/Resources<<{names}>>", stamp("/N 9 0 R/D 8 0 R"));
    let objects = [
        (6, tile(&format!("/XStep 0/YStep 9{down}"), "/G Do")),
        (7, form("", "/W gs 0 1 0 0 k 0 0 5 5 re f")),
        (8, form(down, "/G Do")),
        (9, form("", "")),
    ];
    let content = format!("/G Do {FILL}");
    assert!(outcome(&page, &content, &objects).is_ok());
}

/// A layer that is off hides what is painted in it from no conversion.
#[test]
fn painted_in_a_layer_that_is_off() {
    let catalog = "<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[6 0 R]/D<</OFF[6 0 R]>>>>>>";
    let page = format!("/Contents 4 0 R/Resources<<{PATTERN}/Properties<</L 6 0 R>>>>");
    let objects = [
        (1, catalog.to_string()),
        (5, tile("/XStep 9/YStep 0", INLINE)),
        (6, "<</Type/OCG/Name(off)>>".to_string()),
    ];
    let content = format!("/OC /L BDC {FILL} EMC");
    let places = outcome(&page, &content, &objects).expect_err("layer");
    assert!(
        places.iter().all(|at| at.starts_with("obj 5 0")),
        "{places:?}"
    );
}

/// Many painted images may name one list of alternates: each goes through the list, which counts as
/// work, and an alternate that a soft mask draws too is looked at once for all of them.
#[test]
fn alternates_of_many_images_are_counted() {
    let many = 20..120;
    let names: String = many.clone().map(|id| format!("/I{id} {id} 0 R")).collect();
    let draws: String = many.clone().map(|id| format!("/I{id} Do ")).collect();
    let own = format!("{DAMAGED}/Resources<</XObject<<{names}>>>>");
    let mask = "/Group<</S/Transparency/CS/DeviceGray>>/Resources<</XObject<</M 14 0 R>>>>";
    let states = "/ExtGState<</M<</SMask<</S/Luminosity/G 13 0 R>>>>>>";
    let page = format!("/Contents 4 0 R/Resources<<{XOBJECT}{states}>>");
    // The `length` of the list, and the values of the space of the alternate in it.
    let ends = |length: usize, masked: usize, work: u64| {
        let list = "<</Image 14 0 R/DefaultForPrinting true>>".repeat(length);
        let colorants = "0 ".repeat(masked);
        let space = format!(
            "[/Separation/S/DeviceCMYK<</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]\
             /C1[0 1 0 0]/Of[{colorants}]>>]"
        );
        let mut objects = vec![
            (5, form(&own, &draws)),
            (12, format!("[{list}]")),
            (13, form(mask, "/M Do")),
            (14, image("").replace("/DeviceCMYK", &space)),
        ];
        let gray = image("/Alternates 12 0 R").replace("/DeviceCMYK", "/DeviceGray");
        objects.extend(many.clone().map(|id| (id, gray.clone())));
        let content = match masked {
            0 => "/X Do",
            _ => "q /M gs 0 0 5 5 re f Q /X Do",
        };
        let file = document(&page, content, &objects);
        let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
        let mut limits = Limits::default();
        limits.work = work;
        run(&mut doc, &plan(), &limits).map_or_else(|error| error.code, |_| String::new())
    };
    // Less than the items that the images go through, and more than all the rest.
    let (length, work) = (400, (many.len() * 400 / 2) as u64);
    assert_eq!(ends(length, 0, work), code::LIMIT);
    assert_eq!(ends(1, 0, work), "");
    assert_eq!(ends(length, 0, Limits::default().work), "");
    // Less than the values of the space for each image, and more than those for a few.
    assert_eq!(ends(1, 2000, 2000 * many.len() as u64 / 2), code::NOT_READY);
}

/// The pages of an image with alternates are gathered from all dictionaries: each name counts for
/// each `/Default*` of the pages that it is read for.
#[test]
fn pages_of_alternates_are_counted() {
    let (pages, names) = (60, 300);
    let ends = |more: &str| {
        let rgb = |more: &str| image(more).replace("/DeviceCMYK", "/DeviceRGB");
        let entries: String = (0..names).map(|name| format!("/I{name} 12 0 R")).collect();
        let kids: String = (0..pages).map(|at| format!("{} 0 R ", 20 + at)).collect();
        let mut objects = vec![
            (2, format!("<</Type/Pages/Kids[{kids}]/Count {pages}>>")),
            (11, format!("<<{entries}>>")),
            (12, rgb(more)),
            (14, rgb("")),
        ];
        objects.extend((0..pages).map(|at| {
            let space = format!("[/CalGray<</WhitePoint[.95 1 1.09]/Gamma {}>>]", at + 1);
            let page = format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R\
                 /Resources<</XObject 11 0 R/ColorSpace<</DefaultGray{space}>>>>>>"
            );
            (20 + at, page)
        }));
        let file = document("", "/I0 Do", &objects);
        let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
        let mut limits = Limits::default();
        limits.work = (pages * names * 2 / 3) as u64;
        run(&mut doc, &plan(), &limits).map_or_else(|error| error.code, |_| String::new())
    };
    assert_eq!(ends(""), "");
    assert_eq!(ends("/Alternates[<</Image 14 0 R>>]"), code::LIMIT);
}

/// Past the limit of work the run ends, also where the limit is passed on the way to what such a
/// form paints: no limit leaves the cell as one that no page shows.
#[test]
fn painted_past_the_limit_of_work() {
    let (shared, many) = ("/Resources 11 0 R", 20..320);
    let page = "/XObject<</F 5 0 R>>";
    let page = format!("{}/Resources<<{page}>>", stamp("/N 9 0 R/D 8 0 R"));
    let names: String = many.clone().map(|id| format!("/H{id} {id} 0 R")).collect();
    let draws: String = many.clone().map(|id| format!("/H{id} Do ")).collect();
    let names = format!("<</Pattern<</A 6 0 R/C 10 0 R>>/XObject<</G 7 0 R/H 12 0 R{names}>>>>");
    let mut objects = vec![
        (5, form(&format!("{DAMAGED}{shared}"), &fill("A"))),
        (6, tile(&format!("{STEPS}{shared}"), "/G Do")),
        (7, form(shared, &format!("/H Do {draws}"))),
        (8, form(shared, "/G Do")),
        (9, form("", "")),
        last_cell(),
        (11, names),
        (12, form(shared, &fill("C"))),
    ];
    objects.extend(many.clone().map(|id| (id, form("", ""))));
    let file = document(&page, "/F Do", &objects);
    let ends = |work: u64| {
        let mut doc =
            Document::open(Bytes::from(file.clone()), &OpenLimits::default()).expect("open");
        let mut limits = Limits::default();
        limits.work = work;
        let report = run(&mut doc, &plan(), &limits);
        report.map_or_else(|error| error.code, |_| format!("converted with {work}"))
    };
    // The first power of two that is enough to find the cell.
    let enough = (0..40).map(|power| 1 << power);
    let enough = enough.into_iter().find(|work| ends(*work) != code::LIMIT);
    let enough = enough.expect("a limit that is enough");
    assert_eq!(ends(enough), code::NOT_READY);
    // The forms take a unit each on that way.
    for work in (enough / 2..enough).step_by(many.len() / 3) {
        let end = ends(work);
        assert!(end == code::LIMIT || end == code::NOT_READY, "{end}");
    }
}

/// A cell of two pages whose `/Default*` differ, painted on the second by what the interpreter does
/// not run, is converted for one of them only: it is refused, whether the first page paints it or
/// only names it.
#[test]
fn painted_under_two_defaults() {
    let first =
        "/Pattern<</X 10 0 R>>/ColorSpace<</DefaultRGB[/CalRGB<</WhitePoint[.95 1 1.09]>>]>>";
    let page = format!("/Contents 4 0 R/Resources<<{first}>>");
    let own = "/Resources<</Pattern<</A 7 0 R/X 10 0 R>>>>";
    for (content, painted) in [(fill("X"), "X"), (String::new(), "A")] {
        let mut objects = vec![(10, tile(STEPS, "1 0 0 rg 0 0 5 5 re f"))];
        assert!(outcome(&page, &content, &objects).is_ok(), "{painted}");
        objects.extend([
            (2, "<</Type/Pages/Kids[3 0 R 6 0 R]/Count 2>>".to_string()),
            (5, form(&format!("{DAMAGED}{own}"), &fill(painted))),
            (
                6,
                format!(
                    "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 8 0 R\
                     /Resources<<{XOBJECT}>>>>"
                ),
            ),
            (7, tile(&format!("{STEPS}{own}"), &fill("X"))),
            (8, stream("", "/X Do")),
        ]);
        let places = outcome(&page, &content, &objects).expect_err(painted);
        assert!(
            places.iter().all(|at| at.starts_with("obj 10 0")),
            "{painted}: {places:?}"
        );
    }
}

/// A glyph of a soft mask keeps its source colours; painted by a page too, with a font that the
/// interpreter cannot read, it is refused.
#[test]
fn painted_beside_a_soft_mask() {
    let mask = "/Type/XObject/Subtype/Form/BBox[0 0 50 50]/Group<</S/Transparency/CS/DeviceGray>>";
    let states = "/ExtGState<</M<</SMask<</S/Luminosity/G 6 0 R>>>>>>";
    let objects = [
        (5, type3("", "")),
        (
            6,
            stream(
                &format!("{mask}/Resources<</Font<</S 8 0 R>>>>"),
                "BT /S 9 Tf (a) Tj ET",
            ),
        ),
        (7, stream("", &format!("9 0 d0 {INLINE}"))),
        (8, type3("/FontMatrix[.1 0 0 .1 0 0]", "")),
    ];
    let page = format!("/Contents 4 0 R/Resources<<{states}/Font<</X 5 0 R>>>>");
    let text = "/M gs BT /X 9 Tf (a) Tj ET";
    let places = outcome(&page, text, &objects).expect_err("glyph");
    assert!(
        places.iter().all(|at| at.starts_with("obj 7 0")),
        "{places:?}"
    );
}
