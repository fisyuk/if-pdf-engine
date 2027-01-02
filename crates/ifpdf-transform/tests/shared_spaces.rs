//! A soft mask that inherits its colour, and one colour space painted under several
//! rendering intents.
use std::sync::Arc;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{ColorTarget, Limits, Model, Plan, Report, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";

fn plan() -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile(SRGB),
        profile(P),
    );
    let mut plan = Plan::default();
    plan.colors = Some(ColorTarget::new(profile(P), sources));
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// 1 — catalog, 2 — pages, 3 — the page, 4 — its content, then `rest` from number 5.
fn document(page: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << {page} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest);
    open(&objects)
}

fn open(objects: &[Vec<u8>]) -> Document {
    let bytes = ifpdf_cos::testing::document(objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// The operators of the stream `num` as rows 'operands operator'.
fn ops(doc: &Document, num: u32) -> Vec<String> {
    operators(doc, OpTarget::Stream(ObjId { num, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

fn refused(name: &str, mut doc: Document, plan: &Plan, code: &str, text: &str) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error:?}");
    assert!(error.message.contains(text), "{name}: {error:?}");
    assert!(!error.places.is_empty(), "{name}: {error}");
    assert_eq!(saved(&doc), before, "{name}: the document is changed");
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 10 10]";
const GROUP: &str = "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency >>";

/// T1: under an alpha mask an operator in an inherited space that the conversion makes a Device
/// space is cut, wherever it stands; the tint of a Separation stays. At CMYK the new space has four
/// components, the operands three.
#[test]
fn alpha_mask_cuts_inherited_operands() {
    let icc = profile(SRGB);
    type Row<'a> = (&'a str, &'a str, &'a str, u32, &'a str, &'a [&'a str]);
    let rows: [Row<'_>; 5] = [
        (
            "sc in ICC RGB",
            "/CS0 cs 0.2 0.5 0.9 sc /E1 gs 0 0 6 6 re f",
            "0 0 0 sc 0 0 9 9 re f",
            5,
            "",
            &["0 0 9 9 re", "f"],
        ),
        (
            "SC in DeviceRGB in a form of the mask",
            "1 0 0 RG /E1 gs 0 0 6 6 re f",
            "/F Do",
            6,
            "0 0 0 SC 0 0 9 9 re S",
            &["0 0 9 9 re", "S"],
        ),
        (
            "two sc",
            "1 0 0 rg /E1 gs 0 0 6 6 re f",
            "0 0 0 sc 0 0 9 9 re f 1 1 1 sc 0 0 5 5 re f",
            5,
            "",
            &["0 0 9 9 re", "f", "0 0 5 5 re", "f"],
        ),
        (
            "paint only",
            "1 0 0 rg /E1 gs 0 0 6 6 re f",
            "0 0 9 9 re f",
            5,
            "",
            &["0 0 9 9 re", "f"],
        ),
        (
            "scn in a Separation",
            "/CS1 cs 1 scn /E1 gs 0 0 6 6 re f",
            "0.5 scn 0 0 9 9 re f",
            5,
            "",
            &["0.5 scn", "0 0 9 9 re", "f"],
        ),
    ];
    for (name, page, mask, num, form, expected) in rows {
        let mut doc = document(
            "/ExtGState << /E1 << /SMask << /S /Alpha /G 5 0 R >> >> >> /ColorSpace << /CS0 [/ICCBased 7 0 R] /CS1 [/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>] >>",
            page,
            vec![
                stream(
                    &format!("{GROUP} /Resources << /XObject << /F 6 0 R >> >>"),
                    mask.as_bytes(),
                ),
                stream(FORM, form.as_bytes()),
                stream("/N 3", &icc),
            ],
        );
        run(&mut doc, &plan(), &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(ops(&doc, num), expected, "{name}");
    }
}

/// T2: what an alpha mask does not lift: the colour counts under a luminosity mask inside it, in
/// another run of the stream of a cut, and in the operand count of a pattern's converted base.
#[test]
fn alpha_mask_refusals() {
    let cell = "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>";
    let rows = [
        (
            "a luminosity mask inside",
            "1 0 0 rg /E1 gs 0 0 6 6 re f",
            "/E2 gs 0 0 9 9 re f",
            "0 0 9 9 re f",
        ),
        (
            "a stream under both masks",
            "1 0 0 rg /E1 gs 0 0 6 6 re f 0 g /E2 gs 0 0 6 6 re f",
            "/F Do",
            "/DeviceRGB cs /F Do",
        ),
        (
            "a stream also drawn by Do",
            "1 0 0 rg q /E1 gs 0 0 6 6 re f Q /F Do",
            "/F Do",
            "",
        ),
        (
            "operands of a pattern with a base",
            "/CSP cs 1 0 0 /P1 scn /E1 gs 0 0 6 6 re f",
            "0 0 1 /P1 scn 0 0 9 9 re f",
            "",
        ),
    ];
    for (name, page, alpha, luminosity) in rows {
        let states = "/ExtGState << /E1 << /SMask << /S /Alpha /G 5 0 R >> >> /E2 << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
        let objects = "/XObject << /F 7 0 R >> /Pattern << /P1 8 0 R >>";
        let resources = format!("/Resources << {states} {objects} >>");
        let doc = document(
            &format!("{states} {objects} /ColorSpace << /CSP [/Pattern /DeviceRGB] >>"),
            page,
            vec![
                stream(&format!("{GROUP} {resources}"), alpha.as_bytes()),
                stream(
                    &format!("{GROUP} /Resources << {objects} >>"),
                    luminosity.as_bytes(),
                ),
                stream(FORM, b"0 0 1 sc 0 0 9 9 re f"),
                stream(cell, b"0 0 1 1 re f"),
            ],
        );
        refused(name, doc, &plan(), code::NOT_READY, "soft mask inherits");
    }
}

/// The conversion to RGB, where the DeviceCMYK alternate of a Separation is converted.
fn rgb() -> Plan {
    let mut plan = plan();
    let target = plan.colors.as_mut().expect("colors");
    target.model = Model::Rgb;
    target.destination = profile(SRGB);
    plan
}

fn converted(name: &str, doc: &mut Document) -> Report {
    run(doc, &rgb(), &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

/// Objects 5 — the Separation /Spot over DeviceCMYK, 6 — its tint function; then `rest` from 7.
fn spot(page: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"[/Separation /Spot /DeviceCMYK 6 0 R]".to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.3 0 0.1] /N 1 >>".to_vec(),
    ];
    objects.extend(rest);
    document(page, content, objects)
}

/// Objects 5 — a DeviceN of two inks over DeviceCMYK with `attributes`, 6 — its tint function,
/// 7 and 8 — a Separation of the first ink and its function, for `/Colorants`.
fn two_inks(content: &str, attributes: &str) -> Document {
    let tint = b"{ 0.3 mul exch dup 0.6 mul exch 0.2 mul 0 }";
    let content = content.replace("1 scn", "1 0.5 scn");
    let objects = vec![
        format!("[/DeviceN [/Spot /Other] /DeviceCMYK 6 0 R {attributes}]").into_bytes(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            tint,
        ),
        b"[/Separation /Spot /DeviceCMYK 8 0 R]".to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.3 0 0.1] /N 1 >>".to_vec(),
    ];
    document(CS0, &content, objects)
}

/// A setting of the space `name`, painted.
fn paint(name: &str) -> String {
    format!("/{name} cs 1 scn 0 0 1 1 re f ")
}

/// The space `name` set and painted three times: under RelativeColorimetric, Saturation and
/// RelativeColorimetric.
fn three(name: &str) -> String {
    let set = paint(name);
    format!("{set}/Saturation ri {set}/RelativeColorimetric ri {set}")
}

const CS0: &str = "/ColorSpace << /CS0 5 0 R >>";

/// The operands of the `cs` operators of the stream `num`.
fn settings(doc: &Document, num: u32) -> Vec<String> {
    ops(doc, num)
        .iter()
        .filter_map(|row| row.strip_suffix(" cs").map(str::to_string))
        .collect()
}

/// The object `num` as written: the dictionary or value, and the data.
fn written(doc: &Document, num: u32) -> (Object, Vec<u8>) {
    let value = doc
        .value(ObjId::new(num, 0))
        .expect("value")
        .expect("object");
    match value.stream() {
        Some(stream) => (Object::Dict(stream.dict.clone()), stream.data.to_vec()),
        None => (value.object().expect("object").clone(), Vec::new()),
    }
}

/// The value of `/Resources /<category> /<name>` of the page or form `holder`.
fn resource(doc: &Document, holder: u32, category: &str, name: &str) -> Option<Object> {
    let (holder, _) = written(doc, holder);
    let resources = holder.as_dict()?.get(b"Resources")?.as_dict()?;
    let entries = resources.get(category.as_bytes())?.as_dict()?;
    entries.get(name.as_bytes()).cloned()
}

/// The space `name` of `holder`: its ink and the samples of its tint function.
fn space(doc: &Document, holder: u32, name: &str) -> (String, Vec<u8>) {
    let entry = resource(doc, holder, "ColorSpace", name).expect(name);
    let (array, _) = written(doc, entry.as_ref_id().expect("indirect").num);
    let Object::Array(items) = array else {
        panic!("{name}: {array:?}")
    };
    assert_eq!(show(&items[2]), "/DeviceRGB", "{name}");
    (show(&items[1]), function(doc, &items))
}

/// The samples of the tint function of a Separation or DeviceN array.
fn function(doc: &Document, items: &[Object]) -> Vec<u8> {
    let tint = doc
        .value(items[3].as_ref_id().expect("function"))
        .expect("value")
        .expect("object");
    let mut samples = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 30);
    doc.decode(tint.stream().expect("stream"), 1 << 30, &mut work, |b| {
        samples.extend_from_slice(b)
    })
    .expect("decode");
    samples
}

/// The samples of the function of the entry `/Spot` of `/Colorants` of the DeviceN `name`.
fn colorant(doc: &Document, name: &str) -> Vec<u8> {
    let read = |object: &Object| match object {
        Object::Ref(id) => written(doc, id.num).0,
        direct => direct.clone(),
    };
    let array = read(&resource(doc, 3, "ColorSpace", name).expect(name));
    let Object::Array(items) = array else {
        panic!("{name}: {array:?}")
    };
    let attributes = read(&items[4]);
    let colorants = read(attributes.as_dict().unwrap().get(b"Colorants").expect(name));
    let entry = read(colorants.as_dict().unwrap().get(b"Spot").expect(name));
    let Object::Array(items) = entry else {
        panic!("{name}: {entry:?}")
    };
    assert_eq!(show(&items[2]), "/DeviceRGB", "{name}");
    function(doc, &items)
}

/// The samples of the tint function at the target under one intent for all.
fn samples(intent: &str) -> Vec<u8> {
    let mut doc = spot(CS0, &format!("/{intent} ri {}", paint("CS0")), Vec::new());
    assert_eq!(converted(intent, &mut doc).space_versions, 0);
    space(&doc, 3, "CS0").1
}

/// T3: a `cs` gets the function of the intent it is painted under. The space keeps, under its own
/// name, the function of the most settings, or that of a use with no operator to edit.
#[test]
fn separation_under_two_intents() {
    let (relative, saturation) = (samples("RelativeColorimetric"), samples("Saturation"));
    assert_ne!(relative, saturation);
    let is = |doc: &Document, name: &str, ink: &str, samples: &[u8]| {
        let (found, tint) = space(doc, 3, name);
        assert_eq!(found, ink, "{name}");
        assert!(tint == samples, "{name}: the function of another intent");
    };

    let mut doc = spot(CS0, &three("CS0"), Vec::new());
    assert_eq!(converted("a", &mut doc).space_versions, 1);
    assert_eq!(settings(&doc, 4), ["/CS0", "/CV0", "/CS0"], "a");
    is(&doc, "CS0", "/Spot", &relative);
    is(&doc, "CV0", "/Spot", &saturation);

    let image =
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace 5 0 R";
    let mut doc = spot(
        &format!("{CS0} /XObject << /Im 7 0 R >>"),
        &format!("{}/Saturation ri /Im Do", three("CS0")),
        vec![stream(image, &[128])],
    );
    converted("b", &mut doc);
    assert_eq!(settings(&doc, 4), ["/CV0", "/CS0", "/CV0"], "b");
    is(&doc, "CS0", "/Spot", &saturation);
    is(&doc, "CV0", "/Spot", &relative);

    let mut doc = spot(
        "/ColorSpace << /CS0 5 0 R /CS1 7 0 R >>",
        &format!("{}{}", three("CS0"), three("CS1")),
        vec![b"[/Separation /Other /DeviceCMYK 6 0 R]".to_vec()],
    );
    assert_eq!(converted("c", &mut doc).space_versions, 2);
    let expected = ["/CS0", "/CV0", "/CS0", "/CS1", "/CV1", "/CS1"];
    assert_eq!(settings(&doc, 4), expected, "c");
    is(&doc, "CS0", "/Spot", &relative);
    is(&doc, "CV0", "/Spot", &saturation);
    is(&doc, "CS1", "/Other", &relative);
    is(&doc, "CV1", "/Other", &saturation);

    let mut only = two_inks(&format!("/Saturation ri {}", paint("CS0")), "");
    assert_eq!(converted("d, one intent", &mut only).space_versions, 0);
    let mut doc = two_inks(&three("CS0"), "");
    assert_eq!(converted("d", &mut doc).space_versions, 1);
    assert_eq!(settings(&doc, 4), ["/CS0", "/CV0", "/CS0"], "d");
    assert!(space(&doc, 3, "CV0") == space(&only, 3, "CS0"), "d");
    assert!(space(&doc, 3, "CV0") != space(&doc, 3, "CS0"), "d");
}

/// A DeviceN with `/Colorants` under three intents: in each of its spaces the tint function and
/// that of the entry are those of a document with this intent alone.
#[test]
fn colorants_of_a_version() {
    let attributes = "<< /Colorants << /Spot 7 0 R >> >>";
    let intents = ["RelativeColorimetric", "Saturation", "Perceptual"];
    let set = |intent: &str| format!("/{intent} ri {}", paint("CS0"));
    let mut doc = two_inks(&intents.map(set).concat(), attributes);
    converted("three intents", &mut doc);
    let names = settings(&doc, 4);
    assert_eq!(names.len(), 3);
    let mut seen = std::collections::BTreeSet::new();
    for (intent, name) in intents.iter().zip(&names) {
        let mut only = two_inks(&set(intent), attributes);
        assert_eq!(converted(intent, &mut only).space_versions, 0);
        let name = name.trim_start_matches('/');
        assert!(space(&doc, 3, name) == space(&only, 3, "CS0"), "{intent}");
        let entry = colorant(&doc, name);
        assert!(entry == colorant(&only, "CS0"), "{intent}: /Colorants");
        seen.insert(entry);
    }
    assert_eq!(seen.len(), 3, "the intents differ");
}

/// T4: the setting is known through `q`/`Q` and in a called form; its new name is in every
/// dictionary it ran with, and not in what a soft mask keeps.
#[test]
fn versions_across_streams_and_dictionaries() {
    let form = format!("0 0 1 1 re f {}", paint("CS0"));
    let form = stream(&format!("{FORM} /Resources << {CS0} >>"), form.as_bytes());
    let caller = format!(
        "{0}{0}{0}/CS0 cs q /DeviceGray cs 0 sc 0 0 1 1 re f Q /Saturation ri /F Do",
        paint("CS0")
    );
    let on_page = ["/CS0", "/CS0", "/CS0", "/CV0", "/DeviceGray"];
    let array = |doc: &Document, holder: u32| resource(doc, holder, "ColorSpace", "CV0");

    let mut doc = spot(
        &format!("{CS0} /XObject << /F 7 0 R >>"),
        &caller,
        vec![form.clone()],
    );
    assert_eq!(converted("a", &mut doc).space_versions, 1);
    assert_eq!(settings(&doc, 4), on_page, "a");
    assert_eq!(settings(&doc, 7), ["/CV0"], "a");
    assert!(array(&doc, 3).is_some(), "a");
    assert_eq!(array(&doc, 3), array(&doc, 7), "a");

    let mut doc = spot(
        &format!(
            "{CS0} /XObject << /F 7 0 R >> /ExtGState << /E1 << /SMask << /S /Luminosity /G 8 0 R >> >> >>"
        ),
        &format!("q /E1 gs 0 g 0 0 1 1 re f Q {caller}"),
        vec![
            form,
            stream(
                &format!("{GROUP} /Resources << /XObject << /F 7 0 R >> >>"),
                b"0 g /F Do",
            ),
        ],
    );
    let before = written(&doc, 7);
    converted("b", &mut doc);
    assert_eq!(
        written(&doc, 7),
        before,
        "b: the form of the mask is changed"
    );
    assert_eq!(settings(&doc, 4), on_page, "b");
    let copy = resource(&doc, 3, "XObject", "F").and_then(|f| f.as_ref_id());
    let copy = copy.expect("b: the copy").num;
    assert_ne!(copy, 7, "b");
    assert_eq!(settings(&doc, copy), ["/CV0"], "b");
    assert_eq!(array(&doc, 3), array(&doc, copy), "b");
    let saturation = samples("Saturation");
    assert!(space(&doc, copy, "CV0").1 == saturation, "b");

    // Without its own /Resources the form reads those of the page, here an object of their own.
    let mut doc = open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Resources 9 0 R >>".to_vec(),
        stream(
            "",
            format!("q /E1 gs 0 g 0 0 1 1 re f Q {0}{0}/Saturation ri /F Do", paint("CS0")).as_bytes(),
        ),
        b"[/Separation /Spot /DeviceCMYK 6 0 R]".to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.3 0 0.1] /N 1 >>".to_vec(),
        stream(FORM, paint("CS0").as_bytes()),
        stream(
            &format!("{GROUP} /Resources << /XObject << /F 7 0 R >> >>"),
            b"0 g /F Do",
        ),
        format!("<< {CS0} /XObject << /F 7 0 R >> /ExtGState << /E1 << /SMask << /S /Luminosity /G 8 0 R >> >> >> >>").into_bytes(),
    ]);
    let before = written(&doc, 7);
    converted("b, no resources", &mut doc);
    assert_eq!(
        written(&doc, 7),
        before,
        "b: the form of the mask is changed"
    );
    assert_eq!(settings(&doc, 4), ["/CS0", "/CS0"], "b");

    let set = paint("CS0");
    let mut doc = two_pages(&format!("{set}{set}/Saturation ri {set}"), "4 0 R", b"");
    assert_eq!(converted("c", &mut doc).space_versions, 1);
    assert_eq!(settings(&doc, 4), ["/CS0", "/CS0", "/CV0"], "c");
    assert!(array(&doc, 3).is_some(), "c");
    assert_eq!(array(&doc, 3), array(&doc, 7), "c");
}

/// A value written for the region names the copies. A form drawn by the page and by a soft mask
/// is copied with the Separation 5; the copy keeps no way to the DeviceCMYK original through an
/// `/Indexed` array over 5, neither in its `/ColorSpace` nor in the image it draws.
#[test]
fn indexed_over_a_copied_space() {
    const INDEXED: &str = "[/Indexed 5 0 R 1 <00FF>]";
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {INDEXED}"
        ),
        &[0, 1],
    );
    let base = |doc: &Document, value: Option<Object>| -> Object {
        let Some(Object::Array(items)) = value else {
            panic!("no array: {value:?}");
        };
        let space = items[1].as_ref_id().expect("the base");
        let (space, _) = written(doc, space.num);
        let Object::Array(space) = space else {
            panic!("the base: {space:?}");
        };
        space[2].clone()
    };
    for (name, resources, content) in [
        (
            "resources",
            format!("/ColorSpace << /CS0 5 0 R /I {INDEXED} >>"),
            "/CS0 cs 1 scn 0 0 1 1 re f /I cs 1 sc 1 1 2 2 re f",
        ),
        (
            "image",
            format!("{CS0} /XObject << /Im 9 0 R >>"),
            "/CS0 cs 1 scn 0 0 1 1 re f /Im Do",
        ),
    ] {
        let mut doc = spot(
            "/XObject << /F 7 0 R >> /ExtGState << /E1 << /SMask << /S /Luminosity /G 8 0 R >> >> >>",
            "/F Do q /E1 gs 0 g 0 0 1 1 re f Q",
            vec![
                stream(
                    &format!("{FORM} /Resources << {resources} >>"),
                    content.as_bytes(),
                ),
                stream(
                    &format!("{GROUP} /Resources << /XObject << /F 7 0 R >> >>"),
                    b"0 g /F Do",
                ),
                image.clone(),
            ],
        );
        converted(name, &mut doc);
        let copy = resource(&doc, 3, "XObject", "F").and_then(|f| f.as_ref_id());
        let copy = copy.expect("the copy").num;
        assert_ne!(copy, 7, "{name}");
        let indexed = |holder: u32| match name {
            "image" => {
                let image = resource(&doc, holder, "XObject", "Im").and_then(|i| i.as_ref_id());
                let (dict, _) = written(&doc, image.expect("the image").num);
                dict.as_dict()?.get(b"ColorSpace").cloned()
            }
            _ => resource(&doc, holder, "ColorSpace", "I"),
        };
        let name_of = |text: &str| Object::Name(ifpdf_model::Name::new(text.as_bytes()));
        assert_eq!(base(&doc, indexed(copy)), name_of("DeviceRGB"), "{name}");
        assert_eq!(
            base(&doc, indexed(7)),
            name_of("DeviceCMYK"),
            "{name}: mask"
        );
    }
}

