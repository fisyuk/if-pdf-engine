//! A conversion leaves out the forms and images that nothing paints, converts what a `Do` names or
//! another object refers to, and leaves the masks as written. The documents are those of the
//! measure `uncalled`: every form paints a rectangle of its own width, every image has its own
//! `/Width`.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::{KeepGray, Profiles, transform_api};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Body, Bytes, Document, Limits as OpenLimits, Name, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, ColorTarget, ImageEncode, Limits, Model, Overprint, Plan, Report, Sources, code,
    run,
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
            let mut doc = default.open();
            let before = body(&doc, 5);
            let report = run(&mut doc, &plan(Model::Rgb), &Limits::default())
                .expect("an image under /DefaultCMYK");
            assert_eq!(unconverted(&report), ["obj 5 0"], "{null}: {report}");
            assert_eq!(body(&written(&doc), 5), before, "{null}");
        }
    }
}

/// The object `num`, as text.
fn body(doc: &Document, num: u32) -> String {
    let parsed = doc.get(ObjId { num, r#gen: 0 }).expect("get");
    match &parsed.expect("object").body {
        Body::Stream(stream) => format!("{:?} {:?}", stream.dict, &stream.data[..]),
        Body::Object(object) => format!("{object:?}"),
    }
}

/// The places of the objects that stay as written.
fn unconverted(report: &Report) -> Vec<String> {
    let of = |w: &&ifpdf_transform::Warning| w.message.starts_with("not converted in full");
    let mut found = report.warnings.iter().filter(of);
    let places = found.next().map(|w| w.places.clone()).unwrap_or_default();
    assert!(
        found.next().is_none() && report.uncalled_kept == places.len(),
        "{report}"
    );
    places
}

/// The object at the end of `path` from the object `num`.
fn at(doc: &Document, num: u32, path: &[&str]) -> u32 {
    let mut id = ObjId { num, r#gen: 0 };
    let mut value = Object::Ref(id);
    for key in path {
        while let Object::Ref(to) = value {
            id = to;
            value = match &doc.get(to).expect("get").expect("object").body {
                Body::Stream(stream) => Object::Dict(stream.dict.clone()),
                Body::Object(object) => object.clone(),
            };
        }
        let dict = value.as_dict().unwrap_or_else(|| panic!("{path:?}: {key}"));
        value = dict.get(key.as_bytes()).expect("entry").clone();
    }
    value.as_ref_id().map_or(id.num, |id| id.num)
}

/// The operators of the stream `num` with the count of their operands.
fn painted(doc: &Document, num: u32) -> Vec<String> {
    operators(doc, OpTarget::Stream(ObjId { num, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|op| format!("{}{}", op.operands.len(), String::from_utf8_lossy(&op.name)))
        .collect()
}

/// A button for each of `states`, the entries of its `/AP` beside an empty `/N`.
fn buttons(d: &mut Pdf, states: &[&str]) -> String {
    d.form(30, 1, "0 g", "", "", "");
    let mut annots = String::new();
    for (num, state) in (31..).zip(states) {
        annots.push_str(&format!("{num} 0 R "));
        d.add(
            num,
            format!(
                "<</Type/Annot/Subtype/Widget/FT/Btn/T(b{num})/F 4/Rect[9 9 99 99]/P 3 0 R\
                 /AP<</N 30 0 R{state}>>>>"
            ),
        );
    }
    format!("/Annots[{annots}]")
}

const TEXT: &str = "BT /T 9 Tf (a) Tj ET";
const INLINE: &str = "BI /W 1 /H 1 /BPC 8 /CS /RGB ID abc EI";

/// Two appearances that no print shows draw one form with an inline image. The page is converted,
/// both stay as written with what they alone draw from a dictionary of the page. The black paint
/// leaves them too, but not one with a name that its resources lack. Another one that paints a
/// shading pattern of a held one gets a converted copy.
#[test]
fn refused_appearances_are_held() {
    for black in [false, true] {
        let mut d = Pdf::new(false);
        let annots = buttons(&mut d, &["/D 10 0 R/R 12 0 R", "/D 13 0 R", "/D 14 0 R"]);
        let font = "/Font<</T 52 0 R>>";
        d.page("", &format!("1 0 0 rg {TEXT}"), "", "", &annots);
        let shared = format!("/Resources<</XObject 60 0 R{font}>>");
        d.add(3, d.objects[&3].replace("/Resources<<>>", &shared));
        assert!(d.objects[&3].contains(&shared));
        d.add(60, "<</F 11 0 R/Im9 9 0 R>>");
        d.add(52, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>");
        d.image(9, 21, "DeviceRGB", "102030", "");
        d.form(11, 101, INLINE, "", "", "");
        let form = "/Type/XObject/Subtype/Form/BBox[0 0 50 50]";
        let down = format!("1 0 0 rg {TEXT} /F Do /Im9 Do");
        d.add(10, stream(&format!("{form}{shared}"), &down));
        let pattern = "/Pattern<</P 74 0 R>>";
        let set = "/Pattern cs /P scn 0 0 9 9 re f";
        let both = format!("{form}/Resources<</XObject 60 0 R{pattern}>>");
        d.add(12, stream(&both, &format!("1 0 0 rg /F Do {set}")));
        d.form(14, 104, set, "", pattern, "");
        d.add(74, "<</Type/Pattern/PatternType 2/Shading 73 0 R>>");
        d.add(
            73,
            format!("<</ShadingType 2/ColorSpace/DeviceRGB{AXIAL}>>"),
        );
        d.add(
            77,
            "<</FunctionType 2/Domain[0 1]/N 1/C0[1 0 0]/C1[0 .2 1]>>",
        );
        d.form(13, 103, &format!("/Gx gs 1 0 0 rg {TEXT}"), "", font, "");
        let mut plan = plan(Model::Cmyk);
        plan.black = black.then(|| BlackPaint {
            text: true,
            vector: false,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Profiles::builtin(),
        });
        let mut doc = d.open();
        let before = [9, 10, 11, 12].map(|num| body(&doc, num));
        let report = run(&mut doc, &plan, &Limits::default()).expect("held");
        assert_eq!(
            unconverted(&report),
            ["obj 10 0", "obj 12 0", "obj 13 0"],
            "{black}"
        );
        let out = written(&doc);
        assert_eq!(
            [9, 10, 11, 12].map(|num| body(&out, num)),
            before,
            "{black}"
        );
        assert_eq!(at(&out, 10, &["Resources", "XObject", "Im9"]), 9, "{black}");
        for (num, space) in [(12, "DeviceRGB"), (14, "DeviceCMYK")] {
            let shading = at(&out, num, &["Resources", "Pattern", "P", "Shading"]);
            let shading = body(&out, shading);
            let space = format!("{:?}", Name::new(space.as_bytes()));
            assert!(shading.contains(&space), "{black}: {num}: {shading}");
        }
        for num in [4, 13] {
            let ops = painted(&out, num);
            assert!(ops.contains(&"4k".to_string()), "{black}: {num}: {ops:?}");
            assert_eq!(ops.contains(&"1g".to_string()), black, "{num}: {ops:?}");
        }
    }
}

/// A held appearance shows a glyph of the page. The page gets the converted one, the appearance
/// the original; where the originals are given up, the run is refused as before.
#[test]
fn held_appearance_keeps_its_glyph() {
    let mut d = Pdf::new(false);
    let annots = buttons(&mut d, &["/D 10 0 R"]);
    let font = "/Font<</T 50 0 R>>";
    d.page("", TEXT, "", font, &annots);
    type3(&mut d, 50, &["9 0 d0 1 0 0 rg 0 0 5 5 re f"], "", "");
    let long = format!("{}{TEXT}", "q Q ".repeat(1000));
    d.form(10, 101, &long, "", font, "");
    let mut refused = 0;
    for work in [3_000, 3_500, 4_000, 5_000, 6_000, Limits::default().work] {
        let mut limits = Limits::default();
        limits.work = work;
        let mut doc = d.open();
        match run(&mut doc, &plan(Model::Cmyk), &limits) {
            Ok(report) => {
                assert_eq!(unconverted(&report), ["obj 10 0"], "{work}");
                let out = written(&doc);
                let path = ["Resources", "Font", "T", "CharProcs", "g51"];
                let [page, down] = [3, 10].map(|num| painted(&out, at(&out, num, &path)));
                assert!(page.contains(&"4k".to_string()), "{work}: {page:?}");
                assert!(down.contains(&"3rg".to_string()), "{work}: {down:?}");
            }
            Err(error) if error.code == code::LIMIT => {}
            Err(error) => {
                assert!(error.message.contains("Type 3 font"), "{work}: {error}");
                refused += 1;
            }
        }
    }
    assert!(refused > 0, "no limit ends the share");
}

/// The page and an appearance that no print shows draw one form with `sc`, each in its own space.
/// No stream is refused by itself: the last round holds the appearance, after the first one or,
/// where a pattern was tried, after the one that tries none.
#[test]
fn last_round_holds_all() {
    for pattern in [false, true] {
        let mut d = Pdf::new(false);
        let annots = buttons(&mut d, &["/D 10 0 R"]);
        let spaces = "/ColorSpace<</S[/DeviceN[/A/B/C]/DeviceCMYK 7 0 R]>>";
        let names = if pattern { "/Pattern<</P 20 0 R>>" } else { "" };
        let page = "/DeviceRGB cs /F Do";
        d.page("", page, "/F 5 0 R", &format!("{spaces}{names}"), &annots);
        d.form(5, 101, "1 0 0 sc", "", "", "");
        let tint = "/FunctionType 4/Domain[0 1 0 1 0 1]/Range[0 1 0 1 0 1 0 1]";
        d.add(7, stream(tint, "{0}"));
        d.form(10, 102, "/S cs /F Do", "/F 5 0 R", spaces, "");
        d.tile(20, "");
        let mut doc = d.open();
        let report = run(&mut doc, &plan(Model::Cmyk), &Limits::default()).expect("held");
        let places = unconverted(&report);
        assert!(places.contains(&"obj 10 0".to_string()), "{places:?}");
        let out = written(&doc);
        let form = |num| painted(&out, at(&out, num, &["Resources", "XObject", "F"]));
        assert!(form(3).contains(&"4k".to_string()) || form(3).contains(&"4sc".to_string()));
        assert!(form(10).contains(&"3sc".to_string()), "{:?}", form(10));
    }
}

/// An image that no content draws and an object refers to, with data that cannot be read: it
/// stays, the appearance that names it is converted.
#[test]
fn unreadable_image_is_held() {
    let mut d = Pdf::new(false);
    let annots = buttons(&mut d, &["/D 10 0 R"]);
    d.page("", "", "", "", &format!("{annots}{}", held_by("9 0 R")));
    d.form(10, 101, "1 0 0 rg", "/I 9 0 R", "", "");
    let jpx = "/Type/XObject/Subtype/Image/Width 1/Height 1/Filter/JPXDecode";
    d.add(9, stream(jpx, "no codestream"));
    let mut doc = d.open();
    let before = body(&doc, 9);
    let report = run(&mut doc, &plan(Model::Cmyk), &Limits::default()).expect("held");
    assert_eq!(unconverted(&report), ["obj 9 0"], "{report}");
    let out = written(&doc);
    assert_eq!(body(&out, 9), before);
    assert!(painted(&out, 10).contains(&"4k".to_string()));
}

/// What the object `num` reaches, as text, without `/Parent` and `/P`.
fn deep(doc: &Document, num: u32) -> String {
    let (mut text, mut next, mut seen) = (String::new(), vec![num], Vec::new());
    while let Some(num) = next.pop() {
        if seen.contains(&num) {
            continue;
        }
        seen.push(num);
        text.push_str(&format!("{num}: {}\n", body(doc, num)));
        let parsed = doc.get(ObjId { num, r#gen: 0 }).expect("get");
        let object = match parsed.expect("object").body.clone() {
            Body::Stream(stream) => Object::Dict(stream.dict.clone()),
            Body::Object(object) => object.clone(),
        };
        let mut values = vec![object];
        while let Some(value) = values.pop() {
            match value {
                Object::Ref(id) => next.push(id.num),
                Object::Array(items) => values.extend(items.iter().cloned()),
                Object::Dict(dict) => values.extend(dict.iter().map(|(_, value)| value.clone())),
                _ => {}
            }
        }
    }
    text
}

/// A profile stream with `/N 3` and the entries `more`.
fn icc(bytes: &[u8], more: &str) -> String {
    let data: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    stream(
        &format!("/N 3/Filter/ASCIIHexDecode{more}"),
        &format!("{data}>"),
    )
}

/// The JPX fixture with the RGB `profile` in its `colr` (method 2; ISO 15444-1, I.5.3.3).
fn jpx(profile: &[u8]) -> Vec<u8> {
    let data: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");
    let find = |name: &[u8]| data.windows(4).position(|w| w == name).expect("box") - 4;
    let (header, color, code) = (find(b"jp2h"), find(b"colr"), find(b"jp2c"));
    let be = |length: usize| (length as u32).to_be_bytes();
    let colr = [&be(11 + profile.len())[..], b"colr\x02\0\0", profile].concat();
    let length = be(color - header + colr.len());
    let head = &data[header + 4..color];
    [&data[..header], &length, head, &colr, &data[code..]].concat()
}

const AXIAL: &str = "/Coords[0 0 9 0]/Function 77 0 R";

/// A paint in an appearance that no print shows gives the objects that the page pass gives for it
/// in a printed one; the way of a shading pattern is that of the state in which its stream began
/// (ISO 32000-2, 11.6.7).
#[test]
fn hidden_paint_is_that_of_the_page() {
    const WHITE: &str = "/WhitePoint[.9642 1 .8249]";
    let lab = format!("[/Lab<<{WHITE}/Range[10 100 -100 100]>>]");
    let space = |space: &str| format!("/ColorSpace<</C {space}>>");
    let fill = |numbers: &str| format!("/C cs 0 0 9 9 re f {numbers} sc 0 0 9 9 re f");
    let calgray = space(&format!("[/CalGray<<{WHITE}>>]"));
    let shading = "/Pattern<</P 74 0 R>>";
    let set = "/Pattern cs /P scn 0 0 9 9 re f";
    let absolute = format!("/AbsoluteColorimetric ri {set}");
    // The appearance, its printed twin, the resources, `gray: KOnly`.
    let rows = [
        (
            "ICC",
            fill(".2 .5 .7"),
            None,
            space("[/ICCBased 70 0 R]"),
            false,
        ),
        ("Lab", fill("50 20 -30"), None, space(&lab), false),
        ("CalGray", fill(".4"), None, calgray.clone(), false),
        ("CalGray, KOnly", fill(".4"), None, calgray, true),
        (
            "Separation",
            fill(".4"),
            None,
            space(&format!("[/Separation/Spot{lab} 71 0 R]")),
            false,
        ),
        ("image", "/I Do".to_string(), None, String::new(), false),
        (
            "sh",
            "/Perceptual ri /S sh".to_string(),
            None,
            "/Shading<</S 73 0 R>>".to_string(),
            false,
        ),
        (
            "shading pattern",
            set.to_string(),
            None,
            shading.to_string(),
            false,
        ),
        (
            "shading pattern after an intent",
            absolute.clone(),
            Some(set.to_string()),
            shading.to_string(),
            false,
        ),
        (
            "tiling",
            set.to_string(),
            None,
            "/Pattern<</P 75 0 R>>".to_string(),
            false,
        ),
    ];
    let rgb = transform_api::rgb(&Profiles::builtin()).to_vec();
    for (name, down, printed, more, gray) in rows {
        let converted = |content: &str, hidden: bool| {
            let mut d = Pdf::new(false);
            let annots = match hidden {
                true => buttons(&mut d, &["/D 10 0 R"]),
                false => buttons(&mut d, &[""]),
            };
            if !hidden {
                d.add(31, d.objects[&31].replace("/N 30 0 R", "/N 10 0 R"));
            }
            d.page("", "", "", "", &annots);
            d.form(10, 101, content, "/I 72 0 R", &more, "");
            d.add(70, icc(&rgb, ""));
            d.add(
                71,
                "<</FunctionType 2/Domain[0 1]/N 1/C0[100 10 0]/C1[50 20 -30]>>",
            );
            d.image(72, 21, "DeviceRGB", "102030", "");
            d.add(
                73,
                format!("<</ShadingType 2/ColorSpace/DeviceRGB{AXIAL}>>"),
            );
            d.add(74, "<</Type/Pattern/PatternType 2/Shading 73 0 R>>");
            let cell = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 4 4]\
                        /XStep 5/YStep 5/Resources<<>>";
            d.add(75, stream(cell, ".1 1 1 rg 0 0 2 2 re f"));
            d.add(
                77,
                "<</FunctionType 2/Domain[0 1]/N 1/C0[1 0 0]/C1[0 .2 1]>>",
            );
            let mut plan = plan(Model::Cmyk);
            if gray {
                plan.colors.as_mut().expect("colors").keep_black.gray =
                    ifpdf_color::KeepGray::KOnly;
            }
            let mut doc = d.open();
            let before = deep(&doc, 10);
            let report = run(&mut doc, &plan, &Limits::default());
            let report = report.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(unconverted(&report), [""; 0], "{name}: {report}");
            let after = deep(&doc, 10);
            assert_ne!(after, before, "{name}");
            after
        };
        let printed = printed.unwrap_or_else(|| down.clone());
        let [hidden, printed] = [(&down, true), (&printed, false)].map(|(c, h)| converted(c, h));
        let hidden = match name {
            // The two contents differ by the operator alone.
            "shading pattern after an intent" => {
                let after = |text: &str| text.split_once('\n').expect("form").1.to_string();
                assert_eq!(after(&hidden), after(&printed), "{name}");
                continue;
            }
            _ => hidden,
        };
        assert_eq!(hidden, printed, "{name}");
    }
}

/// A form takes the space of the hidden stream that draws it; a cell is tried in the initial state,
/// so a form called in another one stays as written.
#[test]
fn hidden_form_in_the_state_of_its_caller() {
    let mut d = Pdf::new(false);
    let annots = buttons(&mut d, &["/D 10 0 R", "/D 12 0 R"]);
    d.page("", "", "", "", &annots);
    let space = "/ColorSpace<</C[/CalRGB<</WhitePoint[.9505 1 1.089]>>]>>";
    d.form(10, 101, "/C cs /F Do", "/F 11 0 R", space, "");
    d.form(11, 102, ".2 .5 .7 sc", "", "", "");
    d.form(12, 103, "/Perceptual ri /F Do", "/F 13 0 R", "", "");
    let pattern = "/Pattern<</P 20 0 R>>";
    d.form(13, 104, "/Pattern cs /P scn", "", pattern, "");
    d.tile(20, "");
    let mut doc = d.open();
    let before = [12, 13].map(|num| body(&doc, num));
    let report = run(&mut doc, &plan(Model::Cmyk), &Limits::default()).expect("held");
    assert_eq!(unconverted(&report), ["obj 12 0"], "{report}");
    let out = written(&doc);
    assert_eq!([12, 13].map(|num| body(&out, num)), before);
    let ops = painted(&out, 11);
    assert!(ops.contains(&"4sc".to_string()), "{ops:?}");
}

/// A damaged profile that a conversion reads is told once for each stream, or for each slot of the
/// options, or for the JPX image that holds it; one that is not read, or that only a held stream names, is not told.
#[test]
fn damaged_profiles_are_told() {
    let whole = transform_api::rgb(&Profiles::builtin()).to_vec();
    // The size field of the header tells more bytes than there are.
    let damage = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        let size = u32::try_from(bytes.len()).expect("size") + 64;
        bytes[..4].copy_from_slice(&size.to_be_bytes());
        bytes
    };
    let long = damage(&whole);
    let took = "ICCBased: profile not processed (the profile does not open)";
    let paint = "/C cs .2 .5 .7 sc 0 0 9 9 re f";
    type Told<'a> = &'a [(&'a str, &'a str)];
    let rows: [(&str, Vec<u8>, &str, Told<'_>); 8] = [
        ("whole", whole.clone(), "", &[]),
        ("damaged", long.clone(), "", &[(code::CONTENT, "damaged")]),
        ("switch", long.clone(), "", &[]),
        (
            "options",
            whole.clone(),
            "",
            &[("render.profile", "damaged")],
        ),
        (
            "cut",
            whole[..100].to_vec(),
            "/Alternate/DeviceRGB",
            &[(code::CONTENT, ", /Alternate substituted")],
        ),
        (
            "cut, no alternate",
            whole[..100].to_vec(),
            "",
            &[(code::CONTENT, " and no usable /Alternate")],
        ),
        (
            "cut, JPX",
            whole[..100].to_vec(),
            "",
            &[(code::CONTENT, " and no usable /Alternate")],
        ),
        ("held", long, "", &[]),
    ];
    for (name, bytes, more, want) in rows {
        let held = name == "held";
        let mut d = Pdf::new(false);
        let annots = buttons(&mut d, &["/D 10 0 R"]);
        let space = "/ColorSpace<</C[/ICCBased 70 0 R]>>";
        let own = name == "cut, JPX";
        let content = match name {
            "held" => "",
            "cut, JPX" => "/I Do",
            _ => &format!("{paint} /I Do"),
        };
        d.page("", content, "/I 72 0 R", space, &annots);
        let down = if held {
            &format!("{paint} {INLINE}")
        } else {
            ""
        };
        d.form(10, 101, down, "", space, "");
        d.add(70, icc(&bytes, more));
        d.image(72, 21, "DeviceRGB", "102030", "");
        let image =
            d.objects[&72].replace("/ColorSpace/DeviceRGB", "/ColorSpace[/ICCBased 70 0 R]");
        d.add(72, image);
        if own {
            let data: String = jpx(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            let dict = "/Type/XObject/Subtype/Image/Width 96/Height 64\
                        /Filter[/ASCIIHexDecode/JPXDecode]";
            d.add(72, stream(dict, &format!("{data}>")));
        }
        let mut plan = plan(Model::Cmyk);
        let target = plan.colors.as_mut().expect("colors");
        target.override_embedded = name == "switch";
        if name == "options" {
            let bytes: Arc<[u8]> = damage(&target.destination).into();
            let sources = &target.sources;
            target.sources = Sources::new(sources.gray.clone(), sources.rgb.clone(), bytes.clone());
            target.destination = bytes;
        }
        let mut doc = d.open();
        let report = run(&mut doc, &plan, &Limits::default());
        let report = report.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(unconverted(&report).len(), usize::from(held), "{name}");
        let told = report.warnings.iter().filter(|w| w.code != code::UNCALLED);
        let told: Vec<_> = told.collect();
        assert_eq!(told.len(), want.len(), "{name}: {report}");
        for (warning, (code, text)) in told.iter().zip(want) {
            assert_eq!(warning.code, *code, "{name}");
            assert!(warning.message.contains(text), "{name}: {report}");
            assert_eq!(
                warning.message.starts_with(took),
                name.starts_with("cut"),
                "{name}"
            );
            let places: &[&str] = match *code == code::CONTENT {
                true if own => &["obj 72 0"],
                true => &["obj 70 0"],
                false => &[],
            };
            assert_eq!(warning.places, places, "{name}");
        }
    }
}

/// A damaged profile inside `/Colorants` of a space that the page paints in is told once, with
/// its place, also where a form that no page shows, left as written, paints in it too.
#[test]
fn a_damaged_profile_of_a_colorant_is_told_once() {
    let mut bytes = transform_api::rgb(&Profiles::builtin()).to_vec();
    let size = u32::try_from(bytes.len()).expect("size") + 64;
    bytes[..4].copy_from_slice(&size.to_be_bytes());
    let tint = |n: usize| {
        let ends = ["0 ".repeat(n), "1 ".repeat(n)];
        format!(
            "<</FunctionType 2/Domain[0 1]/N 1/C0[{}]/C1[{}]>>",
            ends[0], ends[1]
        )
    };
    let part = format!("[/Separation/Spot[/ICCBased 70 0 R]{}]", tint(3));
    let space = format!(
        "/ColorSpace<</C[/DeviceN[/Spot]/DeviceRGB {}<</Colorants<</Spot {part}>>>>]>>",
        tint(3)
    );
    let paint = "/C cs .5 scn 0 0 9 9 re f /C cs .2 scn 0 0 9 9 re f";
    for (name, down) in [("page", ""), ("both", paint)] {
        let mut d = Pdf::new(false);
        let annots = buttons(&mut d, &["/D 10 0 R"]);
        d.page("", paint, "", &space, &annots);
        d.form(10, 101, down, "", &space, "");
        d.add(70, icc(&bytes, ""));
        let mut doc = d.open();
        let report = run(&mut doc, &plan(Model::Cmyk), &Limits::default()).expect(name);
        let told: Vec<_> = report
            .warnings
            .iter()
            .filter(|w| w.code == code::CONTENT)
            .collect();
        assert_eq!(told.len(), 1, "{name}: {report}");
        assert!(told[0].message.contains("damaged"), "{name}: {report}");
        assert_eq!(told[0].places, ["obj 70 0"], "{name}");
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

/// Tiling patterns from object 100 that no page paints with, each with `cells`, its `/ColorSpace`
/// entries and content.
fn unpainted_tiles(d: &mut Pdf, cells: &[(String, String)]) -> String {
    let mut names = String::new();
    for (num, (spaces, content)) in (100..).zip(cells) {
        names.push_str(&format!("/P{num} {num} 0 R"));
        let tile = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 4 4]/XStep 5";
        let own = format!("{tile}/YStep 5/Resources<</ColorSpace<<{spaces}>>>>");
        d.add(num, stream(&own, content));
    }
    format!("/Pattern<<{names}>>")
}

/// A try compares what it has with every painted result of the tint function that it shares with
/// the page, and that is work of the try, also where it does not hold: many of them leave no work
/// for the stream after them. So is the search for a space among those that the page only selects.
/// Within the limit the streams are converted.
#[test]
fn comparisons_of_tries_are_charged() {
    let (results, count) = (200, 1_000);
    let space = |i: usize| format!("/Z{i}[/Separation/Spot{i} 8 0 R 9 0 R]");
    let spaces: String = (0..results).map(space).collect();
    let kept = |content: &str, mut cells: Vec<(String, String)>, work: Option<u64>| {
        let mut d = Pdf::new(false);
        cells.push((String::new(), CMYK.to_string()));
        let tiles = unpainted_tiles(&mut d, &cells);
        let more = format!("/ColorSpace<<{spaces}>>{tiles}");
        d.page("", content, "", &more, "");
        d.add(8, "[/CalGray<</WhitePoint[.9505 1 1.089]>>]");
        d.add(9, "<</FunctionType 2/Domain[0 1]/N 1/C0[1]/C1[0]>>");
        // The alternate is written as DeviceGray and the function is kept: sampling it would cost
        // far more than the comparisons.
        let mut plan = plan(Model::Rgb);
        let target = plan.colors.as_mut().expect("colours");
        target.keep_black.gray = KeepGray::KOnly;
        let mut limits = Limits::default();
        limits.work = work.unwrap_or(limits.work);
        let report = run(&mut d.open(), &plan, &limits);
        unconverted(&report.unwrap_or_else(|e| panic!("{work:?}: {e}"))).len()
    };
    let paint = |i: usize| format!("/Z{i} cs .4 scn 0 0 9 9 re f ");
    let tries = |count: usize| vec![(space(0), paint(0)); count];
    let work = Some((results * count) as u64);

    let painted: String = (0..results).map(paint).collect();
    assert_eq!(kept(&painted, tries(3), None), 0);
    // The last result has another intent than the tries: all before it are compared.
    let other = format!("{painted}/Saturation ri {}", paint(0));
    assert_eq!(kept(&other, tries(count), None), count);
    assert_eq!(kept(&other, tries(count), work), count + 1);

    let select = |i: usize| format!("/Z{i} cs ");
    let selected: String = (1..results).map(select).collect();
    let selected = paint(0) + &selected;
    let last = vec![(space(results - 1), select(results - 1).repeat(count))];
    assert_eq!(kept(&selected, last.clone(), None), 0);
    assert!(kept(&selected, last, work) > 0);
}

/// The bytes held for the streams that nothing calls count together against
/// [`Limits::memory`], not for each stream or operator alone.
#[test]
fn memory_of_uncalled_streams_adds_up() {
    let kept = |tries: usize, memory: usize| {
        let mut d = Pdf::new(false);
        let cells: Vec<_> = (0..tries)
            .map(|i| {
                let space = format!("/Z[/Separation/Spot{i}/DeviceRGB {} 0 R]", 10 + i);
                (space, "/Z cs .4 scn 0 0 9 9 re f".to_string())
            })
            .collect();
        let tiles = unpainted_tiles(&mut d, &cells);
        d.page("", "0 g", "", &tiles, "");
        for i in 0..tries {
            let ink = format!("<</FunctionType 2/Domain[0 1]/N 1/C0[1 1 1]/C1[1 0 .{i}]>>");
            d.add(10 + i as u32, ink);
        }
        let mut limits = Limits::default();
        limits.memory = memory;
        let report = run(&mut d.open(), &plan(Model::Cmyk), &limits);
        unconverted(&report.unwrap_or_else(|e| panic!("{tries} {memory}: {e}"))).len()
    };
    // One stream holds less than `room`, eight hold more; what does not fit stays as written.
    // From 1,024 on: the record of the page's own operator counts too, and takes some 370 bytes.
    let room = (10..20)
        .map(|bits| 1 << bits)
        .find(|memory| kept(1, *memory) == 0);
    let room = room.expect("one stream");
    assert_eq!(kept(8, Limits::default().memory), 0);
    let left = kept(8, 2 * room);
    assert!((1..8).contains(&left), "{room}: {left}");
}

/// A tiling pattern that nothing paints with calls a form of the page, which turns overprint on
/// after many calls. The calls that wait fill the memory for a while: the form is looked at to its
/// end or the pattern stays as written, whatever the limit.
#[test]
fn a_form_that_fills_the_memory_is_not_passed_over() {
    let with = |memory: usize| {
        let mut d = Pdf::new(false);
        let form = "/Type/XObject/Subtype/Form/BBox[0 0 9 9]";
        let state = "/ExtGState<</S<</OP true/op true/OPM 1>>>>";
        let own = format!("{form}/Resources<</XObject<</G 6 0 R>>{state}>>");
        d.add(5, stream(&own, &("/G Do ".repeat(8_000) + "/S gs")));
        d.add(6, stream(form, ""));
        let tiles = unpainted_tiles(&mut d, &[(String::new(), String::new())]);
        let tile = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 9";
        let own = format!("{tile}/YStep 9/Resources<</XObject<</F 5 0 R>>>>");
        d.add(100, stream(&own, "1 0 0 rg 0 0 9 9 re f /F Do"));
        d.page("", "/F Do", "/F 5 0 R", &tiles, "");
        let mut plan = plan(Model::Cmyk);
        plan.colors.as_mut().expect("colors").overprint = Overprint::Visible;
        let mut limits = Limits::default();
        limits.memory = memory;
        match run(&mut d.open(), &plan, &limits) {
            Ok(report) => Some(unconverted(&report)),
            Err(error) => {
                assert_eq!(error.code, code::LIMIT, "{memory}: {error}");
                None
            }
        }
    };
    const STEP: usize = 16 << 10;
    let left = Some(vec!["obj 100 0".to_string()]);
    assert_eq!(with(Limits::default().memory), left);
    // The calls that wait take 128 KB: the first limits that the run passes are in that.
    let first = (1..256).find(|steps| with(steps * STEP).is_some());
    let first = first.expect("a limit that the run passes");
    for steps in first..first + 16 {
        assert_eq!(with(steps * STEP), left, "{steps}");
    }
}

/// Two pages share an appearance that no print shows. Their `/DefaultGray` are equal under two
/// numbers: it is converted; they differ: it stays as written; another name that begins with
/// `Default` is no default colour space (ISO 32000-2, 8.6.5.6).
#[test]
fn defaults_of_pages_by_content() {
    let with = |name: &str, other: &str, beside: &str| {
        let mut d = Pdf::new(false);
        let cal = |gamma: &str| format!("[/CalGray<</WhitePoint[.9505 1 1.089]/Gamma {gamma}>>]");
        d.add(20, cal("2"));
        d.add(21, cal(other));
        d.add(22, "22 0 R");
        d.form(30, 1, "0 g", "", "", "");
        // It sets no colour: one that does stays as written under any `/Default*`.
        d.form(31, 9, "", "", "", "");
        for page in [20, 21] {
            let space = format!("/ColorSpace<<{beside}/{name} {page} 0 R>>");
            d.page("", "0 0 9 9 re f", "", &space, "/Annots[32 0 R]");
            let body = d.objects[&3].clone();
            d.add(page + 20, body);
        }
        let annot = "/Type/Annot/Subtype/Widget/FT/Btn/T(b)/F 4/Rect[0 0 9 9]";
        d.add(32, format!("<<{annot}/AP<</N 30 0 R/D<</X 31 0 R>>>>>>"));
        d.add(2, "<</Type/Pages/Kids[40 0 R 41 0 R]/Count 2>>");
        let report = run(&mut d.open(), &plan(Model::Rgb), &Limits::default());
        let report = report.expect("run");
        println!("{name} {other}: {report}");
        (report.uncalled.down, report.uncalled_kept)
    };
    assert_eq!(with("DefaultGray", "2", ""), (1, 0));
    assert_eq!(with("DefaultGray", "1", ""), (0, 1));
    assert_eq!(with("DefaultX", "1", ""), (1, 0));
    // The entry beside it cannot be read.
    assert_eq!(with("DefaultGray", "1", "/Bad 22 0 R"), (0, 1));
}

/// Fonts that share their glyphs, each with an `/XObject` of its own: each glyph keeps where every
/// font finds its names, and that counts.
#[test]
fn sources_of_glyphs_count_against_memory() {
    let mut d = images(false, "", 1, "");
    let procs: String = (0..1_000)
        .map(|i| format!("/g{i} {} 0 R", 1_000 + i))
        .collect();
    d.add(8, format!("<<{procs}>>"));
    for num in 1_000..2_000 {
        d.add(num, stream("", "9 0 d0 0 0 1 1 re f"));
    }
    let (mut fonts, mut text) = (String::new(), "BT ".to_string());
    for num in 100..200 {
        fonts.push_str(&format!("/T{num} {num} 0 R"));
        text.push_str(&format!("/T{num} 9 Tf (a) Tj "));
        d.add(
            num,
            format!(
                "<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]\
                 /FirstChar 97/LastChar 97/Widths[9]/Encoding<</Differences[97/g0]>>\
                 /CharProcs 8 0 R/Resources<</XObject<</X{num} 6 0 R>>>>>>"
            ),
        );
    }
    d.cmyk(6, 2, "");
    d.add(4, stream("", &(text + "ET")));
    let page = d.objects[&3].replace("/Resources<<", &format!("/Resources<</Font<<{fonts}>>"));
    d.add(3, page);
    let with = |memory: usize| {
        let mut limits = Limits::default();
        limits.memory = memory;
        let report = run(&mut d.open(), &plan(Model::Rgb), &limits);
        report.map(|_| ()).map_err(|e| e.code)
    };
    assert_eq!(with(1 << 30), Ok(()));
    assert_eq!(with(2 << 20), Err(code::LIMIT.to_string()));
}

/// Two Type 3 fonts written in the `/Font` of an appearance that no page shows, each with resources
/// of its own: every glyph is tried by itself, and it and the spaces of its font come out as in the
/// same file with the fonts in objects of their own.
#[test]
fn fonts_written_in_a_hidden_appearance() {
    let of = |direct: bool| {
        let mut d = Pdf::new(false);
        let ap = buttons(&mut d, &["/D 20 0 R"]);
        d.page("", "", "", "", &ap);
        d.add(40, icc(transform_api::rgb(&Profiles::builtin()), ""));
        let mut fonts = String::new();
        for (num, space) in [
            (50, "[/ICCBased 40 0 R]"),
            (52, "[/CalRGB<</WhitePoint[0.9505 1 1.089]>>]"),
        ] {
            let names = format!("/ColorSpace<</C {space}>>");
            type3(
                &mut d,
                num,
                &["9 0 d0 /C cs 1 0 0 sc 0 0 1 1 re f"],
                "",
                &names,
            );
            let font = d.objects.get(&num).expect("font").clone();
            match direct {
                true => fonts.push_str(&format!("/T{num} {font}")),
                false => fonts.push_str(&format!("/T{num} {num} 0 R")),
            }
        }
        d.add(
            20,
            stream(
                &format!("/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<</Font<<{fonts}>>>>"),
                "0 g 0 0 1 1 re f",
            ),
        );
        let mut doc = d.open();
        let report = run(&mut doc, &plan(Model::Cmyk), &Limits::default()).expect("run");
        let glyphs = [51, 53].map(|num| body(&doc, num));
        let Body::Stream(form) = &doc.get(ObjId { num: 20, r#gen: 0 }).unwrap().unwrap().body
        else {
            panic!("no form");
        };
        let spaces = ["T50", "T52"].map(|font| {
            let mut value = Object::Dict(form.dict.clone());
            for key in ["Resources", "Font", font, "Resources", "ColorSpace", "C"] {
                if let Object::Ref(id) = value {
                    let Body::Object(object) = &doc.get(id).unwrap().unwrap().body else {
                        panic!("{key}");
                    };
                    value = object.clone();
                }
                value = value
                    .as_dict()
                    .expect(key)
                    .get(key.as_bytes())
                    .expect(key)
                    .clone();
            }
            format!("{value:?}")
        });
        (glyphs, spaces, unconverted(&report))
    };
    let (direct, apart) = (of(true), of(false));
    assert!(apart.2.is_empty(), "{:?} {:?}", apart.2, apart.1);
    assert_eq!(direct, apart);
}

/// An operand too many changes nothing in an appearance that no page shows: the space of `cs`, the
/// numbers of `rg`, the form of `Do`.
#[test]
fn an_operand_too_many_in_a_hidden_appearance() {
    let of = |content: &str| {
        let mut d = Pdf::new(false);
        let ap = buttons(&mut d, &["/D 20 0 R"]);
        d.page("", "", "", "", &ap);
        d.add(40, icc(transform_api::rgb(&Profiles::builtin()), ""));
        let form = "/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<<";
        d.add(
            20,
            stream(
                &format!("{form}/ColorSpace<</I[/ICCBased 40 0 R]>>/XObject<</F 21 0 R>>>>"),
                content,
            ),
        );
        d.add(21, stream(&format!("{form}>>"), "1 0 0 sc 0 0 1 1 re f"));
        let mut doc = d.open();
        let report = run(&mut doc, &plan(Model::Cmyk), &Limits::default()).expect("run");
        let text = |num: u32| {
            let ops = operators(&doc, OpTarget::Stream(ObjId { num, r#gen: 0 }));
            let ops = ops.expect("operators");
            let ops = ops
                .iter()
                .map(|op| format!("{:?} {:?}", op.operands, op.name));
            ops.collect::<Vec<_>>().join("\n").replace("Int(9), ", "")
        };
        (
            [20, 21].map(text),
            at(&doc, 20, &["Resources", "ColorSpace", "I"]),
            unconverted(&report),
        )
    };
    for content in [
        "9 /I cs 1 0 0 sc 0 0 1 1 re f",
        "9 1 0 0 rg 0 0 1 1 re f",
        "/I cs 9 /F Do",
    ] {
        assert_eq!(of(content), of(&content.replace("9 ", "")), "{content}");
    }
}
