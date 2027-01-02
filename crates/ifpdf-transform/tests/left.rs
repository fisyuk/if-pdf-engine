//! A conversion leaves no object of the file in its source colours in silence: what a layer
//! that is off hides, and what no page shows.
use std::sync::Arc;

use ifpdf_color::{Intent, Profiles, transform_api};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Body, Bytes, Document, Limits as OpenLimits, Name, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, ColorTarget, ImageEncode, Limits, Model, Plan, Report, Sources, code, run,
};

/// A document of `objects` by number; the catalog is 1, the pages 2, the page 3 with the content 4.
fn document(catalog: &str, page: &str, content: &str, objects: &[(usize, String)]) -> Vec<u8> {
    let mut all = vec![
        format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R{page}>>"),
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

fn plan(model: Option<Model>, black: bool) -> Plan {
    let builtin = Profiles::builtin();
    let mut plan = Plan::default();
    if let Some(model) = model {
        let cmyk: Arc<[u8]> = transform_api::output(&builtin).to_vec().into();
        let rgb: Arc<[u8]> = Arc::from(transform_api::rgb(&builtin));
        let gray = Arc::from(transform_api::gray(&builtin));
        let sources = Sources::new(gray, rgb.clone(), cmyk.clone());
        let mut target = ColorTarget::new(if model == Model::Cmyk { cmyk } else { rgb }, sources);
        target.model = model;
        target.image_encode = Some(ImageEncode::Flate);
        plan.colors = Some(target);
    }
    if black {
        plan.black = Some(BlackPaint {
            text: true,
            vector: false,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: builtin,
        });
    }
    plan
}

/// The file after `plan`.
fn written(name: &str, file: Vec<u8>, plan: &Plan) -> Vec<u8> {
    let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
    run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let saved = doc.save(&SaveOptions::default()).expect("save");
    saved.bytes.to_vec()
}

/// The state of a layer is the reader's choice: what it hides is converted as if it were shown, by
/// every way the interpreter enters it.
#[test]
fn layer_off_as_on() {
    let hidden = |content: &str| format!("/OC /O BDC {content} EMC");
    let layer = "/Properties<</O 40 0 R>>";
    let paint = "0 1 0 0 k 0 0 5 5 re f q 9 0 0 9 0 0 cm /I Do Q";
    let own = "/Resources<</XObject<</I 6 0 R>>>>";
    let resources = |more: &str| format!("/Resources<<{layer}{more}>>");
    let stamp = |content: &str, more: &str| {
        let page = "/Annots[<</Type/Annot/Subtype/Stamp/OC 40 0 R/F 4/Rect[20 20 170 70]\
                    /AP<</N 5 0 R>>>>]";
        (page.to_string(), String::new(), form(more, content))
    };
    let tile = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 9/YStep 9";
    let spot = "[/Separation/Spot/DeviceCMYK<</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]\
                /C1[.9 .2 .1 .3]>>]";
    let shading = "<</ShadingType 2/ColorSpace/DeviceCMYK/Coords[0 0 9 0]/Function<</FunctionType 2\
                   /Domain[0 1]/N 1/C0[0 0 0 0]/C1[.9 .2 .1 .3]>>>>";
    let text = "/Resources<</Font<</H<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>";
    let rgb = plan(Some(Model::Rgb), false);
    let rows = [
        (
            "tiling pattern",
            (
                resources("/Pattern<</P 5 0 R>>"),
                hidden("/Pattern cs /P scn 0 0 99 99 re f"),
                stream(&format!("{tile}{own}"), paint),
            ),
            &rgb,
        ),
        (
            "Type 3 text",
            (
                resources("/Font<</T 5 0 R>>"),
                hidden("BT /T 9 Tf (a) Tj ET"),
                format!(
                    "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]\
                     /FirstChar 97/LastChar 97/Widths[9]/Encoding<</Differences[97/a]>>\
                     /CharProcs<</a 7 0 R>>{own}>>"
                ),
            ),
            &rgb,
        ),
        (
            "form",
            (
                "/Resources<</XObject<</F 5 0 R>>>>".to_string(),
                "/F Do".to_string(),
                form(
                    &format!(
                        "/OC 40 0 R/Resources<</ColorSpace<</C {spot}>>/Shading<</S {shading}>>>>"
                    ),
                    "/C cs 1 scn 0 0 5 5 re f /S sh",
                ),
            ),
            &rgb,
        ),
        (
            "image",
            (
                "/Resources<</XObject<</I 5 0 R>>>>".to_string(),
                "q 9 0 0 9 0 0 cm /I Do Q".to_string(),
                image("/OC 40 0 R"),
            ),
            &rgb,
        ),
        ("stamp", stamp(paint, own), &rgb),
        (
            "stamp, black text",
            stamp("0 1 0 0 k BT /H 9 Tf (a) Tj ET 0 0 5 5 re f", text),
            &plan(Some(Model::Cmyk), true),
        ),
        (
            "stamp, black text alone",
            stamp("0 1 0 0 k BT /H 9 Tf (a) Tj ET 0 0 5 5 re f", text),
            &plan(None, true),
        ),
    ];
    for (name, (page, content, object), plan) in rows {
        let file = |state: &str| {
            document(
                &format!("/OCProperties<</OCGs[40 0 R]/D<<{state}[40 0 R]>>>>"),
                &page,
                &content,
                &[
                    (5, object.clone()),
                    (6, image("")),
                    (7, stream("", &format!("9 0 d0 {paint}"))),
                    (40, "<</Type/OCG/Name(layer)>>".to_string()),
                ],
            )
        };
        let (off, on) = (
            written(name, file("/OFF"), plan),
            written(name, file("/ON "), plan),
        );
        // The state itself apart: `/OFF` and `/ON ` may be written anew with the catalog.
        let text = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes).replace("/OFF", "/ON ");
            text.split("trailer").next().unwrap_or_default().to_string()
        };
        assert_eq!(text(&off), text(&on), "{name}");
        let kept = written(name, file("/ON "), &Plan::default());
        assert_ne!(on, kept, "{name}: nothing converted");
    }
}