/// Two pages with the content stream 4; the second page is object 7 with `/Contents contents`,
/// object 8 is a stream for it.
fn two_pages(content: &str, contents: &str, other: &[u8]) -> Document {
    let page = |contents: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents {contents} /Resources << {CS0} >> >>"
        )
        .into_bytes()
    };
    open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 7 0 R] >>".to_vec(),
        page("4 0 R"),
        stream("", content.as_bytes()),
        b"[/Separation /Spot /DeviceCMYK 6 0 R]".to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.3 0 0.1] /N 1 >>".to_vec(),
        page(contents),
        stream("", other),
    ])
}

/// T5: one operator, or uses without an operator, under two intents: no version can separate them.
/// The functions of `/Colorants` entries are such uses.
#[test]
fn one_setting_under_two_intents_refused() {
    let image =
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace 5 0 R";
    let rows = [
        (
            "one cs",
            spot(
                CS0,
                &format!("{}/Saturation ri 0 0 1 1 re f", paint("CS0")),
                Vec::new(),
            ),
        ),
        (
            "two images",
            spot(
                "/XObject << /A 7 0 R /B 8 0 R >>",
                "/A Do /Saturation ri /B Do",
                vec![stream(image, &[0]), stream(image, &[128])],
            ),
        ),
        (
            "one stream as two parts",
            two_pages(&paint("CS0"), "[8 0 R 4 0 R]", b"/Saturation ri"),
        ),
    ];
    for (name, doc) in rows {
        refused(
            name,
            doc,
            &rgb(),
            code::CONTEXT,
            "different tint functions across calls",
        );
    }
}

