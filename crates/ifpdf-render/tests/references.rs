//! A transparency value given by a reference paints as the direct one (ISO 32000-2
//! §7.3.10), a key of an ExtGState that is null or refers to an undefined object as no key
//! (§7.3.7).
mod common;

use common::{Pdf, stream};
use ifpdf_model::AnnotationChoice;
use ifpdf_render::{Composes, Error, Options, Rendered};

/// A square over another, the second under `/G`, at (12, 12) to (24, 24) over the first.
const SQUARES: &str = "1 0 0 0 k 4 4 20 20 re f /G gs 0 1 0 0 k 12 12 20 20 re f";

/// The gs sentence of the note of a chain longer than gs follows.
const CHAIN: &str = "a chain of three or more references";

/// The sentence of the note of transparency that gs does not find.
const COMPOSED: &str = "it composes the page";

fn page(content: &str, resources: &str, objects: &[&[u8]]) -> Pdf {
    let mut pdf = Pdf::new("0 0 36 36", content);
    pdf.resources = resources.into();
    pdf.objects = objects.iter().map(|object| object.to_vec()).collect();
    pdf
}

/// The plates and the `pdf.by_standard` notes of the page, on every road of `common::render`.
fn paint(pdf: &Pdf) -> (String, Vec<String>) {
    try_paint(pdf).expect("a page that paints")
}

fn try_paint(pdf: &Pdf) -> Result<(String, Vec<String>), Error> {
    let doc = common::open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let Rendered {
        plates, warnings, ..
    } = common::render(&doc, &page, &Options::new(72))?;
    let notes = warnings
        .into_iter()
        .filter(|warning| warning.code == "pdf.by_standard")
        .map(|warning| warning.text)
        .collect();
    Ok((common::plates_hash(&common::to_gsref(&plates)), notes))
}

/// Each value by one, two and three references paints as the direct one; the note stands only at
/// three, where gs turns no compositor on, and not beside a sign gs finds. Catches the opaque page
/// of a sign read as a direct object only, the name of an item of `/BM` lost behind a reference,
/// and a note where gs composes too.
#[test]
fn a_value_by_a_reference_paints_as_the_direct_one() {
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 36 36] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.4 g 0 0 36 36 re f",
    );
    let (opaque, _) = paint(&page(SQUARES, "/ExtGState << /G << >> >>", &[&mask]));
    let form = "/XObject << /X << /Subtype /Form /Group << >> >> >>";
    for (key, value) in [
        ("/ca", "0.5"),
        ("/BM", "/Multiply"),
        ("/SMask", "<< /S /Luminosity /G 5 0 R >>"),
    ] {
        let by = |value: &str, more: &str, chain: [&[u8]; 3]| {
            let resources = format!("/ExtGState << /G << {key} {value} >> >> {more}");
            let [a, b, c] = chain;
            paint(&page(SQUARES, &resources, &[&mask, a, b, c]))
        };
        let (last, to7, to8) = (value.as_bytes(), &b"7 0 R"[..], &b"8 0 R"[..]);
        let (direct, notes) = by(value, "", [b"0"; 3]);
        assert_ne!(direct, opaque, "{key}");
        assert_eq!(notes, [""; 0], "{key}");
        let none = (direct.clone(), Vec::new());
        assert_eq!(by("6 0 R", "", [last, b"0", b"0"]), none, "{key}: one");
        assert_eq!(by("6 0 R", "", [to7, last, b"0"]), none, "{key}: two");
        let (far, notes) = by("6 0 R", "", [to7, to8, last]);
        assert_eq!(far, direct, "{key}: three");
        assert!(
            notes.len() == 1 && notes[0].contains(CHAIN),
            "{key}: {notes:?}"
        );
        assert_eq!(by("6 0 R", form, [to7, to8, last]), none, "{key}: a sign");
    }
    let array = |item: &str| {
        let resources = format!("/ExtGState << /G << /BM [/Foo {item}] >> >>");
        paint(&page(SQUARES, &resources, &[b"/Multiply", b"5 0 R"]))
    };
    let direct = array("/Multiply");
    assert_ne!(direct.0, opaque);
    assert_eq!(array("5 0 R"), direct);
    // gs reads no item behind two references, whatever turned its compositor on.
    let (far, mut notes) = array("6 0 R");
    notes.retain(|note| !direct.1.contains(note));
    assert_eq!(far, direct.0);
    assert!(
        notes.len() == 1 && notes[0].contains("/BM, an array item, refers to object 6 0"),
        "{notes:?}"
    );
}