/// T4: one stream as different parts of `/Contents`: its operators are edited once, as in a file
/// where it stands once. Two results of one operator refuse the file with both places.
#[test]
fn one_stream_in_two_parts() {
    let open = |first: &str, contents: [&str; 2], shared: &str| {
        let page = "/Resources<</Font<</H<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>";
        let kid = |contents: &str| {
            format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents[{contents}]{page}>>")
        };
        let file = document(
            "",
            "",
            shared,
            &[
                (2, "<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>".to_string()),
                (3, kid(contents[0])),
                (5, kid(contents[1])),
                (6, stream("", first)),
            ],
        );
        Document::open(Bytes::from(file), &OpenLimits::default()).expect("open")
    };
    let shared = |doc: &Document| -> Vec<String> {
        operators(doc, OpTarget::Stream(ObjId::new(4, 0)))
            .expect("operators")
            .iter()
            .map(|op| format!("{:?} {}", op.operands, String::from_utf8_lossy(&op.name)))
            .collect()
    };
    let rgb = plan(Some(Model::Rgb), false);
    let mut vector = plan(Some(Model::Rgb), true);
    if let Some(black) = &mut vector.black {
        (black.text, black.vector) = (false, true);
    }
    let paint = "0 1 0 0 k 0 0 5 5 re f";
    let black = "0 0 0 1 k 0 0 5 5 re f BT /H 9 Tf (a) Tj ET 1 0 0 0 k 0 0 5 5 re f";
    for (name, contents, content, plan) in [
        ("second part", ["4 0 R", "6 0 R 4 0 R"], paint, &rgb),
        ("twice", ["4 0 R 4 0 R", "6 0 R"], paint, &rgb),
        ("black vector", ["4 0 R", "6 0 R 4 0 R"], black, &vector),
    ] {
        let mut doc = open("q Q", contents, content);
        run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut once = open("q Q", ["4 0 R", "6 0 R"], content);
        let before = shared(&once);
        run(&mut once, plan, &Limits::default()).expect(name);
        assert_eq!(shared(&doc), shared(&once), "{name}");
        assert_ne!(shared(&doc), before, "{name}: nothing converted");
    }
    let mut doc = open("/AbsoluteColorimetric ri", ["4 0 R", "6 0 R 4 0 R"], paint);
    let save = |doc: &Document| doc.save(&SaveOptions::default()).expect("save").bytes;
    let before = save(&doc);
    let error = run(&mut doc, &rgb, &Limits::default()).expect_err("two intents");
    assert_eq!(error.code, code::CONTEXT, "{error}");
    assert_eq!(
        error.places,
        ["obj 4 0 part 0 offset 0", "obj 4 0 part 1 offset 0"]
    );
    assert_eq!(save(&doc), before, "the document is changed");
}