/// T6: a name of the file is not taken.
#[test]
fn version_name_free() {
    let page = "/ColorSpace << /CS0 5 0 R /CV0 /DeviceRGB >>";
    let mut doc = spot(page, &three("CS0"), Vec::new());
    converted("taken", &mut doc);
    assert_eq!(settings(&doc, 4), ["/CS0", "/CV1", "/CS0"]);
    let kept = resource(&doc, 3, "ColorSpace", "CV0").expect("CV0");
    assert_eq!(show(&kept), "/DeviceRGB");
}

/// T7: the new arrays, entries and operators count against the memory. The array is long, and each
/// of the two versions copies it: a memory for the samples and one and a half arrays is enough for
/// the pass, which keeps one, as the refusal for the claim shows, and not for the versions.
#[test]
fn versions_count_against_memory() {
    let ink = "S".repeat(40_000);
    let set = paint("CS0");
    let content = format!("{set}{set}/Saturation ri {set}/Perceptual ri {set}");
    let intents = ["RelativeColorimetric", "Saturation", "Perceptual"];
    let mut limits = Limits::default();
    limits.memory = intents.map(|i| samples(i).len()).iter().sum::<usize>() + ink.len() * 3 / 2;
    for (guarded, expected) in [(false, code::CONTEXT), (true, code::LIMIT)] {
        let mut plan = rgb();
        plan.colors.as_mut().expect("colors").claims_guarded = guarded;
        let error = run(&mut claimed(&ink, &content), &plan, &limits).expect_err("refused");
        assert_eq!(error.code, expected, "guarded {guarded}: {error:?}");
    }
}