/// A resource entry that refers to a missing object is null, and what stands after it applies: the
/// page is the twin without the entry, a spot ink on its plate and through its alternate, with one
/// note. The gs mode paints as gs, opaque, there and where the sign is one gs does not read. So it
/// is with an entry of any category, on the page or in a form. Catches a reason to compose not
/// found, or not for the spot plate, and one found only on the page's own level; and a form that is
/// not painted taken for a reason, as by a walk that reads past the missing entry.
///
#[test]
fn a_state_after_a_missing_entry_applies() {
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 36 36] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.4 g 0 0 36 36 re f",
    );
    let spot = "/ColorSpace << /S [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
                /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >>";
    let paint = |states: &str, plate: bool, gs_mode: bool| {
        let content = "1 0 0 0 k 4 4 20 20 re f /G gs /S cs 1 scn 12 12 20 20 re f";
        let pdf = page(
            content,
            &format!("/ExtGState << {states} >> {spot}"),
            &[&mask, b"7 0 R", b"8 0 R", b"<< /ca 0.5 >>"],
        );
        let doc = common::open(&pdf.bytes());
        let first = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(72);
        options.gs_mode = gs_mode;
        if !plate {
            options.unavailable = vec![b"Spot".to_vec()];
        }
        let rendered = common::render(&doc, &first, &options).expect("a page that paints");
        let notes: Vec<String> = rendered
            .warnings
            .into_iter()
            .filter(|warning| warning.code == "pdf.by_standard")
            .map(|warning| warning.text)
            .collect();
        (
            common::plates_hash(&common::to_gsref(&rendered.plates)),
            notes,
        )
    };
    for plate in [true, false] {
        for keys in ["/ca 0.5", "/SMask << /S /Luminosity /G 5 0 R >>"] {
            let state = format!("/G << {keys} >>");
            let after = format!("/A 99 0 R {state}");
            let (drawn, notes) = paint(&after, plate, false);
            assert_eq!(drawn, paint(&state, plate, false).0, "{keys} {plate}");
            assert_ne!(drawn, paint("/G << >>", plate, false).0, "{keys} {plate}");
            assert!(
                notes.len() == 1 && notes[0].contains(COMPOSED),
                "{keys} {plate}: {notes:?}"
            );
            let gs = paint(&after, plate, true).0;
            assert_eq!(gs, paint("/G << >>", plate, true).0, "{keys} {plate}: gs");
        }
        let (_, notes) = paint("/A 99 0 R /G << /BM /Multiply >>", plate, false);
        assert!(
            notes.len() == 1 && notes[0].contains(COMPOSED),
            "{plate}: {notes:?}"
        );
    }
    for state in [
        "/A 99 0 R /G << /BM /Multiply >>",
        "/G << /BM [/Multiply] >>",
        "/G 6 0 R",
    ] {
        let [gs, own] = [true, false].map(|gs_mode| paint(state, true, gs_mode).0);
        assert_eq!(gs, paint("/G << >>", true, true).0, "{state}: gs");
        assert_ne!(own, paint("/G << >>", true, false).0, "{state}");
    }
    // Behind a missing entry of another category: the content and the resources of the page, the
    // dictionary and the data of object 5, the key of the transparency. Object 7 is an image of one
    // sample, object 8 a form whose state holds the key.
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 36 36]";
    let state = "/ExtGState << /G << KEY >> >>";
    let square = "/G gs 0 1 0 0 k 12 12 20 20 re f";
    let soft = "/SMask << /S /Luminosity /G 6 0 R >>";
    let gray = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let xobject = "/XObject << MISSING /X 5 0 R >>";
    let rows: [(&str, &str, &str, String, &str, &str); 5] = [
        (
            "a form",
            "/X Do",
            xobject,
            format!("{form} /Resources << {state} >>"),
            square,
            "/ca 0.5",
        ),
        (
            "a cell",
            "/Pattern cs /P scn 12 12 20 20 re f",
            "/Pattern << MISSING /P 5 0 R >>",
            format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 36 36] \
                 /XStep 36 /YStep 36 /Resources << {state} >>"
            ),
            square,
            soft,
        ),
        (
            "an image",
            "20 0 0 20 12 12 cm /X Do",
            xobject,
            format!("{gray} KEY"),
            "\x40",
            "/SMask 7 0 R",
        ),
        (
            "an isolated group",
            "/X Do",
            xobject,
            format!(
                "{form} /Resources << /ExtGState << /G << /op true /OPM 1 >> >> >> \
                 /Group << /S /Transparency KEY >>"
            ),
            square,
            "/I true",
        ),
        (
            "a form in a form",
            "/X Do",
            "/XObject << /X 5 0 R >>",
            format!("{form} /Resources << /XObject << MISSING /Y 8 0 R >> >>"),
            "/Y Do",
            "/ca 0.5",
        ),
    ];
    for (name, content, resources, dict, data, key) in &rows {
        let of = |missing: &str, key: &str| {
            let put = |text: &str| text.replace("MISSING", missing).replace("KEY", key);
            let objects = [
                stream(&put(dict), data.as_bytes()),
                mask.clone(),
                stream(gray, b"\x40"),
                stream(
                    &put(&format!("{form} /Resources << {state} >>")),
                    square.as_bytes(),
                ),
            ];
            let content = format!("1 0 0 0 k 4 4 20 20 re f {content}");
            let objects: Vec<&[u8]> = objects.iter().map(Vec::as_slice).collect();
            self::paint(&page(&content, &put(resources), &objects))
        };
        let (drawn, notes) = of("/B 99 0 R", key);
        assert_eq!(drawn, of("", key).0, "{name}");
        assert_ne!(drawn, of("", "").0, "{name}");
        assert!(
            notes.len() == 1 && notes[0].contains(COMPOSED),
            "{name}: {notes:?}"
        );
    }
    // The state behind three references too; a form that is not painted composes nothing.
    let of = |content: &str, first: &str| {
        let dict = format!("{form} /Resources << /ExtGState << /G 6 0 R >> >>");
        let form = stream(&dict, square.as_bytes());
        let objects: [&[u8]; 4] = [&form, b"7 0 R", b"8 0 R", b"<< /ca 0.5 >>"];
        let content = format!("1 0 0 0 k 4 4 20 20 re f {content}");
        page(&content, &format!("/XObject << {first} >>"), &objects)
    };
    let (drawn, notes) = self::paint(&of("/X Do", "/B 99 0 R /X 5 0 R"));
    assert_eq!(drawn, self::paint(&of("/X Do", "/X 5 0 R")).0, "far");
    assert!(
        notes.len() == 1 && notes[0].contains(COMPOSED),
        "far: {notes:?}"
    );
    let unpainted = of("", "/B 99 0 R /X 5 0 R");
    assert_eq!(self::paint(&unpainted), self::paint(&of("", "")));
    let doc = common::open(&unpainted.bytes());
    let first = doc.page(1).expect("page 1").expect("page");
    let composes = Composes::new(&doc, AnnotationChoice::Print).expect("the layers");
    assert!(!composes.page(&first).expect("the signs"), "not painted");
}

