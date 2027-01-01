//! A conversion leaves out the forms and images that nothing paints, converts what a `Do` names or
//! another object refers to, and leaves the masks as written. The documents are those of the
//! measure `uncalled`: every form paints a rectangle of its own width, every image has its own
//! `/Width`.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::{Profiles, transform_api};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Body, Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, ColorTarget, ImageEncode, Limits, Model, Plan, Report, Sources, code, run,
};

const CMYK: &str = "0 1 0 0 k";
const MASK: &str = "0 0 0 1 k";
const GROUP: &str = "/Group<</S/Transparency/CS/DeviceCMYK>>";
const LAYER: &str = "/OCProperties<</OCGs[40 0 R]/D<</OFF[40 0 R]>>>>";

/// A document by object numbers; `apart`: every `/Resources` and `/XObject` is an object of its own.
struct Pdf {
    objects: BTreeMap<u32, String>,
    apart: bool,
}

impl Pdf {
    fn new(apart: bool) -> Pdf {
        let mut objects = BTreeMap::new();
        objects.insert(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string());
        Pdf { objects, apart }
    }

    fn add(&mut self, num: u32, body: impl Into<String>) {
        self.objects.insert(num, body.into());
    }

    fn entry(&mut self, key: &str, entries: &str) -> String {
        if !self.apart {
            return format!("{key}<<{entries}>>");
        }
        let num = 1000 + self.objects.len() as u32;
        self.add(num, format!("<<{entries}>>"));
        format!("{key} {num} 0 R")
    }

    /// `/Resources` with the XObjects `names` (`/A 5 0 R …`) and the entries `more`.
    fn resources(&mut self, names: &str, more: &str) -> String {
        let named = match names {
            "" => String::new(),
            names => self.entry("/XObject", names),
        };
        self.entry("/Resources", &format!("{named}{more}"))
    }

    fn page(&mut self, catalog: &str, content: &str, names: &str, more: &str, page: &str) {
        let resources = self.resources(names, more);
        self.add(1, format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"));
        self.add(
            3,
            format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R{resources}{page}>>"
            ),
        );
        self.add(4, stream("", content));
    }

    fn form(&mut self, num: u32, width: u32, content: &str, names: &str, more: &str, dict: &str) {
        let resources = self.resources(names, more);
        self.add(
            num,
            stream(
                &format!("/Type/XObject/Subtype/Form/BBox[0 0 150 50]{resources}{dict}"),
                &format!("{content} 0 0 {width} 20 re f"),
            ),
        );
    }

    fn image(&mut self, num: u32, width: usize, space: &str, sample: &str, dict: &str) {
        self.add(
            num,
            stream(
                &format!(
                    "/Type/XObject/Subtype/Image/Width {width}/Height 1/BitsPerComponent 8\
                     /ColorSpace/{space}/Filter/ASCIIHexDecode{dict}"
                ),
                &format!("{}>", sample.repeat(width)),
            ),
        );
    }

    fn cmyk(&mut self, num: u32, width: usize, dict: &str) {
        self.image(num, width, "DeviceCMYK", "10203040", dict);
    }

    fn tile(&mut self, num: u32, names: &str) {
        let resources = self.resources(names, "");
        self.add(
            num,
            stream(
                &format!(
                    "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 4 4]/XStep 5\
                     /YStep 5{resources}"
                ),
                "0 1 1 0 k 0 0 2 2 re f",
            ),
        );
    }