/// What the pass keeps of the settings counts against the memory while it walks: a value once per
/// entry, every setting, the places of a form painted after every setting.
#[test]
fn settings_count_against_memory() {
    let tint = samples("RelativeColorimetric").len();
    let set = "/CS0 cs ";
    let short = "Spot".len();
    let long = 40_000;
    let rows = [
        ("one long value", long, set.to_string(), 20_000, false),
        (
            "a long value set 100 times",
            long,
            set.repeat(100),
            150_000,
            true,
        ),
        ("1000 settings", short, set.repeat(1000), 100_000, false),
        (
            "100 paintings after 100 settings",
            short,
            "/CS0 cs /F Do ".repeat(100),
            300_000,
            false,
        ),
    ];
    for (name, ink, content, memory, converts) in rows {
        let ink = "S".repeat(ink);
        let mut doc = spot(
            &format!(
                "/ColorSpace << /CS0 [/Separation /{ink} /DeviceCMYK 6 0 R] >> /XObject << /F 7 0 R >>"
            ),
            &content,
            vec![stream(FORM, "0 0 1 1 re f ".repeat(100).as_bytes())],
        );
        let mut limits = Limits::default();
        limits.memory = tint + memory;
        match run(&mut doc, &rgb(), &limits) {
            Ok(_) => assert!(converts, "{name}: within the memory"),
            Err(error) => {
                assert!(!converts, "{name}: {error:?}");
                assert_eq!(error.code, code::LIMIT, "{name}: {error:?}");
            }
        }
    }
}