/// An item of a `/BM` array that cannot be read is no name: the other items decide. Catches the
/// page refused for it (`pdf.malformed`).
#[test]
fn a_broken_item_of_a_blend_array() {
    let of = |array: &str, object: &[u8]| {
        let resources = format!("/ExtGState << /G << /BM [{array}] >> >>");
        paint(&page(SQUARES, &resources, &[object]))
    };
    let direct = of("/Multiply", b"0");
    assert_eq!(of("/Multiply 5 0 R", b"5 0 R"), direct, "a loop");
    assert_eq!(of("5 0 R /Multiply", b"5 0 R"), direct, "a loop first");
    assert_eq!(of("/Multiply 5 0 R", b""), direct, "an empty object");
}

/// `/SMaskInData` of an image that is no JPX has no meaning (ISO 32000-2, Table 87), direct or by a
/// reference; a JPX with it whose data have no opacity channel is drawn opaque, as without it, with
/// a note of the kind (left out before, when the engine read no opacity). Catches the page of the
/// first refused with the second, the key's reference unread (no note).
#[test]
fn smask_in_data_outside_jpx() {
    let of = |key: &str| {
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceCMYK {key}"
            ),
            &[0, 255, 0, 0],
        );
        let content = "1 0 0 0 k 4 4 20 20 re f q 20 0 0 20 12 12 cm /X Do Q";
        paint(&page(content, "/XObject << /X 5 0 R >>", &[&image, b"1"]))
    };
    let without = of("");
    for key in ["/SMaskInData 1", "/SMaskInData 2", "/SMaskInData 6 0 R"] {
        assert_eq!(of(key), without, "{key}");
    }
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2"
    );
    let [jpx, keyless] = ["/SMaskInData 6 0 R", ""].map(|key| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 96 /Height 64 /Filter /JPXDecode {key}"
            ),
            &std::fs::read(file).expect("the fixture"),
        )
    });
    let drawn = page(
        "36 0 0 36 0 0 cm /X Do",
        "/XObject << /X 5 0 R >>",
        &[&jpx, b"1"],
    );
    let doc = common::open(&drawn.bytes());
    let first = doc.page(1).expect("page 1").expect("page");
    let rendered = common::render(&doc, &first, &Options::new(72)).expect("the JPX drawn");
    assert!(rendered.omitted.is_empty(), "{:#?}", rendered.omitted);
    assert!(
        rendered.repairs.iter().any(|w| w.code == "pdf.gs_repair"
            && w.text.contains("/SMaskInData without an opacity channel")),
        "{:?}",
        rendered.repairs
    );
    let plain = page(
        "36 0 0 36 0 0 cm /X Do",
        "/XObject << /X 5 0 R >>",
        &[&keyless, b"1"],
    );
    assert_eq!(
        common::plates_hash(&common::to_gsref(&rendered.plates)),
        paint(&plain).0
    );
}