/// T7: `/UseBlackPtComp` decides over the plan, for every kind of result and for the ones that are
/// kept: `ON` as the plan with compensation, `OFF` as the plan without it. A key that no reader
/// knows, of the same length, stands for no key.
#[test]
fn black_point_key() {
    const NO_KEY: &str = "/XseBlackPtComp/ON";
    const ON: &str = "/UseBlackPtComp/ON";
    const OFF: &str = "/UseBlackPtComp/OFF";
    const ABSOLUTE: &str = "/RI/AbsoluteColorimetric";
    let spot = "[/Separation/Spot/DeviceRGB<</FunctionType 2/Domain[0 1]/N 1/C0[1 1 1]\
                /C1[.02 .02 .02]>>]";
    let shading = "<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 9 0]/Function<</FunctionType 2\
                   /Domain[0 1]/N 1/C0[1 1 1]/C1[.02 .02 .02]>>>>";
    let sample = "/Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8\
                  /ColorSpace/DeviceRGB/Filter/ASCIIHexDecode";
    // The state of the paints, by the `/ExtGState` of the page (`G`, `H`) and of the pattern.
    let file = |content: &str, g: &str, h: &str, pattern: &str| {
        let page = format!(
            "/Resources<</ExtGState<</G<<{g}>>/H<<{h}>>>>/XObject<</I 5 0 R>>/Shading<</S 6 0 R>>\
             /ColorSpace<</C 8 0 R>>/Pattern<</P 7 0 R>>>>"
        );
        let objects = [
            (5, stream(sample, "050505>")),
            (6, shading.to_string()),
            (
                7,
                format!("<</PatternType 2/Shading 6 0 R/ExtGState<<{pattern}>>>>"),
            ),
            (8, spot.to_string()),
        ];
        document("", &page, content, &objects)
    };
    let convert = |file: Vec<u8>, bpc: bool, intent: Option<Intent>| {
        let mut plan = plan(Some(Model::Cmyk), false);
        if let Some(target) = &mut plan.colors {
            (target.bpc, target.intent) = (bpc, intent);
        }
        let mut doc = Document::open(Bytes::from(file), &OpenLimits::default()).expect("open");
        run(&mut doc, &plan, &Limits::default())
            .map(|_| doc.save(&SaveOptions::default()).expect("save").bytes)
    };
    // The keys apart, as they stay in the file, and the white space of a dictionary written anew.
    let same = |name: &str, a: &[u8], b: &[u8], equal: bool| {
        let text = |bytes: &[u8]| {
            let mut text: String = (bytes.iter().filter(|b| !b" \n".contains(b)))
                .map(|b| char::from(*b))
                .collect();
            for key in [NO_KEY, ON, OFF, ABSOLUTE, "/XX/AbsoluteColorimetric"] {
                text = text.replace(key, "");
            }
            text.split("xref").next().unwrap_or_default().to_string()
        };
        assert_eq!(text(a) == text(b), equal, "{name}");
    };
    let rows = [
        ("operator", ".02 .02 .02 rg 0 0 5 5 re f"),
        ("image", "q 9 0 0 9 0 0 cm /I Do Q"),
        ("separation", "/C cs 1 scn 0 0 5 5 re f"),
        ("shading", "/S sh"),
        ("pattern", "/Pattern cs /P scn 0 0 5 5 re f"),
    ];
    for (name, paint) in rows {
        let once = |key: &str, bpc: bool, intent: Option<Intent>| {
            let content = format!("/G gs {paint}");
            let file = match name {
                "pattern" => file(&content, "", "", key),
                _ => file(&content, key, "", ""),
            };
            convert(file, bpc, intent).unwrap_or_else(|e| panic!("{name} {key}: {e}"))
        };
        let with = once(NO_KEY, true, None);
        let without = once(NO_KEY, false, None);
        same(name, &with, &without, false);
        same(name, &once(ON, false, None), &with, true);
        same(name, &once(OFF, true, None), &without, true);
        // Under AbsoluteColorimetric the key is as OFF.
        let absolute = once(&format!("{ABSOLUTE}{OFF}"), true, None);
        same(
            name,
            &once(&format!("{ABSOLUTE}{ON}"), true, None),
            &absolute,
            true,
        );
        // The intent of the state, or that of the plan.
        let plan = once(
            "/XX/AbsoluteColorimetric",
            true,
            Some(Intent::AbsoluteColorimetric),
        );
        same(name, &absolute, &plan, true);
        if name == "pattern" {
            continue;
        }
        // Two states in one file; without the key first, since a state stays in force.
        let twice = |g: &str, h: &str| {
            let content = format!("/G gs {paint} /H gs {paint}");
            convert(file(&content, g, h, ""), true, None)
        };
        let one = twice(NO_KEY, NO_KEY).expect(name);
        same(name, &twice(NO_KEY, ON).expect(name), &one, true);
        let absolute = twice(&format!("{ABSOLUTE}{NO_KEY}"), &format!("{ABSOLUTE}{OFF}"));
        same(
            name,
            &absolute.expect(name),
            &twice(ABSOLUTE, ABSOLUTE).expect(name),
            true,
        );
        match (name, twice(ON, OFF)) {
            // A setting for each, or a version of the space for each.
            ("operator" | "separation", both) => same(name, &both.expect(name), &one, false),
            (_, both) => assert_eq!(both.expect_err(name).code, code::CONTEXT, "{name}"),
        }
    }
}