/// Telling the results of tint functions apart reads their samples, and their length counts
/// against the work: two equal functions under two intents need more of it than four functions
/// under one intent each, with the same operators and as many samplings.
#[test]
fn samples_count_against_work() {
    let function = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.3 0 0.1] /N 1 >>";
    let make = |later: [&str; 2]| {
        let many = |names: [&str; 2]| names.map(paint).concat().repeat(20);
        let array = |function: u32| format!("[/Separation /Spot /DeviceCMYK {function} 0 R]");
        spot(
            "/ColorSpace << /CS0 5 0 R /CS1 7 0 R /CS2 9 0 R /CS3 11 0 R >>",
            &format!("{}/Saturation ri {}", many(["CS0", "CS1"]), many(later)),
            [
                array(8),
                function.into(),
                array(10),
                function.into(),
                array(12),
                function.into(),
            ]
            .map(String::into_bytes)
            .into(),
        )
    };
    let convert = |later: [&str; 2], work: u64| {
        let mut limits = Limits::default();
        limits.work = work;
        run(&mut make(later), &rgb(), &limits).map_err(|error| error.code)
    };
    let length = 2 * (samples("RelativeColorimetric").len() + samples("Saturation").len()) as u64;
    // The least work of the four functions, less than half the samples above it.
    let (mut low, mut enough) = (0, 1 << 24);
    while enough - low > length / 2 {
        let middle = (low + enough) / 2;
        match convert(["CS2", "CS3"], middle) {
            Ok(_) => enough = middle,
            Err(_) => low = middle,
        }
    }
    let report = convert(["CS2", "CS3"], enough).expect("four functions");
    assert_eq!(report.space_versions, 0);
    let error = convert(["CS0", "CS1"], enough).expect_err("two functions");
    assert_eq!(error, code::LIMIT);
    let report = convert(["CS0", "CS1"], 1 << 24).expect("enough work");
    assert_eq!(report.space_versions, 2);

    // Equal samples of two functions: the second function costs more than the first by the
    // comparison, a unit for each 64 bytes. Both documents have both spaces, and set and paint
    // as often.
    let least = |painted: [&str; 2]| {
        let content = painted.map(|set| format!("{set} 0 0 1 1 re f ")).concat();
        let make = || {
            let same = b"[/Separation /Spot /DeviceCMYK 8 0 R]".to_vec();
            let page = "/ColorSpace << /CS0 5 0 R /CS1 7 0 R >>";
            spot(page, &content, vec![same, function.into()])
        };
        let (mut low, mut enough) = (0, 1 << 24);
        while enough - low > 1 {
            let middle = (low + enough) / 2;
            let mut limits = Limits::default();
            limits.work = middle;
            match run(&mut make(), &rgb(), &limits) {
                Ok(_) => enough = middle,
                Err(_) => low = middle,
            }
        }
        enough
    };
    let (none, one, two) = ("/DeviceRGB cs 1 0 0 sc", "/CS0 cs 1 scn", "/CS1 cs 1 scn");
    let work = [[none, none], [one, none], [one, two]].map(least);
    let compared = samples("RelativeColorimetric").len().div_ceil(64) as u64;
    assert!(
        (work[2] - work[1]).abs_diff(work[1] - work[0] + compared) <= 2,
        "{work:?}, {compared}"
    );
}

