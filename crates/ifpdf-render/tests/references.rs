//! S1-245: a transparency value given by a reference paints as the direct one (ISO 32000-2
//! §7.3.10), a key of an ExtGState that is null or refers to an undefined object as no key
//! (§7.3.7). What gs does: `docs/tasks/S1-245/measurements.md`.
mod common;

use common::{Pdf, stream};
use ifpdf_render::{Error, Options, Rendered};

/// A square over another, the second under `/G`, at (12, 12) to (24, 24) over the first.
const SQUARES: &str = "1 0 0 0 k 4 4 20 20 re f /G gs 0 1 0 0 k 12 12 20 20 re f";

/// The gs sentence of the note of a chain longer than gs follows.
const CHAIN: &str = "a chain of three or more references";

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
/// reference; a JPX with it is left out, for its alpha is not read (S1-263 P5-2). Catches the page
/// of the first refused with the second, and the second painted without its alpha and a word.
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
    let jpx = stream(
        "/Type /XObject /Subtype /Image /Width 96 /Height 64 /Filter /JPXDecode /SMaskInData 6 0 R",
        &std::fs::read(file).expect("the fixture"),
    );
    let drawn = page(
        "36 0 0 36 0 0 cm /X Do",
        "/XObject << /X 5 0 R >>",
        &[&jpx, b"1"],
    );
    // The JPX with it is left out (S1-263 P5-2: a kind the engine does not draw yet): one
    // `unmodelled` record, the note naming the kind, the page as without the image.
    let doc = common::open(&drawn.bytes());
    let first = doc.page(1).expect("page 1").expect("page");
    let rendered = common::render(&doc, &first, &Options::new(72)).expect("the JPX left out");
    let [record] = &rendered.omitted.list[..] else {
        panic!("{:#?}", rendered.omitted);
    };
    assert_eq!(record.reason, "unmodelled", "{record:#?}");
    assert!(record.text.contains("SMaskInData of JPX"), "{record:#?}");
    assert!(
        rendered
            .warnings
            .iter()
            .any(|w| w.code == "render.unmodelled" && w.text.contains("SMaskInData of JPX")),
        "{:?}",
        rendered.warnings
    );
    let blank = page("", "/XObject << /X 5 0 R >>", &[&jpx, b"1"]);
    assert_eq!(
        common::plates_hash(&common::to_gsref(&rendered.plates)),
        paint(&blank).0
    );
}

/// A shading pattern whose ExtGState holds a null key, or is null itself, paints as without it, with
/// the note that gs paints nothing. Catches a key refused (S1-263 P3-1: no key of a pattern's
/// `/ExtGState` refuses) and the silent departure.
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
    // key that cannot be read is not used by the shading (ISO 32000-2 11.6.7; S1-263 P3-1), so
    // it paints as without it, no note.
    assert_eq!(with("/ExtGState 5 0 R").1, [""; 0]);
    assert_eq!(with("/ExtGState << /LW 5 0 R >>"), (plain, Vec::new()));
}