const TILE: &str = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 9\
                    /YStep 9";
const SPOT: &str = "[/Separation/Spot/DeviceCMYK<</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]\
                    /C1[.9 .2 .1 .3]>>]";

fn type3(procs: &str, more: &str) -> String {
    format!(
        "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]/FirstChar 97\
         /LastChar 97/Widths[9]/Encoding<</Differences[97/a]>>/CharProcs<<{procs}>>{more}>>"
    )
}

/// The object `num` as it is written: its dictionary, then the operators of a content.
fn object(doc: &Document, num: u32) -> String {
    let id = ObjId { num, r#gen: 0 };
    let Some(parsed) = doc.get(id).expect("get") else {
        return "null".to_string();
    };
    match &parsed.body {
        Body::Stream(stream) => {
            let mut text = show(&Object::Dict(stream.dict.clone()));
            if stream.dict.get(b"Subtype").and_then(Object::as_name) != Some(b"Image") {
                for op in operators(doc, OpTarget::Stream(id)).expect("operators") {
                    let name = String::from_utf8_lossy(&op.name).into_owned();
                    let operands = op.operands.iter().map(show).collect::<String>();
                    text.push_str(&format!("{operands} {name}"));
                }
            }
            text
        }
        Body::Object(object) => show(object),
    }
}

fn show(object: &Object) -> String {
    match object {
        Object::Name(name) => format!(" /{}", String::from_utf8_lossy(name.as_bytes())),
        Object::Array(items) => format!(" [{}]", items.iter().map(show).collect::<String>()),
        Object::Dict(dict) => {
            let entry = |(key, value): (&Name, &Object)| {
                format!(
                    " /{}{}",
                    String::from_utf8_lossy(key.as_bytes()),
                    show(value)
                )
            };
            format!(" <<{}>>", dict.iter().map(entry).collect::<String>())
        }
        other => format!(" {other:?}"),
    }
}

/// Whether a stream still has a paint in DeviceCMYK.
fn cmyk(text: &str) -> bool {
    text.contains(" k") || text.contains("DeviceCMYK")
}

fn open(file: Vec<u8>) -> Document {
    Document::open(Bytes::from(file), &OpenLimits::default()).expect("open")
}

/// The streams that the second warning names.
fn kept(report: &Report) -> Vec<String> {
    let found = report
        .warnings
        .iter()
        .find(|w| w.message.starts_with("not converted in full"));
    let places = found.map(|w| w.places.clone()).unwrap_or_default();
    assert_eq!(places.len(), report.uncalled_kept, "{report}");
    assert!(found.is_none_or(|w| w.code == code::UNCALLED), "{report}");
    places
}

/// T2: what no page shows is converted in full, or stays as written and is named; it refuses no
/// file. Rows: the object, the page and its content, the objects from 5, those that lose
/// DeviceCMYK, and those that stay as written and are named.
#[test]
fn unshown_converted_or_named() {
    let paint = "0 1 0 0 k 0 0 5 5 re f /I Do";
    let own = "/Resources<</XObject<</I 6 0 R>>>>";
    let spot = format!("/Resources<</ColorSpace<</CS0 {SPOT}>>>>");
    let set = "/CS0 cs 1 scn 0 0 5 5 re f";
    let pattern = "/Resources<</Pattern<</P 5 0 R>>>>";
    let font = "/Resources<</Font<</T 5 0 R>>>>";
    let draw = "/Resources<</XObject<</F 5 0 R>>>>";
    let base = "/Resources<</XObject<</B 5 0 R>>>>";
    let flat = |dict: &str, content: &str| {
        let dict = format!("/Type/XObject/Subtype/Form/BBox[0 5 50 5]{dict}");
        stream(&dict, content)
    };
    let annot =
        |more: &str| format!("/Annots[<</Type/Annot/Subtype/Stamp/F 4/Rect[20 20 70 70]{more}>>]");
    let broken = image("").replace("/Width 1", "/Width 1/DecodeParms 3/Filter/JPXDecode");
    let broken = broken.replace("/Filter/ASCIIHexDecode", "");
    let axial = |space: &str| {
        format!(
            "<</PatternType 2/Shading<</ShadingType 2/ColorSpace {space}/Coords[0 0 9 0]/Function\
             <</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]/C1[0 1 0 0]>>>>>>"
        )
    };
    let shading = "<</ShadingType 2/ColorSpace/DeviceCMYK/Coords[0 0 9 0]/Function\
                   <</FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]/C1[0 1 0 0]>>>>"
        .to_string();
    type Row = (
        &'static str,
        (String, String),
        &'static str,
        Vec<(usize, String)>,
        Vec<u32>,
        Vec<u32>,
    );
    let row = |catalog: &str, page: &str| (catalog.to_string(), page.to_string());
    let rows: Vec<Row> = vec![
        (
            "pattern",
            row("", pattern),
            "",
            vec![(5, stream(&format!("{TILE}{own}"), paint)), (6, image(""))],
            vec![5, 6],
            vec![],
        ),
        (
            "glyph",
            row("", font),
            "",
            vec![
                (5, type3("/a 7 0 R", own)),
                (6, image("")),
                (7, stream("", &format!("9 0 d0 {paint}"))),
            ],
            vec![6, 7],
            vec![],
        ),
        (
            "glyph of a font in a graphics state",
            row("", "/Resources<</ExtGState<</G<</Font[5 0 R 9]>>>>>>"),
            "",
            vec![
                (5, type3("/a 7 0 R", own)),
                (6, image("")),
                (7, stream("", &format!("9 0 d0 {paint}"))),
            ],
            vec![6, 7],
            vec![],
        ),
        (
            "shading pattern",
            row("", pattern),
            "",
            vec![(5, axial("/DeviceCMYK"))],
            vec![],
            vec![5],
        ),
        (
            "shading pattern in a space that stays",
            row("", pattern),
            "",
            vec![(
                5,
                axial("/DeviceRGB")
                    .replace("0 0 0 0", "0 0 0")
                    .replace("0 1 0 0", "0 1 0"),
            )],
            vec![],
            vec![],
        ),
        (
            "called form",
            row("", draw),
            "/F Do",
            vec![(5, flat("", "0 1 0 0 k 0 0 5 5 re f"))],
            vec![5],
            vec![],
        ),
        (
            "stamp",
            row("", &annot("/AP<</N 5 0 R>>")),
            "",
            vec![(5, flat("", "0 1 0 0 k 0 0 5 5 re f"))],
            vec![5],
            vec![],
        ),
        (
            "icon",
            row("", &annot("/MK<</I 5 0 R>>")),
            "",
            vec![(5, form("", "0 1 0 0 k 0 0 5 5 re f"))],
            vec![5],
            vec![],
        ),
        (
            "alternate",
            row("", base),
            "q 9 0 0 9 0 0 cm /B Do Q",
            vec![(5, image("/Alternates[<</Image 6 0 R>>]")), (6, image(""))],
            vec![5, 6],
            vec![],
        ),
        (
            "pattern of a spot",
            row("", pattern),
            "",
            vec![(5, stream(&format!("{TILE}{spot}"), set))],
            vec![5],
            vec![],
        ),
        (
            "pattern of an unreadable image",
            row("", pattern),
            "",
            vec![
                (5, stream(&format!("{TILE}{own}"), paint)),
                (6, broken.clone()),
            ],
            vec![],
            vec![5],
        ),
        (
            "glyph with a space of its font",
            row("", font),
            "",
            vec![
                (5, type3("/a 7 0 R", &spot)),
                (7, stream("", &format!("9 0 d0 {set}"))),
            ],
            vec![5],
            vec![],
        ),
        (
            "called form of a spot",
            row("", draw),
            "/F Do",
            vec![(5, flat(&spot, set))],
            vec![5],
            vec![],
        ),
        (
            "template",
            row("/Names<</Templates<</Names[(a) 5 0 R]>>>>", ""),
            "",
            vec![
                (
                    5,
                    "<</Type/Template/MediaBox[0 0 9 9]/Contents 6 0 R>>".to_string(),
                ),
                (6, stream("", "0 1 0 0 k 0 0 5 5 re f")),
            ],
            vec![],
            vec![5],
        ),
        (
            "unreadable alternate",
            row("", base),
            "q 9 0 0 9 0 0 cm /B Do Q",
            vec![(5, image("/Alternates[<</Image 6 0 R>>]")), (6, broken)],
            vec![5],
            vec![6],
        ),
        (
            "/D without /Resources",
            row("", &annot("/AP<</N 6 0 R/D 5 0 R>>")),
            "",
            vec![
                (5, form("", "/CS0 cs 1 scn 0 0 5 5 re f")),
                (6, form("", "")),
            ],
            vec![],
            vec![5],
        ),
        (
            "nested",
            row(
                "",
                "/Resources<</XObject<</F 5 0 R>>/Pattern<</P 6 0 R/Q 8 0 R>>>>",
            ),
            "/AbsoluteColorimetric ri /F Do",
            vec![
                (5, form("", "0 1 0 0 k 0 0 5 5 re f")),
                (
                    6,
                    stream(
                        &format!("{TILE}/Resources<</XObject<</F 5 0 R>>>>"),
                        "0 1 0 0 k 0 0 5 5 re f /F Do",
                    ),
                ),
                (7, form("", "0 1 0 0 k 0 0 7 7 re f")),
                (
                    8,
                    stream(
                        &format!("{TILE}/Resources<</XObject<</G 7 0 R>>>>"),
                        "/G Do /AbsoluteColorimetric ri /G Do",
                    ),
                ),
            ],
            vec![5, 6],
            vec![8],
        ),
        (
            "repeat",
            (
                String::new(),
                format!(
                    "/Resources<</XObject<</B 5 0 R>>/Pattern<</P 8 0 R>>>>{}",
                    annot("/AP<</D 9 0 R>>")
                ),
            ),
            "q 9 0 0 9 0 0 cm /B Do Q",
            vec![
                (
                    5,
                    image("/SMask 7 0 R")
                        .replace("DeviceCMYK", "DeviceRGB")
                        .replace("10203040", "102030  "),
                ),
                (6, image("/SMask 7 0 R")),
                (
                    7,
                    image("/Matte[0 0 0 0]")
                        .replace("DeviceCMYK", "DeviceGray")
                        .replace("10203040", "80      "),
                ),
                (8, stream(&format!("{TILE}{own}"), paint)),
                (9, form("", "0 1 0 0 k 0 0 5 5 re f")),
            ],
            // The fault is of the try: the appearance is not held for it.
            vec![9],
            vec![8],
        ),
        (
            // A shading and a tint function are written once: the page has them first.
            "one way",
            row(
                "",
                "/Resources<</XObject<</B 7 0 R>>/Shading<</S 6 0 R>>\
                 /Pattern<</A 5 0 R/B 9 0 R/C 10 0 R>>>>",
            ),
            "q /AbsoluteColorimetric ri /S sh Q q 9 0 0 9 0 0 cm /B Do Q",
            vec![
                (
                    5,
                    stream(
                        &format!("{TILE}/Resources<</Shading<</S 6 0 R>>>>"),
                        "/S sh",
                    ),
                ),
                (6, shading),
                (
                    7,
                    image("")
                        .replace("/ColorSpace/DeviceCMYK", "/ColorSpace 8 0 R")
                        .replace("10203040", "80      "),
                ),
                (8, SPOT.to_string()),
                (
                    9,
                    stream(
                        &format!("{TILE}/Resources<</ColorSpace<</CS0 8 0 R>>>>"),
                        &format!("/AbsoluteColorimetric ri {set}"),
                    ),
                ),
                (10, stream(TILE, "0 1 0 0 k 0 0 5 5 re f")),
            ],
            // 6 and 8 stay for the two, the page has copies.
            vec![10],
            vec![5, 9],
        ),
        (
            "cell and the shading pattern that it paints",
            row("", "/Resources<</Pattern<</P 5 0 R/S 6 0 R>>>>"),
            "",
            vec![
                (
                    5,
                    stream(
                        &format!("{TILE}/Resources<</Pattern<</S 6 0 R>>>>"),
                        "/Pattern cs /S scn 0 0 5 5 re f",
                    ),
                ),
                (6, axial("/DeviceCMYK")),
            ],
            vec![6],
            vec![],
        ),
    ];
    for (name, (catalog, page), content, objects, converted, named) in rows {
        let file = document(&catalog, &page, content, &objects);
        let (source, mut doc) = (open(file.clone()), open(file));
        let report = run(&mut doc, &plan(Some(Model::Rgb), false), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let places: Vec<String> = named.iter().map(|num| format!("obj {num} 0")).collect();
        assert_eq!(kept(&report), places, "{name}: {report}");
        for num in converted {
            assert!(cmyk(&object(&source, num)), "{name}: {num}");
            assert!(!cmyk(&object(&doc, num)), "{name}: {}", object(&doc, num));
        }
        for num in named {
            assert_eq!(object(&doc, num), object(&source, num), "{name}: {num}");
        }
    }
    // Two shading patterns written in `/Pattern`, one painted: the object that holds the other is
    // named, the page or the dictionary.
    let one = axial("/DeviceCMYK");
    let both = format!("<</A {one}/B {}>>", one.replace("0 1 0 0", "1 0 0 0"));
    for (holder, value, objects) in [
        (3, both.as_str(), vec![]),
        (5, "5 0 R", vec![(5, both.clone())]),
    ] {
        let run = |content: &str| {
            let page = format!("/Resources<</Pattern {value}>>");
            let mut doc = open(document("", &page, content, &objects));
            let report = run(&mut doc, &plan(Some(Model::Rgb), false), &Limits::default());
            let left = object(&doc, holder).matches("DeviceCMYK").count();
            (kept(&report.expect("direct")), left)
        };
        let paint = |name: &str| format!("/Pattern cs /{name} scn 0 0 5 5 re f ");
        let place = format!("obj {holder} 0");
        assert_eq!(run(&paint("A")), (vec![place], 1));
        assert_eq!(run(&(paint("A") + &paint("B"))), (vec![], 0));
    }
    // The page's intent decides for the form that it paints.
    let absolute = |pattern: &str| {
        let page = format!("/Resources<</XObject<</F 5 0 R>>{pattern}>>");
        let form = form("", "0 1 0 0 k 0 0 5 5 re f");
        let tile = stream(
            &format!("{TILE}/Resources<</XObject<</F 5 0 R>>>>"),
            "/F Do",
        );
        let objects = [(5, form), (6, tile)];
        let file = document("", &page, "/AbsoluteColorimetric ri /F Do", &objects);
        let mut doc = open(file);
        run(&mut doc, &plan(Some(Model::Rgb), false), &Limits::default()).expect("nested");
        object(&doc, 5)
    };
    assert_eq!(absolute("/Pattern<</P 6 0 R>>"), absolute(""));
    // A glyph with `d1` sets no colour.
    let glyph = [
        (5, type3("/a 7 0 R", "")),
        (7, stream("", "9 0 0 0 9 9 d1 0 1 0 0 k 0 0 5 5 re f")),
    ];
    let file = document("", font, "", &glyph);
    let (source, mut doc) = (open(file.clone()), open(file));
    let report = run(&mut doc, &plan(Some(Model::Rgb), false), &Limits::default()).expect("d1");
    assert_eq!(kept(&report), Vec::<String>::new());
    assert_eq!(object(&doc, 7), object(&source, 7));
}

/// T2: a stream that stays as written finds what it found, at any depth, though the page shares its
/// `/Resources`; a converted one draws the copies of the page.
#[test]
fn named_stream_keeps_its_originals() {
    let builtin = Profiles::builtin();
    let icc: String = (transform_api::rgb(&builtin).iter())
        .map(|b| format!("{b:02x}"))
        .collect();
    let set = "/CS0 cs 1 0 0 sc 0 0 5 5 re f";
    let shared = "/Resources 5 0 R";
    let objects = [
        (
            5,
            "<</ColorSpace<</CS0[/ICCBased 6 0 R]>>/XObject<</F 7 0 R>>\
             /Pattern<</P 8 0 R/Q 9 0 R>>>>"
                .to_string(),
        ),
        (6, stream("/N 3/Filter/ASCIIHexDecode", &format!("{icc}>"))),
        (7, form(shared, set)),
        // The unfound name leaves this one as written.
        (
            8,
            stream(&format!("{TILE}{shared}"), &format!("{set} /F Do /X Do")),
        ),
        (
            9,
            stream(&format!("{TILE}{shared}"), "0 1 0 rg 0 0 5 5 re f /F Do"),
        ),
    ];
    let file = document("", shared, "/F Do", &objects);
    let (source, mut doc) = (open(file.clone()), open(file));
    let report = run(
        &mut doc,
        &plan(Some(Model::Cmyk), false),
        &Limits::default(),
    )
    .expect("run");
    assert_eq!(kept(&report), ["obj 8 0"], "{report}");
    for num in [5, 7, 8] {
        assert_eq!(object(&doc, num), object(&source, num), "{num}: {report}");
    }
    // The page and the converted pattern: a copy of the resources, and in it one of the form.
    let entry = |object: &Object, path: &[&[u8]]| {
        let mut at = object.clone();
        for key in path {
            let dict = ifpdf_content::edit::resolve_dict(&doc, &at).expect("dict");
            at = dict.and_then(|dict| dict.get(key).cloned()).expect("entry");
        }
        at
    };
    let at = |num: u32, path: &[&[u8]]| entry(&Object::Ref(ObjId { num, r#gen: 0 }), path);
    let page = at(3, &[b"Resources", b"XObject", b"F"]);
    assert_ne!(page, Object::Ref(ObjId { num: 7, r#gen: 0 }));
    let copy = object(&doc, page.as_ref_id().expect("a form").num);
    assert_ne!(copy, object(&source, 7));
    let painted = doc
        .get(ObjId { num: 9, r#gen: 0 })
        .expect("get")
        .expect("pattern");
    let Body::Stream(painted) = &painted.body else {
        panic!("a pattern")
    };
    let resources = painted.dict.get(b"Resources").expect("resources");
    assert_eq!(entry(resources, &[b"XObject", b"F"]), page);
    assert!(object(&doc, 9).contains(" k"));
}

/// T2: past the share of the work, or of the memory, a stream stays as written and is named.
#[test]
fn unshown_within_the_limits() {
    // Large beside the records of a walk, and noise, so Flate does not make it small.
    let samples = ifpdf_cos::testing::noise(4 * 64 * 64, 255, 7);
    let hex: String = samples.iter().map(|byte| format!("{byte:02x}")).collect();
    let image = stream(
        "/Type/XObject/Subtype/Image/Width 64/Height 64/BitsPerComponent 8\
         /ColorSpace/DeviceCMYK/Filter/ASCIIHexDecode",
        &format!("{hex}>"),
    );
    let own = "/Resources<</XObject<</I 6 0 R>>>>";
    let page = "/Resources<</Pattern<</P 5 0 R>>>>";
    let file = |content: &str| {
        let objects = [
            (5, stream(&format!("{TILE}{own}"), content)),
            (6, image.clone()),
        ];
        open(document("", page, "", &objects))
    };
    let long = "0 1 0 0 k 0 0 5 5 re f ".repeat(100);
    let with = |content: &str, work: Option<u64>, memory: Option<usize>| {
        let mut limits = Limits::default();
        limits.work = work.unwrap_or(limits.work);
        limits.memory = memory.unwrap_or(limits.memory);
        let report = run(&mut file(content), &plan(Some(Model::Rgb), false), &limits);
        kept(&report.unwrap_or_else(|e| panic!("{work:?} {memory:?}: {e}")))
    };
    assert_eq!(with(&long, None, None), Vec::<String>::new());
    // The walk alone is 300 operators, and it is made twice in half of the work.
    assert_eq!(with(&long, Some(900), None), ["obj 5 0"]);
    assert_eq!(with("/I Do", None, Some(8_000)), ["obj 5 0"]);
    // The walk of each glyph reads the names of its font again: ten glyphs with 1000 names.
    let glyphs = |names: usize| {
        let procs: String = (0..10).map(|i| format!("/g{i} {} 0 R", 6 + i)).collect();
        let states: String = (0..names).map(|i| format!("/K{i} 0")).collect();
        let more = format!("/Resources<</ExtGState<<{states}>>>>");
        let mut objects = vec![(5, type3(&procs, &more))];
        objects.extend((0..10).map(|i| (6 + i, stream("", "9 0 d0 0 1 0 0 k 0 0 5 5 re f"))));
        let mut doc = open(document(
            "",
            "/Resources<</Font<</F 5 0 R>>>>",
            "",
            &objects,
        ));
        let mut limits = Limits::default();
        limits.work = 10_000;
        let report = run(&mut doc, &plan(Some(Model::Rgb), false), &limits).expect("run");
        kept(&report).len()
    };
    assert_eq!(glyphs(1), 0);
    assert!(glyphs(1000) > 0);
    // Room for one of two images: a converted one is 12,288 samples.
    let page = "/Resources<</Pattern<</P 5 0 R/Q 7 0 R>>>>";
    let tile = |image: u32| {
        let own = format!("{TILE}/Resources<</XObject<</I {image} 0 R>>>>");
        stream(&own, "/I Do")
    };
    let objects = [(5, tile(6)), (6, image.clone()), (7, tile(8)), (8, image)];
    let mut two = open(document("", page, "", &objects));
    let mut limits = Limits::default();
    limits.memory = 20_000;
    let report = run(&mut two, &plan(Some(Model::Rgb), false), &limits).expect("one of two");
    assert_eq!(kept(&report), ["obj 7 0"], "{report}");
}

/// The records of a try count in it: past the memory the stream stays as written, and the run
/// goes on to the next one, which has the whole room again.
#[test]
fn records_of_a_try_stay_in_it() {
    let tile = stream(
        &format!("{TILE}/Resources<<>>"),
        &"0 1 0 0 k ".repeat(10_000),
    );
    let light = stream(&format!("{TILE}/Resources<<>>"), "0 1 0 0 k 0 0 5 5 re f");
    let page = "/Resources<</Pattern<</P 5 0 R/Q 6 0 R>>>>";
    let with = |memory: usize| {
        let mut limits = Limits::default();
        limits.memory = memory;
        let mut doc = open(document(
            "",
            page,
            "",
            &[(5, tile.clone()), (6, light.clone())],
        ));
        kept(&run(&mut doc, &plan(Some(Model::Rgb), false), &limits).expect("run"))
    };
    assert_eq!(with(1 << 30), Vec::<String>::new());
    assert_eq!(with(2 << 20), ["obj 5 0"]);
}