/// A document with the claim PDF/X-4, the Separation `ink` as `/CS0`.
fn claimed(ink: &str, content: &str) -> Document {
    let xmp = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' xmlns:pdfxid='http://www.npes.org/pdfx/ns/id/' pdfxid:GTS_PDFXVersion='PDF/X-4'/></rdf:RDF></x:xmpmeta>";
    open(&[
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << {CS0} >> >>").into_bytes(),
        stream("", content.as_bytes()),
        format!("[/Separation /{ink} /DeviceCMYK 6 0 R]").into_bytes(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.3 0 0.1] /N 1 >>".to_vec(),
        stream("/Type /Metadata /Subtype /XML", xmp.as_bytes()),
    ])
}

/// T8: a claim wants all Separation arrays of one name alike (PDF/X-4, ISO 15930-7, 6.4.3.4), so
/// only a caller with the conformance guard gets versions.
#[test]
fn versions_with_a_claim() {
    let make = || claimed("Spot", &three("CS0"));
    let mut plan = rgb();
    refused(
        "not guarded",
        make(),
        &plan,
        code::CONTEXT,
        "different tint functions across calls",
    );
    plan.colors.as_mut().expect("colors").claims_guarded = true;
    let report = run(&mut make(), &plan, &Limits::default()).expect("guarded");
    assert_eq!(report.space_versions, 1);
}