    fn open(&self) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut at = BTreeMap::new();
        for (num, body) in &self.objects {
            at.insert(*num, out.len());
            out.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        let (table, size) = (out.len(), 1 + self.objects.keys().max().expect("objects"));
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for num in 1..size {
            out.extend_from_slice(
                match at.get(&num) {
                    Some(at) => format!("{at:010} 00000 n \n"),
                    None => "0000000000 65535 f \n".to_string(),
                }
                .as_bytes(),
            );
        }
        out.extend_from_slice(
            format!("trailer<</Size {size}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(out), &OpenLimits::default()).expect("open")
    }
}

fn stream(dict: &str, data: &str) -> String {
    format!(
        "<<{dict}/Length {}>>\nstream\n{data}\nendstream",
        data.len()
    )
}

fn called(apart: bool) -> Pdf {
    let mut d = Pdf::new(apart);
    let pattern = "/Pattern<</P1 20 0 R>>";
    d.page(
        &format!("{LAYER}/AcroForm<</Fields[30 0 R]>>"),
        "/A Do /G2 gs 0 0 1 0 k 50 50 9 9 re f /I1 Do /OC /O BDC /E Do EMC",
        "/A 5 0 R/B 6 0 R/D 8 0 R/E 9 0 R/L 16 0 R/I1 17 0 R/I2 18 0 R",
        "/ExtGState<</G1 41 0 R/G2 42 0 R>>/Properties<</O 40 0 R>>",
        "/Annots[30 0 R]",
    );
    d.form(5, 101, CMYK, "/C 7 0 R", "", "");
    d.form(
        6,
        102,
        "/Pattern cs /P1 scn /D Do /I3 Do",
        "/D 8 0 R/I3 19 0 R",
        pattern,
        "",
    );
    d.form(7, 103, "/Pattern cs /P1 scn", "", pattern, "");
    d.form(8, 104, CMYK, "", "", "");
    d.form(9, 105, CMYK, "", "", "");
    d.form(10, 106, CMYK, "", "", "");
    d.form(11, 107, "/L Do", "/L 16 0 R", "", "");
    d.form(12, 108, CMYK, "", "", "");
    d.form(13, 109, CMYK, "", "", "");
    d.form(14, 110, MASK, "", "", GROUP);
    d.form(15, 111, MASK, "", "", GROUP);
    d.form(16, 112, CMYK, "", "", "");
    d.cmyk(17, 21, "");
    d.cmyk(18, 22, "");
    d.cmyk(19, 23, "");
    d.tile(20, "");
    d.add(
        30,
        "<</Type/Annot/Subtype/Widget/FT/Btn/T(b)/F 4/Rect[100 100 150 150]/AS/On/P 3 0 R\
         /AP<</N<</On 10 0 R/Off 13 0 R>>/D<</On 11 0 R>>/R<</On 12 0 R>>>>>>",
    );
    d.add(40, "<</Type/OCG/Name(layer)>>");
    d.add(41, "<</Type/ExtGState/SMask<</S/Luminosity/G 14 0 R>>>>");
    d.add(42, "<</Type/ExtGState/SMask<</S/Luminosity/G 15 0 R>>>>");
    d
}

fn simple(apart: bool, content: &str, catalog: &str) -> Pdf {
    let mut d = Pdf::new(apart);
    d.page(catalog, content, "/A 5 0 R/B 6 0 R", "", "");
    d.form(5, 101, CMYK, "", "", "");
    d.form(6, 102, CMYK, "", "", "");
    d
}

const ONE: &str = "q 99 0 0 99 0 0 cm /I1 Do Q";

/// `value` in a dictionary that is no resource dictionary.
fn held_by(value: &str) -> String {
    format!("/PieceInfo<</App<</LastModified(D:20261227120000Z)/Private {value}>>>>")
}

fn images(apart: bool, content: &str, count: u32, catalog: &str) -> Pdf {
    let mut d = Pdf::new(apart);
    let names: Vec<String> = (1..=count)
        .map(|i| format!("/I{i} {} 0 R", i + 4))
        .collect();
    d.page(
        catalog,
        content,
        &names.concat(),
        "/Properties<</O 40 0 R>>",
        "",
    );
    d.add(40, "<</Type/OCG/Name(layer)>>");
    d.cmyk(5, 21, "");
    d
}

fn inner(apart: bool) -> Pdf {
    let mut d = Pdf::new(apart);
    d.page(
        "",
        "/Pattern cs /P1 scn 0 0 99 99 re f 0 0 1 0 k BT /T 9 Tf (a) Tj ET /G2 gs 9 9 9 9 re f",
        "",
        "/Pattern<</P1 20 0 R>>/Font<</T 50 0 R>>/ExtGState<</G2 42 0 R>>",
        "",
    );
    for (form, width, image) in [(13, 113, 24), (14, 114, 25), (15, 115, 26)] {
        d.form(form, width, CMYK, "", "", "");
        d.cmyk(image, image as usize, "");
    }
    d.form(16, 111, MASK, "/F 15 0 R/I 26 0 R", "", GROUP);
    d.tile(20, "/F 13 0 R/I 24 0 R");
    d.add(42, "<</Type/ExtGState/SMask<</S/Luminosity/G 16 0 R>>>>");
    let resources = d.resources("/F 14 0 R/I 25 0 R", "");
    d.add(
        50,
        format!(
            "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]/FirstChar 97\
             /LastChar 98/Widths[9 9]/Encoding<</Differences[97/a/b]>>/CharProcs<</a 51 0 R>>\
             {resources}>>"
        ),
    );
    d.add(51, stream("", "9 0 d0 0 1 0 0 k 0 0 5 5 re f"));
    d
}

/// Streams whose names are those of the page: the glyphs of Type 3 fonts, one of them named in a
/// form, and a `/D` appearance. 10 is named by none of them.
fn inherited(apart: bool) -> Pdf {
    let mut d = Pdf::new(apart);
    let hidden = "/OC /O BDC BT /T 9 Tf (a) Tj ET EMC";
    let layer = "/Properties<</O 40 0 R>>";
    d.page(
        &format!("{LAYER}/AcroForm<</Fields[30 0 R]>>"),
        &format!("{hidden} /G Do BT /V 9 Tf (a) Tj ET"),
        "/I1 5 0 R/F 6 0 R/I2 7 0 R/I3 8 0 R/I4 10 0 R/G 9 0 R",
        &format!("/Font<</T 50 0 R/V 52 0 R>>{layer}"),
        "/Annots[30 0 R]",
    );
    d.cmyk(5, 21, "");
    d.form(6, 101, CMYK, "", "", "");
    d.cmyk(7, 22, "/OC 40 0 R");
    d.cmyk(8, 23, "");
    let more = format!("/Font<</T 51 0 R>>{layer}");
    d.form(9, 102, &format!("{hidden} {CMYK}"), "", &more, "");
    d.cmyk(10, 24, "");
    d.form(11, 103, CMYK, "", "", "");
    d.add(
        12,
        stream("/Type/XObject/Subtype/Form/BBox[0 0 50 50]", "/I3 Do"),
    );
    d.add(
        30,
        "<</Type/Annot/Subtype/Widget/FT/Btn/T(b)/F 4/Rect[100 100 150 150]/P 3 0 R\
         /AP<</N 11 0 R/D 12 0 R>>>>",
    );
    d.add(40, "<</Type/OCG/Name(layer)>>");
    for (font, name) in [(50, "I1"), (51, "F"), (52, "I2")] {
        d.add(
            font,
            format!(
                "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]\
                 /FirstChar 97/LastChar 97/Widths[9]/Encoding<</Differences[97/a]>>\
                 /CharProcs<</a {} 0 R>>>>",
                font + 10
            ),
        );
        d.add(font + 10, stream("", &format!("9 0 d0 /{name} Do")));
    }
    d
}

fn type3(d: &mut Pdf, num: u32, glyphs: &[&str], names: &str, more: &str) {
    let mut procs = String::new();
    for (glyph, content) in (num + 1..).zip(glyphs) {
        procs.push_str(&format!("/g{glyph} {glyph} 0 R"));
        d.add(glyph, stream("", content));
    }
    let resources = match (names, more) {
        ("", "") => String::new(),
        _ => d.resources(names, more),
    };
    d.add(
        num,
        format!(
            "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]/FirstChar 97\
             /LastChar 97/Widths[9]/Encoding<</Differences[97/g{}]>>/CharProcs<<{procs}>>\
             {resources}>>",
            num + 1
        ),
    );
}

/// Contents of a layer that is off, which the pass does not read, paint the images 5 to 10 of the
/// page: the glyph of a font that only an `/ExtGState` names; the glyph of a font whose own
/// `/XObject` lacks the name; the glyph of a font that such a font names, a form of it
/// and the group of a soft mask of it; a tiling pattern. Only the name of 11 is one that the font has itself.
fn beyond(apart: bool) -> Pdf {
    let mut d = Pdf::new(apart);
    d.page(
        LAYER,
        "/OC /O BDC /G1 gs BT (a) Tj /T 9 Tf (a) Tj ET /Pattern cs /P1 scn 0 0 9 9 re f EMC",
        "/I1 5 0 R/I2 6 0 R/I3 7 0 R/I4 8 0 R/I5 9 0 R/I6 10 0 R/X 11 0 R/I7 12 0 R",
        "/Font<</T 60 0 R>>/Pattern<</P1 20 0 R>>/ExtGState<</G1 41 0 R>>\
         /Properties<</O 40 0 R>>",
        "",
    );
    for num in 5..=13 {
        d.cmyk(num, num as usize, "");
    }
    type3(&mut d, 50, &["9 0 d0 /I1 Do"], "", "");
    let own = "/X 13 0 R/G 14 0 R";
    type3(
        &mut d,
        60,
        &["9 0 d0 /G2 gs /X Do /I2 Do /G Do"],
        own,
        "/Font<</U 70 0 R>>/ExtGState<</G2 42 0 R>>",
    );
    type3(&mut d, 70, &["9 0 d0 /I3 Do"], "", "");
    let form = "/Type/XObject/Subtype/Form/BBox[0 0 50 50]";
    d.add(14, stream(form, "/I4 Do"));
    d.tile(20, "");
    let tile = d.objects[&20].replace("0 1 1 0 k 0 0 2 2 re f", "/I5 Do                ");
    d.add(20, tile);
    d.add(15, stream(&format!("{form}{GROUP}"), "/I6 Do"));
    d.add(40, "<</Type/OCG/Name(layer)>>");
    d.add(41, "<</Type/ExtGState/Font[50 0 R 9]>>");
    d.add(42, "<</Type/ExtGState/SMask<</S/Luminosity/G 15 0 R>>>>");
    d
}

/// The `/XObject` and the `/Resources` of the page of [`sharing`].
const XOBJECT: &str = "/XObject 1001 0 R";
const RESOURCES: &str = "/Resources 1002 0 R";

/// In a layer that is off a tiling pattern, the glyph of a font or the current appearance of an
/// annotation paints the image 5 of the page, or on no page at all an icon of a button, the overlay
/// of a redaction, a named appearance or a template page. `own`: its `/Resources`. 6 is named by none.
fn sharing(what: &str, own: &str) -> Pdf {
    let mut d = Pdf::new(true);
    let (paint, named, annots) = match what {
        "pattern" => (
            "/Pattern cs /P1 scn 0 0 9 9 re f",
            "/Pattern<</P1 20 0 R>>",
            "",
        ),
        "font" => ("BT /T 9 Tf (a) Tj ET", "/Font<</T 50 0 R>>", ""),
        "template" | "named" => ("", "", ""),
        _ => ("", "", "/Annots[30 0 R]"),
    };
    let names = match what {
        "template" => "/Names<</Templates<</Names[(a) 31 0 R]>>>>",
        "named" => "/Names<</AP<</Kids[32 0 R]>>>>",
        _ => "",
    };
    d.page(
        &format!("{LAYER}{names}"),
        &format!("/OC /O BDC {paint} EMC"),
        "/I 5 0 R/J 6 0 R",
        &format!("{named}/Properties<</O 40 0 R>>"),
        annots,
    );
    assert!(d.objects[&3].contains(RESOURCES) && d.objects[&1002].contains(XOBJECT));
    d.cmyk(5, 21, "");
    d.cmyk(6, 22, "");
    let pattern =
        "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 4 4]/XStep 5/YStep 5";
    d.add(20, stream(&format!("{pattern}{own}"), "/I Do"));
    let form = "/Type/XObject/Subtype/Form/BBox[0 0 50 50]";
    d.add(12, stream(&format!("{form}{own}"), "/I Do"));
    let of = match what {
        "icon" => "/Subtype/Widget/FT/Btn/T(b)/MK<</RI 12 0 R>>",
        "overlay" => "/Subtype/Redact/RO 12 0 R",
        _ => "/Subtype/Stamp/OC 40 0 R/AP<</N 12 0 R>>",
    };
    d.add(
        30,
        format!("<</Type/Annot/F 4/Rect[100 100 150 150]/P 3 0 R{of}>>"),
    );
    d.add(
        31,
        format!("<</Type/Template/MediaBox[0 0 200 200]/Contents 33 0 R{own}>>"),
    );
    d.add(32, "<</Limits[(a)(a)]/Names[(a) 12 0 R]>>");
    d.add(33, stream("", "/I Do"));
    d.add(40, "<</Type/OCG/Name(layer)>>");
    type3(&mut d, 50, &["9 0 d0 /I Do"], "", "");
    let font = d.objects[&50].replace("/Type/Font", &format!("/Type/Font{own}"));
    d.add(50, font);
    d
}

fn plan(model: Model) -> Plan {
    let builtin = Profiles::builtin();
    let cmyk: Arc<[u8]> = transform_api::output(&builtin).to_vec().into();
    let rgb: Arc<[u8]> = Arc::from(transform_api::rgb(&builtin));
    let sources = Sources::new(
        Arc::from(transform_api::gray(&builtin)),
        rgb.clone(),
        cmyk.clone(),
    );
    let mut target = ColorTarget::new(if model == Model::Cmyk { cmyk } else { rgb }, sources);
    target.model = model;
    target.blend = Some(ifpdf_transform::Blend::Replace);
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

/// The document as written, without the objects that nothing reaches.
fn written(doc: &Document) -> Document {
    let options = SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    };
    let bytes = doc.save(&options).expect("save").bytes;
    Document::open(bytes, &OpenLimits::default()).expect("reopen")
}

/// What the object `num` holds: the colour operators of a form, the space of an image, `-` for no
/// object.
fn state(doc: &Document, num: u32) -> String {
    let id = ObjId { num, r#gen: 0 };
    let Some(parsed) = doc.get(id).expect("get") else {
        return "-".to_string();
    };
    let Body::Stream(stream) = &parsed.body else {
        return "-".to_string();
    };
    match stream.dict.get(b"Subtype").and_then(Object::as_name) {
        Some(b"Image") => match stream.dict.get(b"ColorSpace").and_then(Object::as_name) {
            Some(name) => String::from_utf8_lossy(name).into_owned(),
            None => "other".to_string(),
        },
        _ => {
            let set: Vec<String> = operators(doc, OpTarget::Stream(id))
                .expect("operators")
                .iter()
                .map(|op| String::from_utf8_lossy(&op.name).into_owned())
                .filter(|op| ["k", "rg", "scn", "Do"].contains(&op.as_str()))
                .collect();
            set.join(" ")
        }
    }
}

/// The objects `want`: the number and its state after a conversion to RGB.
fn converted(name: &str, pdf: &Pdf, want: &[(u32, &str)]) -> Report {
    let mut doc = pdf.open();
    let report = run(&mut doc, &plan(Model::Rgb), &Limits::default())
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let out = written(&doc);
    for (num, state_of) in want {
        assert_eq!(
            state(&out, *num),
            *state_of,
            "{name}: object {num}: {report}"
        );
    }
    let gone: usize = want.iter().filter(|(_, state)| *state == "-").count();
    let left = report.uncalled.left_forms + report.uncalled.left_images;
    let out = |w: &&ifpdf_transform::Warning| w.message.starts_with("left out");
    let named = report.warnings.iter().find(out);
    assert_eq!(
        named.map_or(0, |w| w.places.len()),
        left,
        "{name}: {report}"
    );
    assert!(left <= gone, "{name}: {report}");
    assert_eq!(left == 0, gone == 0, "{name}: {report}");
    report
}

/// Every form and image that a walked resource dictionary names is converted, left out or, as a
/// mask, left as written; the same with `/Resources` and `/XObject` direct and by reference.
#[test]
fn uncalled_left_out() {
    for apart in [false, true] {
        let name = |name: &str| format!("{name}, dictionaries apart {apart}");
        let report = converted(
            &name("called"),
            &called(apart),
            &[
                (5, "rg"),
                (6, "-"),
                (7, "-"),
                (8, "-"),
                (9, "rg"),
                (10, "rg"),
                (11, "Do"),
                (12, "rg"),
                (13, "rg"),
                (14, "k"),
                (15, "k"),
                (16, "rg"),
                (17, "DeviceRGB"),
                (18, "-"),
                (19, "-"),
            ],
        );
        // 19 is named by a form that is left out, and by nothing else.
        assert_eq!(
            (report.uncalled.left_forms, report.uncalled.left_images),
            (3, 1),
            "{report}"
        );
        // The content has an unknown operator and a `Q` too many before the call of 5.
        converted(
            &name("stopped"),
            &simple(apart, "0 0 1 0 k 9 9 9 9 re f zz9 Q Q /A Do", ""),
            &[(5, "rg"), (6, "-")],
        );
        let mut structure = simple(
            apart,
            "/A Do",
            "/MarkInfo<</Marked true>>/StructTreeRoot 7 0 R",
        );
        structure.add(7, "<</Type/StructTreeRoot/K 8 0 R>>");
        structure.add(
            8,
            "<</Type/StructElem/S/Figure/P 7 0 R/Pg 3 0 R/K<</Type/OBJR/Obj 6 0 R/Pg 3 0 R>>>>",
        );
        converted(&name("struct"), &structure, &[(5, "rg"), (6, "rg")]);
        let mut two = images(apart, ONE, 2, "");
        two.cmyk(6, 22, "");
        converted(&name("images"), &two, &[(5, "DeviceRGB"), (6, "-")]);
        let mut layer = images(
            apart,
            &format!("/OC /O BDC {ONE} EMC q 50 0 0 50 0 0 cm /I2 Do Q"),
            3,
            LAYER,
        );
        layer.cmyk(6, 22, "/OC 40 0 R");
        layer.cmyk(7, 23, "/OC 40 0 R");
        converted(
            &name("layer"),
            &layer,
            &[(5, "DeviceRGB"), (6, "DeviceRGB"), (7, "-")],
        );
        let mut mask = images(apart, ONE, 2, "");
        mask.cmyk(5, 21, "/SMask 6 0 R");
        mask.image(6, 22, "DeviceGray", "80", "");
        converted(
            &name("smask"),
            &mask,
            &[(5, "DeviceRGB"), (6, "DeviceGray")],
        );
        let mut held = images(apart, ONE, 2, &held_by("6 0 R"));
        held.cmyk(6, 22, "");
        converted(&name("held"), &held, &[(5, "DeviceRGB"), (6, "DeviceRGB")]);
        converted(
            &name("inner"),
            &inner(apart),
            &[
                (16, "k"),
                (13, "-"),
                (14, "-"),
                (15, "-"),
                (24, "-"),
                (25, "-"),
                (26, "-"),
            ],
        );
        converted(
            &name("inherited"),
            &inherited(apart),
            &[
                (5, "DeviceRGB"),
                (6, "rg"),
                (7, "DeviceRGB"),
                (8, "DeviceRGB"),
                (10, "-"),
            ],
        );
        converted(
            &name("beyond"),
            &beyond(apart),
            &[
                (5, "DeviceRGB"),
                (6, "DeviceRGB"),
                (7, "DeviceRGB"),
                (8, "DeviceRGB"),
                (9, "DeviceRGB"),
                (10, "DeviceCMYK"),
                (11, "-"),
                (12, "-"),
            ],
        );
        if apart {
            let direct = format!("/Resources<<{XOBJECT}>>");
            for (what, own, unnamed) in [
                ("pattern", RESOURCES, "-"),
                ("pattern", &direct, "-"),
                ("font", RESOURCES, "-"),
                ("annotation", "", "-"),
                ("annotation", RESOURCES, "-"),
                ("icon", RESOURCES, "-"),
                ("overlay", RESOURCES, "-"),
                ("named", RESOURCES, "-"),
                // The contents of a template page are not read: it may name any entry.
                // The page has copies of its own then.
                ("template", RESOURCES, "DeviceCMYK"),
            ] {
                let painted = match what {
                    "template" => "DeviceCMYK",
                    _ => "DeviceRGB",
                };
                converted(
                    &format!("sharing, {what} {own}"),
                    &sharing(what, own),
                    &[(5, painted), (6, unnamed)],
                );
            }
        }
        // An image that the pass did not get and another object refers to is read without the
        // `/Default*` of its page. A null space is an absent one (ISO 32000-2 7.3.7): that of the
        // JPX data may be any.
        let jpx = "/Type/XObject/Subtype/Image/Width 1/Height 1/Filter/JPXDecode/ColorSpace null";
        for null in [false, true] {
            let mut default = Pdf::new(apart);
            default.page(
                "",
                "",
                "/I1 5 0 R",
                "/ColorSpace<</DefaultCMYK[/DeviceN[/A/B/C/D]/DeviceCMYK 6 0 R]>>",
                &held_by("5 0 R"),
            );
            match null {
                true => default.add(5, stream(jpx, "")),
                false => default.cmyk(5, 21, ""),
            };
            let ends = "0 1 ".repeat(4);
            let tint = format!("/FunctionType 4/Domain[{ends}]/Range[{ends}]");
            default.add(6, stream(&tint, "{}"));
            let error = run(&mut default.open(), &plan(Model::Rgb), &Limits::default())
                .expect_err("an image under /DefaultCMYK");
            assert!(
                error.code == code::NOT_READY
                    && error.message.contains("unpainted image under /Default*")
                    && error.places == ["obj 5 0"],
                "{null}: {error}: {:?}",
                error.places
            );
        }
    }
}

/// A run with the black paint alone leaves nothing out: only the black was asked for.
#[test]
fn black_alone_keeps_uncalled() {
    let mut plan = Plan::default();
    plan.black = Some(BlackPaint {
        text: true,
        vector: true,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Profiles::builtin(),
    });
    let mut doc = called(false).open();
    let report = run(&mut doc, &plan, &Limits::default()).expect("black");
    assert!(!report.strip_unreachable(), "{report}");
    assert_eq!(state(&written(&doc), 6), "scn Do Do");
}

/// Hostile documents: what the walk of the named dictionaries does is bounded by the sizes of the
/// file, not by their product, and counts against [`Limits::work`].
#[test]
fn uncalled_work_is_charged() {
    let with = |pdf: &Pdf, work: u64| {
        let mut limits = Limits::default();
        limits.work = work;
        run(&mut pdf.open(), &plan(Model::Rgb), &limits)
    };
    // 10⁴ uncalled forms nested in each other: none is entered.
    let count = 10_000u32;
    let mut nested = Pdf::new(false);
    nested.page("", "0 0 1 0 k 0 0 9 9 re f", "/F 5 0 R", "", "");
    for num in 5..5 + count {
        let next = format!("/F {} 0 R", num + 1);
        nested.form(
            num,
            9,
            CMYK,
            if num + 1 < 5 + count { &next } else { "" },
            "",
            "",
        );
    }
    let report = with(&nested, u64::from(count)).expect("nested");
    assert_eq!(report.uncalled.left_forms, 1, "{report}");

    // 300 pages with one dictionary of 1,000 uncalled forms: it is read once.
    let (pages, forms) = (300u32, 1_000u32);
    let mut shared = Pdf::new(false);
    let names: String = (0..forms)
        .map(|i| format!("/F{i} {} 0 R", 10 + i))
        .collect();
    shared.page("", "0 0 1 0 k 0 0 9 9 re f", "", "", "");
    shared.add(5, format!("<</XObject<<{names}>>>>"));
    let mut kids = String::new();
    for page in 0..pages {
        kids.push_str(&format!("{} 0 R ", 2_000 + page));
        shared.add(
            2_000 + page,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 4 0 R/Resources 5 0 R>>",
        );
    }
    shared.add(2, format!("<</Type/Pages/Kids[{kids}]/Count {pages}>>"));
    for form in 0..forms {
        shared.form(10 + form, 9, CMYK, "", "", "");
    }
    let report = with(&shared, u64::from(20 * (pages + forms))).expect("shared");
    assert_eq!(report.uncalled.left_forms, 1_000, "{report}");

    // 200 images that the pass did not get and another object refers to share a colour space with
    // a table: each reading counts.
    let count = 200;
    let mut spaces = Pdf::new(false);
    let names: String = (0..count)
        .map(|i| format!("/I{i} {} 0 R", 50 + i))
        .collect();
    let held: String = (0..count).map(|i| format!("{} 0 R ", 50 + i)).collect();
    spaces.page("", "", &names, "", &held_by(&format!("[{held}]")));
    let table = "00".repeat(4 * 256);
    spaces.add(6, format!("[/Indexed/DeviceCMYK 255 <{table}>]"));
    for num in 50..50 + count {
        spaces.image(num, 1, "DeviceGray", "00", "");
        let body = spaces.objects[&num].replace("/ColorSpace/DeviceGray", "/ColorSpace 6 0 R");
        spaces.add(num, body);
    }
    with(&spaces, 1 << 20).expect("spaces");
    let error = with(&spaces, 4_000).expect_err("spaces");
    assert_eq!(error.code, code::LIMIT, "{error}");

    // Contents that hold nothing but white space, 4 bytes for a `z`: the decoded bytes count.
    let blank = |bytes: usize| "z".repeat(bytes / 4) + "~>";
    let ascii = |data: String| stream("/Filter/ASCII85Decode", &data);
    let refused = |error: Result<Report, ifpdf_transform::Error>, what: &str| {
        assert_eq!(error.expect_err(what).code, code::LIMIT, "{what}");
    };
    let (none, wide, limit) = (4, 32_000, 4_000);
    // Glyphs that no text shows, beside an image that nothing names. `first`: before them a glyph
    // that ends in an open string.
    let glyphs = |bytes: usize, first: Option<usize>| {
        let mut d = images(false, "0 0 1 0 k 0 0 9 9 re f", 1, "");
        let count = if first.is_some_and(|bytes| bytes > none) {
            0
        } else {
            20
        };
        type3(&mut d, 50, &vec![""; count + 1], "", "");
        for glyph in 51..51 + count as u32 + 1 {
            d.add(glyph, ascii(blank(bytes)));
        }
        if let Some(bytes) = first {
            d.add(51, ascii(blank(bytes).replace("~>", "-ia5I~>")));
        }
        let page = d.objects[&3].replace("/Resources<<", "/Resources<</Font<</T 50 0 R>>");
        d.add(3, page);
        d
    };
    let report = with(&glyphs(none, None), limit).expect("glyphs");
    assert_eq!(report.uncalled.left_images, 1, "{report}");
    refused(with(&glyphs(wide, None), limit), "blank glyphs");
    refused(
        with(&glyphs(none, Some(20 * wide)), limit),
        "a blank glyph that cannot be read",
    );
    // What cannot be read names all: the rest is not read, and nothing is left out.
    let report = with(&glyphs(wide, Some(none)), limit).expect("a glyph that cannot be read");
    assert_eq!(report.uncalled.left_images, 0, "{report}");

    // 100 fonts with one `/CharProcs` of 1,000 names, each with an `/XObject` of its own.
    let mut sharing = images(false, "0 0 1 0 k 0 0 9 9 re f", 1, "");
    let mut fonts = String::new();
    let procs: String = (0..1_000).map(|i| format!("/g{i} 9 0 R")).collect();
    sharing.add(8, format!("<<{procs}>>"));
    sharing.add(9, stream("", "/I2 Do"));
    sharing.cmyk(6, 22, "");
    for num in 100..200 {
        fonts.push_str(&format!("/T{num} {num} 0 R"));
        let own = "/CharProcs 8 0 R/Resources<</XObject<</I2 6 0 R>>>>";
        sharing.add(num, format!("<</Type/Font/Subtype/Type3{own}>>"));
    }
    let page =
        sharing.objects[&3].replace("/Resources<<", &format!("/Resources<</Font<<{fonts}>>"));
    sharing.add(3, page);
    let report = with(&sharing, 10_000).expect("shared glyphs");
    assert_eq!(report.uncalled.left_images, 1, "{report}");

    // The glyphs of a painted font, one of which names the form of the font.
    let painted = |bytes: usize| {
        let mut d = Pdf::new(false);
        let text = "0 0 1 0 k BT /T 9 Tf (a) Tj ET";
        d.page("", text, "", "/Font<</T 50 0 R>>", "");
        d.form(5, 101, CMYK, "", "", "");
        let blank = " ".repeat(bytes);
        let mut all = vec!["9 0 d0", "/F Do"];
        all.resize(20, &blank);
        type3(&mut d, 50, &all, "/F 5 0 R", "");
        d
    };
    with(&painted(none), limit).expect("painted font");
    refused(
        with(&painted(wide), limit),
        "blank glyphs of a painted font",
    );

    // Streams that only the lexical walk reads, and the group that they share.
    let views = |bytes: usize, group: usize| {
        let mut d = Pdf::new(false);
        d.page("", "0 0 1 0 k 0 0 9 9 re f", "", "", "/Annots[30 0 R]");
        let mut states = String::new();
        for num in 50..70 {
            states.push_str(&format!("/S{num} {num} 0 R"));
            let form = "/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Group 7 0 R";
            d.add(num, stream(form, &" ".repeat(bytes)));
        }
        let zeros = "0 ".repeat(group);
        d.add(7, format!("<</S/Transparency/CS/DeviceRGB/X[{zeros}]>>"));
        let annot = "/Type/Annot/Subtype/Widget/FT/Btn/T(b)/F 4/Rect[0 0 9 9]/AS/S50/P 3 0 R";
        d.add(30, format!("<<{annot}/AP<</N 50 0 R/D<<{states}>>>>>>"));
        d
    };
    with(&views(none, 1), limit).expect("appearances");
    refused(with(&views(wide, 1), limit), "blank appearances");
    refused(
        with(&views(none, 1_000), limit),
        "appearances with one group",
    );

    // A form of white space that its filter gives nothing for, called under 20 rendering intents:
    // it is read for each, and its encoded bytes count.
    let intents = |bytes: usize| {
        let mut d = Pdf::new(false);
        d.page("", "0 0 1 0 k 0 0 9 9 re f", "", "", "/Annots[30 0 R]");
        let form = "/Type/XObject/Subtype/Form/BBox[0 0 9 9]";
        let calls: String = (0..20).map(|i| format!("/N{i} ri /F Do ")).collect();
        d.add(50, stream(form, ""));
        d.form(51, 9, &calls, "/F 52 0 R", "", "");
        let blank = " ".repeat(bytes) + ">";
        d.add(52, stream(&format!("{form}/Filter/ASCIIHexDecode"), &blank));
        let annot = "/Type/Annot/Subtype/Widget/FT/Btn/T(b)/F 4/Rect[0 0 9 9]/P 3 0 R";
        d.add(30, format!("<<{annot}/AP<</N 50 0 R/D 51 0 R>>>>"));
        d
    };
    with(&intents(none), limit).expect("rendering intents");
    refused(with(&intents(wide), limit), "a blank form of 20 intents");

    // The search for other references, and a form without `/Resources` that calls itself by the
    // name of the caller's dictionary.
    let mut wide = simple(false, "/A Do", "/Extra 7 0 R");
    wide.add(7, format!("[{}]", "0 ".repeat(50_000)));
    with(&wide, 1 << 20).expect("references");
    let error = with(&wide, 20_000).expect_err("references");
    assert_eq!(error.code, code::LIMIT, "{error}");
    let mut looped = simple(false, "zz9 Q Q /B Do", "");
    looped.add(
        6,
        stream(
            "/Type/XObject/Subtype/Form/BBox[0 0 9 9]",
            "/A Do /B Do 0 0 1 0 k",
        ),
    );
    converted("loop", &looped, &[(5, "rg"), (6, "Do Do rg")]);
}