/// A shading pattern whose ExtGState holds a null key, or is null itself, paints as without it, with
/// the note that gs paints nothing. Catches a key refused (no key of a pattern's `/ExtGState`
/// refuses) and the silent departure.
#[test]
fn a_null_key_in_the_state_of_a_shading_pattern() {
    let page_with = |state: &str| {
        let resources = format!(
            "/Pattern << /P << /PatternType 2 {state} /Shading << /ShadingType 2 /ColorSpace \
             /DeviceCMYK /Coords [0 0 36 0] /Extend [true true] /Function << /FunctionType 2 \
             /Domain [0 1] /C0 [0 1 0 0] /C1 [1 0 0 0] /N 1 >> >> >> >>"
        );
        page("/Pattern cs /P scn 4 4 28 28 re f", &resources, &[b"5 0 R"])
    };
    let with = |state: &str| paint(&page_with(state));
    let (plain, notes) = with("");
    assert_eq!(notes, [""; 0]);
    for (state, key) in [
        ("/ExtGState null", "/ExtGState"),
        ("/ExtGState << /LW null >>", "/LW"),
        ("/ExtGState << /SM 90 0 R >>", "/SM"),
    ] {
        let (plates, notes) = with(state);
        assert_eq!(plates, plain, "{state}");
        assert!(
            notes.len() == 1 && notes[0].contains(key) && notes[0].starts_with("standard: "),
            "{state}: {notes:?}"
        );
    }
    assert_eq!(
        with("/ExtGState << /HT null >>"),
        (plain.clone(), Vec::new())
    );
    // Object 5 refers to itself. A state that cannot be read gives no note and no refusal; a path
    // key that cannot be read is not used by the shading (ISO 32000-2 11.6.7), so it paints as
    // without it, no note.
    assert_eq!(with("/ExtGState 5 0 R").1, [""; 0]);
    assert_eq!(with("/ExtGState << /LW 5 0 R >>"), (plain, Vec::new()));
}