/// What a search for an equal space or context goes through counts in the work.
#[test]
fn comparisons_count_against_work() {
    let refused = |name: &str, mut doc: Document| {
        let mut limits = Limits::default();
        limits.work = 1_000_000;
        let error = run(&mut doc, &plan(), &limits).expect_err(name);
        assert_eq!(error.code, code::LIMIT, "{name}: {error}");
    };
    // DeviceN spaces that differ in their last name, over one function and the destination.
    let most: String = (0..999).map(|i| format!("/N{i} ")).collect();
    let space = |i: usize| format!("/C{i} [/DeviceN [{most} /L{i}] [/ICCBased 6 0 R] 5 0 R]");
    let all: String = (0..100).map(space).collect();
    let domain = "0 1 ".repeat(1_000);
    let program = format!("{{ {} 0 0 0 0 }}", "pop ".repeat(1_000));
    let dict = format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]");
    let content: String = (0..100)
        .map(|i| format!("/C{i} cs 0 0 1 1 re f "))
        .collect();
    let content = content + &"0 0 1 1 re f ".repeat(100);
    let rest = vec![
        stream(&dict, program.as_bytes()),
        stream("/N 4", &profile(P)),
    ];
    refused(
        "DeviceN",
        document(&format!("/ColorSpace << {all} >>"), &content, rest),
    );
    // One shading under a `/DefaultRGB` of each form.
    let form = |i: usize| {
        let white = format!("[/CalRGB << /WhitePoint [0.95 1 1.{i:05}] >>]");
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /Shading << /S 5 0 R >> \
             /ColorSpace << /DefaultRGB {white} >> >>"
        );
        stream(&dict, b"/S sh")
    };
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 9 9] /Function \
                   << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >> >>";
    let names: String = (0..2_000)
        .map(|i| format!("/F{i} {} 0 R ", 6 + i))
        .collect();
    let content: String = (0..2_000).map(|i| format!("/F{i} Do ")).collect();
    let mut rest = vec![shading.as_bytes().to_vec()];
    rest.extend((0..2_000).map(form));
    refused(
        "shading",
        document(&format!("/XObject << {names} >>"), &content, rest),
    );
}

/// Two dictionaries over one category, of which one paints in one of its names and the other in
/// two, both with a DeviceN name of their own: all are written.
#[test]
fn a_shared_category_takes_all_changes() {
    let white = |last: &str| format!("[/CalRGB << /WhitePoint [0.95 1 {last}] >>]");
    let category = format!("<< /A {} /B {} >>", white("1.08"), white("1.09"));
    let form = |content: &str| {
        let dict = "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /ColorSpace 5 0 R \
                    /ExtGState << /G << /OP true /op true /OPM 1 >> >> >>";
        stream(dict, content.as_bytes())
    };
    let one = form("/G gs 1 0 0 rg 0 0 1 1 re f /A cs 1 0 0 sc 0 0 1 1 re f");
    let two =
        form("/G gs 1 0 0 rg 0 0 1 1 re f /A cs 1 0 0 sc 0 0 1 1 re f /B cs 1 0 0 sc 0 0 1 1 re f");
    let rest = vec![category.into_bytes(), one, two];
    let mut plan = plan();
    plan.colors.as_mut().expect("colors").overprint = ifpdf_transform::Overprint::Visible;
    let mut doc = document("/XObject << /F 6 0 R /H 7 0 R >>", "/F Do /H Do", rest);
    run(&mut doc, &plan, &Limits::default()).expect("run");
    for (holder, paints) in [(6, 2), (7, 3)] {
        let (form, _) = written(&doc, holder);
        let resources = form.as_dict().and_then(|form| form.get(b"Resources"));
        let spaces = resources
            .and_then(Object::as_dict)
            .and_then(|all| all.get(b"ColorSpace"));
        let spaces = match spaces.expect("spaces") {
            Object::Ref(id) => written(&doc, id.num).0,
            direct => direct.clone(),
        };
        let ops = ops(&doc, holder);
        let names: Vec<&str> = ops.iter().filter_map(|op| op.strip_suffix(" cs")).collect();
        assert_eq!(names.len(), paints, "{ops:?}");
        for name in names {
            let space = spaces
                .as_dict()
                .and_then(|all| all.get(&name.as_bytes()[1..]));
            let space = show(space.expect(name));
            assert!(!space.contains("CalRGB"), "{holder} {name}: {space}");
        }
    }
}

/// A space that a converted stream finds first and a soft mask after it: the mask keeps the object,
/// the page gets one of its own.
#[test]
fn a_space_that_a_mask_finds_later_is_left_to_it() {
    let mask = "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Group << /S /Transparency /CS \
                /DeviceRGB >> /Resources << /ColorSpace 5 0 R >>";
    let rest = vec![
        b"<< /C 6 0 R >>".to_vec(),
        b"[/Separation /Spot [/CalRGB << /WhitePoint [0.95 1 1.09] >>] 7 0 R]".to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>".to_vec(),
        stream(mask, b"/C cs 1 scn 0 0 5 5 re f"),
    ];
    let page = "/ColorSpace 5 0 R /ExtGState << /M << /SMask << /S /Luminosity /G 8 0 R >> >> >>";
    let content = "/C cs 1 scn 0 0 5 5 re f /M gs 1 0 0 rg 0 0 5 5 re f";
    let mut doc = document(page, content, rest);
    let (before, _) = written(&doc, 6);
    converted("shared", &mut doc);
    let found = |holder: u32| {
        let named = |object: &Object| match object {
            Object::Ref(id) => written(&doc, id.num).0,
            direct => direct.clone(),
        };
        let (holder, _) = written(&doc, holder);
        let resources = named(holder.as_dict()?.get(b"Resources")?);
        let spaces = named(resources.as_dict()?.get(b"ColorSpace")?);
        Some(named(spaces.as_dict()?.get(b"C")?))
    };
    let Some(Object::Array(of_page)) = found(3) else {
        panic!("page: {:?}", found(3))
    };
    assert_eq!(show(&of_page[2]), "/DeviceRGB");
    assert_eq!(found(8).expect("mask"), before);
}
