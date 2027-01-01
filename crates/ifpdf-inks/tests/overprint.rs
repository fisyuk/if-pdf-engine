//! Overprint without `/OPM 1`: painting with a vector of the spot ink X under `op`/`OP` at `/OPM`
//! ≠ 1 — the record of X in a DeviceN of the process inks that are not identically zero (ISO
//! 32000-1 §8.6.7: a DeviceN under overprint does not touch inks outside its names). The relation
//! — the Magenta (background) plate of the output equals the Magenta plate of the input on a
//! device with X: the overprint is kept.
//!
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, OverprintZero, Ticket};
use ifpdf_model::Object;
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [0.8 0 0.4 0.2] /N 1>>]";
const OP: &str = "/ExtGState <</OP <</OP true /op true>>>>";
const OPM1: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";

fn convert() -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: vec!["X".into()],
            ..Default::default()
        }),
    }
}

/// A 100 × 100 page with a Magenta background; `/ColorSpace` — object 20 (`/X`).
fn doc(body: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(
        format!("{BACK}{body}").as_bytes(),
        &format!("<</ColorSpace 20 0 R {resources}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(20, format!("<</X {X}>>").as_bytes());
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn plate<'p>(plates: &'p [Vec<(String, Vec<u8>)>], name: &str) -> &'p [u8] {
    plates[0]
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, p)| p.as_slice())
        .expect("plate")
}

/// A plate sample at the point (x, y) from the lower left corner.
fn at(plates: &[Vec<(String, Vec<u8>)>], name: &str, x: usize, y: usize) -> u8 {
    plate(plates, name)[(99 - y) * 100 + x]
}

/// The value of `/X` of the dictionary of object `number` of the output.
fn entry(bytes: &[u8], number: u32) -> Object {
    match object(bytes, number) {
        Object::Dict(dict) => deref(bytes, dict.get(b"X")).expect("/X"),
        other => panic!("not a dictionary: {other:?}"),
    }
}

/// The output value with the reference dereferenced (the converted space is one object).
///
fn deref(bytes: &[u8], value: Option<&Object>) -> Option<Object> {
    match value {
        Some(Object::Ref(id)) => Some(object(bytes, id.num)),
        other => other.cloned(),
    }
}

fn is_process_devicen(space: &Object, names: &[&str]) -> bool {
    let Object::Array(items) = space else {
        return false;
    };
    let got: Vec<String> = match items.get(1) {
        Some(Object::Array(list)) => list
            .iter()
            .filter_map(|o| match o {
                Object::Name(n) => Some(String::from_utf8_lossy(n.as_bytes()).into_owned()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    matches!(items.first(), Some(Object::Name(n)) if n.as_bytes() == b"DeviceN") && got == names
}

/// A square X and an image X under `OP` without `/OPM` — the Magenta of the background under
/// both is kept (255), the record of X — DeviceN [Cyan Yellow Black].
#[test]
fn ra11_vector_and_image_keep_overprint() {
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {X}"
        ),
        &[255u8],
    );
    let input = doc(
        "/OP gs /X cs 1 scn 10 10 30 30 re f q 30 0 0 30 60 60 cm /Im Do Q",
        &format!("{OP} /XObject <</Im 30 0 R>>"),
        &[(30, image)],
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(at(&after, "Magenta", 20, 20), 255);
    assert_eq!(at(&after, "Magenta", 75, 75), 255);
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
    assert_eq!(at(&after, "Cyan", 20, 20), 204);
    assert!(is_process_devicen(
        &entry(&edited.bytes, 20),
        &["Cyan", "Yellow", "Black"]
    ));
    // The image is an Indexed with a table of all tints: tint 0 — a possible zero of the trace
    // (M1).
    assert_eq!(only_images(&edited), Some(1));
}

/// The number of images in `inks.convert_overprint_zero`, if only they are in the count.
fn only_images(edited: &Edited) -> Option<usize> {
    let text = &edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_overprint_zero")?
        .text;
    let rest = text
        .split(": vector 0, images with a possible zero ")
        .nth(1)?;
    let (count, tail) = rest.split_once(',')?;
    tail.starts_with(" shadings 0, patterns 0;")
        .then(|| count.parse().ok())
        .flatten()
}

/// The same input with `/OPM 1`: the one is in the `/OPM 1` class of the census (the overprint pass
/// goes also at `/OPM 1`: trace zero), there are no trace zeros — the record `/DeviceCMYK`, the
/// operands — four numbers (the output as before the fix of item 10).
#[test]
fn opm1_device_cmyk_as_before() {
    let input = doc("/OP gs /X cs 1 scn 10 10 30 30 re f", OPM1, &[]);
    let planned = ifpdf_inks::plan(&open(&input), &convert()).unwrap();
    let census = planned.overprint_census().expect("census");
    assert_eq!((census.opm1, census.other, census.mixed), (1, 0, 0));
    let edited = edit(&input, &convert()).unwrap();
    assert_eq!(
        entry(&edited.bytes, 20),
        Object::Name(ifpdf_model::Name::new("DeviceCMYK"))
    );
    let text = String::from_utf8_lossy(&edited.bytes).into_owned();
    assert!(text.contains("0.8 0 0.4 0.2 scn"), "CMYK operands");
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
}

/// A form with its own `/X`, called under overprint and without: the form record — DeviceN; the
/// Magenta of the output equals the Magenta of the input (under overprint — the background, without
/// — knockout).
#[test]
fn form_under_overprint_and_not() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 50] /Resources <</ColorSpace 41 0 R>>",
        b"/X cs 1 scn 0 0 50 50 re f",
    );
    let input = doc(
        "q /OP gs /Fm Do Q q 1 0 0 1 50 50 cm /Fm Do Q",
        &format!("{OP} /XObject <</Fm 40 0 R>>"),
        &[(40, form), (41, format!("<</X {X}>>").into_bytes())],
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(at(&after, "Magenta", 25, 25), 255);
    assert_eq!(at(&after, "Magenta", 75, 75), 0);
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
    assert!(is_process_devicen(
        &entry(&edited.bytes, 41),
        &["Cyan", "Yellow", "Black"]
    ));
}

/// Inherited colour: a form without resources sets the caller's `/X` (`Need`) under overprint — the
/// page record is a DeviceN, the form operands — three values.
#[test]
fn inherited_name_under_overprint() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 50]",
        b"/X cs 0.5 scn 0 0 50 50 re f",
    );
    let input = doc(
        "/OP gs /Fm Do",
        &format!("{OP} /XObject <</Fm 40 0 R>>"),
        &[(40, form)],
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Magenta"), plate(&before, "Magenta"));
    assert_eq!(at(&after, "Cyan", 25, 25), 102);
    assert!(is_process_devicen(
        &entry(&edited.bytes, 20),
        &["Cyan", "Yellow", "Black"]
    ));
    let text = String::from_utf8_lossy(&edited.bytes).into_owned();
    assert!(text.contains("0.4 0.2 0.1 scn"), "DeviceN operands");
}

/// Tint 0 under overprint without `/OPM 1`: the mask components give zero — a warning.
#[test]
fn zero_under_overprint_warns() {
    let input = doc("/OP gs /X cs 0 scn 10 10 30 30 re f", OP, &[]);
    let edited = edit(&input, &convert()).unwrap();
    assert!(codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
    let quiet = doc("/X cs 0 scn 10 10 30 30 re f", OP, &[]);
    let edited = edit(&quiet, &convert()).unwrap();
    assert!(!codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
}

/// Indexed over X under overprint without `/OPM 1` (before — refusal): Indexed over the DeviceN of
/// the trace [Cyan Yellow Black], the table — the converted values in the trace channels (ISO
/// 32000-1 §8.6.6.3). Output = the reference with such a record by hand (X 1 → 0.8 0.4 0.2 → CC 66
/// 33); the Magenta of the background = the input, the trace channels = the input through the
/// alternate — our renderer and gs.
#[test]
fn indexed_under_overprint_trace() {
    let doc = |space: &str| {
        let page = Page::new(
            format!("{BACK}/OP gs /I cs 1 sc 10 10 30 30 re f").as_bytes(),
            &format!("<</ColorSpace <</I {space}>> {OP}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page])
            .obj(
                40,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ 3 -1 roll 0 4 -2 roll }",
                ),
            )
            .bytes()
    };
    let input = doc(&format!("[/Indexed {X} 1 <00ff>]"));
    let twin =
        doc("[/Indexed [/DeviceN [/Cyan /Yellow /Black] /DeviceCMYK 40 0 R] 1 <000000CC6633>]");
    let edited = edit(&input, &convert()).unwrap();
    dump_trace(
        "indexed_trace",
        &input,
        &edited.bytes,
        &["Cyan", "Yellow", "Black"],
    );
    let (out, reference) = (plates(&edited.bytes), plates(&twin));
    for name in ["Cyan", "Magenta", "Yellow", "Black"] {
        assert_eq!(plate(&out, name), plate(&reference, name), "{name}");
    }
    assert_eq!(at(&out, "Magenta", 20, 20), 255);
    trace_relation(&input, &edited.bytes, &["Cyan", "Yellow", "Black"]);
}

/// A type 4 shading mesh with Indexed over X whose trace is all four process inks (Indexed over
/// DeviceCMYK): the same file without overprint is converted, under `OP` — the refusal
/// `inks.convert_unsupported` (a restriction of item 7).
#[test]
fn mesh_indexed_cmyk_under_overprint_refused() {
    let x4 = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [0.2 0.3 0.4 0.5] /N 1>>]";
    let mesh = stream(
        &format!(
            "/ShadingType 4 /ColorSpace [/Indexed {x4} 1 <00ff>] /BitsPerCoordinate 8 \
             /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1]"
        ),
        &[0, 20, 60, 0, 0, 240, 60, 255, 0, 120, 230, 255],
    );
    let input = |body: &str| {
        let page = Page::new(
            format!("{BACK}{body}").as_bytes(),
            &format!("<</Shading <</Sh 30 0 R>> {OP}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page]).obj(30, &mesh).bytes()
    };
    edit(&input("/Sh sh"), &convert()).expect("without overprint — conversion");
    assert_eq!(
        refused(&input("/OP gs /Sh sh"), &convert()),
        "inks.convert_unsupported"
    );
}

/// DeviceN `[/X /Yellow]` (C = 0.8 · X, Y = Yellow) under Indexed `/I`, table `lookup`, with
/// `OP`+`OPM 1`.
fn indexed_named(body: &str, lookup: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(
        format!("{BACK}/OP gs /I cs {body} 10 10 30 30 re f").as_bytes(),
        &format!(
            "<</ColorSpace <</I [/Indexed [/DeviceN [/X /Yellow] /DeviceCMYK 31 0 R] 1 \
             {lookup}]>> {OPM1}>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page]).obj(
        31,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0.8 mul 0 3 -1 roll 0 }",
        ),
    );
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

/// Indexed over a DeviceN with a named process ink under `OP`+`OPM 1` — as at `/OPM` ≠ 1: the base
/// — the DeviceN of the trace [Cyan Yellow] at any record (1 — X 0.5, Yellow 1; 0 — Yellow 0) and
/// with a stream table, the Indexed over it is written (item 7, decision 3). Output against input:
/// the Magenta of the background and Black = the input with X, Cyan and Yellow = the input through
/// the alternate — our renderer and gs.
#[test]
fn indexed_opm1_named_zero_by_value() {
    let input = indexed_named("1 sc", "<80008 0ff>", &[]);
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Yellow"), plate(&before, "Yellow"));
    let input = indexed_named("0 sc", "<80008 0ff>", &[]);
    let edited = edit(&input, &convert()).unwrap();
    dump_trace(
        "indexed_named_zero",
        &input,
        &edited.bytes,
        &["Cyan", "Yellow"],
    );
    trace_relation(&input, &edited.bytes, &["Cyan", "Yellow"]);
    assert_eq!(cmyk100(&plates(&edited.bytes), 20, 20), [102, 255, 0, 0]);
    let table = stream("", &[0x80, 0x00, 0x80, 0xff]);
    let input = indexed_named("1 sc", "32 0 R", &[(32, table)]);
    let edited = edit(&input, &convert()).unwrap();
    trace_relation(&input, &edited.bytes, &["Cyan", "Yellow"]);
}

/// X → C 1, M 0.5 (C0 = 0); the object X at tint 0 under `OP`+`OPM 1`.
///
///
const ZERO_TINT: &str = "/CS0 cs 1 scn 40 60 150 150 re f\n\
    q /GS0 gs /CS0 cs 0 scn 85 105 60 60 re f Q\n\
    0.6 0.4 0.2 0 k 230 60 150 150 re f\n\
    q /GS0 gs /CS0 cs 0 scn 275 105 60 60 re f Q\n\
    0.6 0.4 0.2 0 k 420 60 150 150 re f\n\
    q /GS0 gs /CS0 cs 1 scn 445 85 100 100 re f Q\n\
    q /GS0 gs /CS0 cs 0 scn 465 105 60 60 re f Q\n";

fn zero_tint(body: &str, c1: &str) -> Vec<u8> {
    let page = Page::new(
        body.as_bytes(),
        "<</ColorSpace <</CS0 5 0 R>> /ExtGState <</GS0 6 0 R>>>>",
    )
    .extra(" /MediaBox [0 0 610 270]");
    Doc::new(vec![page])
        .obj(6, b"<</Type /ExtGState /OP true /op true /OPM 1>>")
        .obj(
            5,
            format!(
                "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [{c1}] /N 1>>]"
            )
            .as_bytes(),
        )
        .bytes()
}

/// The record `/CS0` of the resources of the output page.
fn cs0(bytes: &[u8]) -> Object {
    let Object::Dict(page) = object(bytes, 3) else {
        panic!("page");
    };
    let lookup = |dict: &ifpdf_model::Dict, key: &[u8]| match dict.get(key) {
        Some(Object::Dict(inner)) => inner.clone(),
        Some(Object::Ref(id)) => match object(bytes, id.num) {
            Object::Dict(inner) => inner,
            other => panic!("not a dictionary: {other:?}"),
        },
        other => panic!("no dictionary: {other:?}"),
    };
    let spaces = lookup(&lookup(&page, b"Resources"), b"ColorSpace");
    deref(bytes, spaces.get(b"CS0")).expect("/CS0")
}

/// C, M, Y, K of the 610 × 270 page at the point (x, y) from the lower left corner.
fn cmyk(plates: &[Vec<(String, Vec<u8>)>], x: usize, y: usize) -> [u8; 4] {
    ["Cyan", "Magenta", "Yellow", "Black"].map(|name| plate(plates, name)[(269 - y) * 610 + x])
}

/// Ticket: X, trace zero under overprint — `mode`.
fn convert_mode(mode: OverprintZero) -> Ticket {
    let mut ticket = convert();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = mode;
    }
    ticket
}

/// Points of the three cases (x, y) and C, M, Y, K of the output by hand from the conversion
/// function (C = t, M = 0.5 · t → 255, 128; fill 0.6 0.4 0.2 0 → 153 102 51 0): `erase` — the
/// window of case 1 is paper, 2 — a fill without trace channels (C, M), 3 — the same in the window;
/// `keep` — zero does not paint: in window 1 — X 100 %, in 2 — the fill, in window 3 — X 100 % over
/// the fill.
fn zero_tint_points(erase: bool) -> Vec<(usize, usize, [u8; 4])> {
    let x = [255, 128, 0, 0];
    let fill = [153, 102, 51, 0];
    let x_over_fill = [255, 128, 51, 0];
    vec![
        (115, 135, if erase { [0, 0, 0, 0] } else { x }),
        (50, 70, x),
        (305, 135, if erase { [0, 0, 51, 0] } else { fill }),
        (240, 70, fill),
        (495, 135, if erase { [0, 0, 51, 0] } else { x_over_fill }),
        (450, 90, x_over_fill),
        (425, 65, fill),
    ]
}

/// Plate values at the points — ±1 (M = 0.5 · 255).
fn assert_points(
    plates: &[Vec<(String, Vec<u8>)>],
    width: usize,
    height: usize,
    points: &[(usize, usize, [u8; 4])],
) {
    for (x, y, want) in points {
        let got = ["Cyan", "Magenta", "Yellow", "Black"]
            .map(|name| plate(plates, name)[(height - 1 - y) * width + x]);
        let close = got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 1);
        assert!(close, "({x}, {y}): {got:?} against {want:?}");
    }
}

/// Dump for comparison with gs: the input, the output and the points with the expectation by hand
/// (`c_<case>_points.txt`: x y C M Y K).
fn dump_points(name: &str, input: &[u8], output: &[u8], points: &[(usize, usize, [u8; 4])]) {
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    for (kind, bytes) in [("in", input), ("out", output)] {
        std::fs::write(dir.join(format!("c_{name}_{kind}.pdf")), bytes).expect("entry");
    }
    let lines: Vec<String> = points
        .iter()
        .map(|(x, y, v)| format!("{x} {y} {} {} {} {}", v[0], v[1], v[2], v[3]))
        .collect();
    std::fs::write(dir.join(format!("c_{name}_points.txt")), lines.join("\n")).expect("entry");
}

/// Three cases of the explanation at the value of `mode`: points by hand (our renderer; gs — the
/// dump), the `/CS0` record, the warning — three paintings by a vector at any value.
///
fn zero_tint_cases(mode: OverprintZero, name: &str) {
    let input = zero_tint(ZERO_TINT, "1 0.5 0 0");
    let edited = edit(&input, &convert_mode(mode)).unwrap();
    let erase = mode != OverprintZero::Keep;
    let points = zero_tint_points(erase);
    dump_points(name, &input, &edited.bytes, &points);
    assert_points(&plates(&edited.bytes), 610, 270, &points);
    let record = cs0(&edited.bytes);
    if erase {
        assert!(is_process_devicen(&record, &["Cyan", "Magenta"]));
    } else {
        assert_eq!(record, Object::Name(ifpdf_model::Name::new("DeviceCMYK")));
    }
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_overprint_zero")
        .expect("warning");
    assert!(
        warning
            .text
            .contains(": 3: vector 3, images with a possible zero 0, shadings 0, patterns 0;"),
        "{}",
        warning.text
    );
}

/// A yellow background (a process ink outside the trace of X, in the trace of Z), under `OP` an
/// image and an axial shading `[/X /Z]` (C = x, M = 0.5 · x, Y = z) with an empty Z (x = 1, z = 0):
/// the image — 10–40, the shading — 60–90 in x, both 10–40 in y. In the input an empty Z erases
/// only its own plate, the Yellow of the background is intact.
fn empty_ink_objects() -> Vec<u8> {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace 21 0 R",
        &[255, 0],
    );
    let shading = b"<</ShadingType 2 /ColorSpace 21 0 R /Coords [0 0 100 0] \
                    /Function [<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] /N 1>> \
                    <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1>>]>>";
    let page = Page::new(
        b"0 0 1 0 k 0 0 100 100 re f /OP gs q 30 0 0 30 10 10 cm /I Do Q \
          q 60 10 30 30 re W n /S sh Q",
        &format!("<</XObject <</I 30 0 R>> /Shading <</S 31 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page])
        .obj(30, &image)
        .obj(31, shading)
        .obj(21, b"[/DeviceN [/X /Z] /DeviceCMYK 22 0 R]")
        .obj(
            22,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.5 mul 3 -1 roll 0 }",
            ),
        )
        .bytes()
}

/// An image and a shading with an empty ink over a process background at the value of `mode`:
/// points by hand (C 255, M 128; Yellow — 0 at `erase`, otherwise the background 255; outside the
/// objects — the background), our renderer; gs — the dump. In the count — image 1, shading 1 at any
/// value.
fn empty_ink_cases(mode: OverprintZero, name: &str) {
    let input = empty_ink_objects();
    let mut ticket = convert_xz();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = mode;
    }
    let edited = edit(&input, &ticket).unwrap();
    let yellow = if mode == OverprintZero::Erase { 0 } else { 255 };
    let points = vec![
        (25, 25, [255, 128, yellow, 0]),
        (75, 25, [255, 128, yellow, 0]),
        (50, 70, [0, 0, 255, 0]),
    ];
    dump_points(name, &input, &edited.bytes, &points);
    assert_points(&plates(&edited.bytes), 100, 100, &points);
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_overprint_zero")
        .expect("warning");
    assert!(
        warning
            .text
            .contains(": 2: vector 0, images with a possible zero 1, shadings 1, patterns 0;"),
        "{}",
        warning.text
    );
}

/// `keep` — (A): the trace zero paints nothing, neither for a vector nor for an image and a
/// shading.
#[test]
fn overprint_zero_keep() {
    zero_tint_cases(OverprintZero::Keep, "zero_keep");
    empty_ink_cases(OverprintZero::Keep, "empty_keep");
}

/// `erase` — (B): the trace zero erases the channel for all.
#[test]
fn overprint_zero_erase() {
    zero_tint_cases(OverprintZero::Erase, "zero_erase");
    empty_ink_cases(OverprintZero::Erase, "empty_erase");
}

/// `erase_vector` — (V): a vector — as `erase`, an image and a shading — as `keep`.
#[test]
fn overprint_zero_erase_vector() {
    zero_tint_cases(OverprintZero::EraseVector, "zero_erase_vector");
    empty_ink_cases(OverprintZero::EraseVector, "empty_erase_vector");
}

/// A yellow background; under `OP`+`OPM 1` (`opm1`, otherwise `OP` without `/OPM`): a vector `/X`
/// at tint `x` (10–20), an image `[/X /Z]` with the sample (`ix`, `iz`), an axial shading `[/X /Z]`
/// f ≡ (`sx`, `sz`), an uncoloured pattern over X (its own tint transform — its own unit) at tint
/// `px`. X → C = x, M = 0.5 · x; Z → Y = z. `xz` — whether the space `[/X /Z]` exists (without it
/// the trace of X — C, M; with it the trace by the ink of X — C, M, Y: X at tint 1 gives a trace
/// zero in Y).
fn kinds(x: &str, image: [u8; 2], shading: [&str; 2], px: &str, xz: bool, opm1: bool) -> Vec<u8> {
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 10 10 re f",
    );
    let space = if xz { "21 0 R" } else { "20 0 R" };
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace {space}"
        ),
        if xz { &image[..] } else { &image[..1] },
    );
    let f = |v: &str| format!("<</FunctionType 2 /Domain [0 1] /C0 [{v}] /C1 [{v}] /N 1>>");
    let functions = if xz {
        format!("[{} {}]", f(shading[0]), f(shading[1]))
    } else {
        f(shading[0])
    };
    let shading =
        format!("<</ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Function {functions}>>");
    let page = Page::new(
        format!(
            "0 0 1 0 k 0 0 100 100 re f /OP gs /X cs {x} scn 10 60 10 10 re f \
             q 30 0 0 30 10 10 cm /I Do Q q 60 10 30 30 re W n /S sh Q \
             /P cs {px} /T scn 60 60 30 30 re f"
        )
        .as_bytes(),
        &format!(
            "<</ColorSpace <</X 20 0 R {}/P [/Pattern [/Separation /X /DeviceCMYK 23 0 R]]>> \
             /XObject <</I 30 0 R>> /Shading <</S 31 0 R>> /Pattern <</T 41 0 R>> {}>>",
            if xz { "/XZ 21 0 R " } else { "" },
            if opm1 { OPM1 } else { OP }
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let function = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 1>>";
    let mut doc = Doc::new(vec![page]).obj(
        20,
        format!("[/Separation /X /DeviceCMYK {function}]").as_bytes(),
    );
    if xz {
        doc = doc.obj(21, b"[/DeviceN [/X /Z] /DeviceCMYK 22 0 R]").obj(
            22,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.5 mul 3 -1 roll 0 }",
            ),
        );
    }
    doc.obj(23, function.as_bytes())
        .obj(30, &image)
        .obj(31, shading.as_bytes())
        .obj(41, &cell)
        .bytes()
}

/// Ticket of X and Z with the trace zero `mode`.
fn convert_xz_mode(mode: OverprintZero) -> Ticket {
    let mut ticket = convert_xz();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = mode;
    }
    ticket
}

const MODES: [OverprintZero; 3] = [
    OverprintZero::Keep,
    OverprintZero::Erase,
    OverprintZero::EraseVector,
];

/// The warning by kinds: the trace zero of a vector, an image (empty Z), a shading (empty Z) and a
/// pattern — one painting each at any value, under `OPM 1` and without it. A pattern under `OPM 1`
/// — as without it (`/OPM 1` does not apply to the current space Pattern, ISO 32000-2 §8.6.7): the
/// base — the DeviceN of the trace at any value. The composition of the trace is not checked here
/// (the trace by ink — `trace_by_ink_*`).
///
#[test]
fn overprint_zero_counts_by_kind() {
    let input = kinds("0", [255, 0], ["1", "0"], "0", true, true);
    // Without `/OPM 1` a vector and a pattern — the DeviceN of the trace at any value: in the count
    // by kind.
    let other = kinds("0", [255, 0], ["1", "0"], "0", true, false);
    for mode in MODES {
        let edited = edit(&other, &convert_xz_mode(mode)).unwrap();
        let text = edited
            .applied
            .warnings
            .iter()
            .find(|w| w.code == "inks.convert_overprint_zero")
            .map(|w| w.text.clone())
            .unwrap_or_default();
        assert!(
            text.contains(": 4: vector 1, images with a possible zero 1, shadings 1, patterns 1;"),
            "{mode:?}: {text}"
        );
    }
    for mode in MODES {
        let edited = edit(&input, &convert_xz_mode(mode)).unwrap();
        let warning = edited
            .applied
            .warnings
            .iter()
            .find(|w| w.code == "inks.convert_overprint_zero")
            .expect("warning");
        assert!(
            warning
                .text
                .contains(": 4: vector 1, images with a possible zero 1, shadings 1, patterns 1;"),
            "{mode:?}: {}",
            warning.text
        );
        let Object::Dict(page) = object(&edited.bytes, 3) else {
            panic!("page");
        };
        let Some(Object::Dict(resources)) = page.get(b"Resources") else {
            panic!("resources");
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
            panic!("spaces");
        };
        let Some(Object::Array(items)) = deref(&edited.bytes, spaces.get(b"P")) else {
            panic!("/P");
        };
        let base = items.get(1).expect("base");
        let devicen = Object::Name(ifpdf_model::Name::new("DeviceN"));
        assert!(
            matches!(base, Object::Array(items) if items.first() == Some(&devicen)),
            "{mode:?}: {base:?}"
        );
    }
}

/// Safeguard (item 8, decision 2): without trace zeros under overprint (only X, trace C and M; all
/// values nonzero; under `OPM 1` and without it) the output is byte for byte one at any value,
/// there is no warning. Except the image: a Separation image — an Indexed with a table of all
/// tints, the record of tint 0 — a trace zero; a possible zero sample — in the count.
///
#[test]
fn overprint_zero_no_zeros_same_bytes() {
    for opm1 in [true, false] {
        let input = kinds("1", [255, 255], ["0.5", "0.5"], "1", false, opm1);
        let outputs: Vec<_> = MODES
            .iter()
            .map(|mode| edit(&input, &convert_xz_mode(*mode)).unwrap())
            .collect();
        for edited in &outputs {
            assert_eq!(only_images(edited), Some(1), "{opm1}");
            assert_ne!(edited.bytes, input);
        }
        assert!(outputs.windows(2).all(|w| w[0].bytes == w[1].bytes));
    }
}

/// A trace of all four (C1 = [0.8 0.1 0.4 0.2]): a zero under `OPM 1` — the record of a DeviceN of
/// all four (DeviceCMYK does not paint zero at `/OPM 1`), the window of case 1 — paper.
#[test]
fn zero_tint_full_trace() {
    let input = zero_tint(ZERO_TINT, "0.8 0.1 0.4 0.2");
    let edited = edit(&input, &convert_x()).unwrap();
    let out = plates(&edited.bytes);
    assert_eq!(cmyk(&out, 115, 135), [0, 0, 0, 0]);
    assert_eq!(cmyk(&out, 305, 135), [0, 0, 0, 0]);
    assert!(is_process_devicen(
        &cs0(&edited.bytes),
        &["Cyan", "Magenta", "Yellow", "Black"]
    ));
}

/// Without trace zeros under `OPM 1` the output is as before byte for byte: the same input with
/// overprint switched off (`/OP false` in a separate `ExtGState` object) gives the same output
/// objects, except this one (it is carried over as in the input); the record — `/DeviceCMYK`.
#[test]
fn zero_tint_no_zero_bytes_as_before() {
    let body = "/CS0 cs 1 scn 40 60 150 150 re f\n\
                q /GS0 gs /CS0 cs 0.5 scn 85 105 60 60 re f Q\n\
                q /GS0 gs /CS0 cs 1 scn 275 105 60 60 re f Q\n";
    let on = zero_tint(body, "1 0.5 0 0");
    let off = Doc::new(vec![
        Page::new(
            body.as_bytes(),
            "<</ColorSpace <</CS0 5 0 R>> /ExtGState <</GS0 6 0 R>>>>",
        )
        .extra(" /MediaBox [0 0 610 270]"),
    ])
    .obj(6, b"<</Type /ExtGState /OP false /op false /OPM 1>>")
    .obj(5, &object_bytes(&on, 5))
    .bytes();
    let (a, b) = (
        edit(&on, &convert_x()).unwrap(),
        edit(&off, &convert_x()).unwrap(),
    );
    let (mut ra, mut rb) = (raws(&a.bytes), raws(&b.bytes));
    assert!(ra.remove(&6) != rb.remove(&6));
    assert!(ra == rb, "the output objects, except ExtGState, differ");
    assert_eq!(
        cs0(&a.bytes),
        Object::Name(ifpdf_model::Name::new("DeviceCMYK"))
    );
    assert!(!codes(&a.applied).contains(&"inks.convert_overprint_zero"));
}

/// Raw bytes of the input object `number`.
fn object_bytes(bytes: &[u8], number: u32) -> Vec<u8> {
    raws(bytes).remove(&number).expect("object")
}

fn convert_x() -> Ticket {
    convert_mode(OverprintZero::EraseVector)
}

/// X by a type 4 function `fn` (`/ColorSpace` — `/X`), the background — Yellow, overprint `OP`+`OPM
/// 1`.
fn calc_x(body: &str, program: &[u8]) -> Vec<u8> {
    let page = Page::new(
        format!("0 0 1 0 k 0 0 100 100 re f {body}").as_bytes(),
        &format!("<</ColorSpace <</X [/Separation /X /DeviceCMYK 33 0 R]>> {OPM1}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page])
        .obj(
            33,
            &stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                program,
            ),
        )
        .bytes()
}

/// The trace under `OPM 1` — by evaluation: for a type 4 function parsing by form gives 'unknown'
/// for all channels, and X → (t, 0.5 t, 0, 0) — Y and K are identically zero. X at tint 1 under
/// overprint — there are no trace zeros (C, M): the record is DeviceCMYK, the yellow background
/// under X is kept, as in the input with X.
#[test]
fn opm1_trace_by_evaluation() {
    let input = calc_x(
        "/OP gs /X cs 1 scn 10 10 30 30 re f",
        b"{ dup 0.5 mul 0 0 }",
    );
    let edited = edit(&input, &convert()).unwrap();
    let (before, after) = (plates(&input), plates(&edited.bytes));
    assert_eq!(plate(&after, "Yellow"), plate(&before, "Yellow"));
    assert_eq!(at(&after, "Cyan", 20, 20), 255);
    assert!(!codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
}

/// A channel not caught by the probe (K = 1 only at 0.9700 < t < 0.9705 — narrower than the grid
/// step 1/1024), for a record with a trace by evaluation: a value outside the trace would be
/// lost — a refusal, not a silent corruption.
#[test]
fn opm1_value_outside_probed_trace_refused() {
    let input = calc_x(
        "/X cs 0.9702 scn 10 10 30 30 re f /OP gs 0 scn 50 50 20 20 re f",
        b"{ dup dup 0.9700 gt exch 0.9705 lt and { 1 } { 0 } ifelse 0 0 3 -1 roll }",
    );
    assert_eq!(
        refused(&input, &convert_mode(OverprintZero::EraseVector)),
        "inks.convert_unsupported"
    );
}

/// Dump for comparison with gs: the input, the output and the trace channels
/// (`c_<case>_trace.txt`).
fn dump_trace(name: &str, input: &[u8], output: &[u8], trace: &[&str]) {
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    for (kind, bytes) in [("in", input), ("out", output)] {
        std::fs::write(dir.join(format!("c_{name}_{kind}.pdf")), bytes).expect("entry");
    }
    std::fs::write(dir.join(format!("c_{name}_trace.txt")), trace.join(" ")).expect("entry");
}

/// C, M, Y, K of the 100 × 100 page at the point (x, y) from the lower left corner.
fn cmyk100(plates: &[Vec<(String, Vec<u8>)>], x: usize, y: usize) -> [u8; 4] {
    ["Cyan", "Magenta", "Yellow", "Black"].map(|name| at(plates, name, x, y))
}

/// The trace — by ink: X is defined by two spaces — `/CS0` (X → Magenta) and `/CS1` (X → Cyan). The
/// lower square of `/CS0` at tint 1, the upper of `/CS1` at tint 0 under `OP`+`OPM 1` on a yellow
/// background. In the input both paint the X plate: the upper erases the lower, does not touch
/// Yellow. The trace of X — Cyan and Magenta: the upper after conversion erases also the Magenta of
/// the lower (by its own record — only Cyan), Yellow — as in the input. The spaces — as direct
/// resource arrays and as indirect objects (item 8: indirect ones did not get into the trace
/// survey).
#[test]
fn trace_by_ink_two_alternates() {
    let fun = |c1: &str| {
        format!(
            "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [{c1}] /N 1>>]"
        )
    };
    for indirect in [false, true] {
        let spaces = if indirect {
            "/CS0 5 0 R /CS1 6 0 R".to_string()
        } else {
            format!("/CS0 {} /CS1 {}", fun("0 1 0 0"), fun("1 0 0 0"))
        };
        let page = Page::new(
            b"0 0 1 0 k 0 0 100 100 re f /CS0 cs 1 scn 10 10 50 50 re f \
              q /OP gs /CS1 cs 0 scn 30 30 50 50 re f Q",
            &format!("<</ColorSpace <<{spaces}>> {OPM1}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        let mut doc = Doc::new(vec![page]);
        if indirect {
            doc = doc
                .obj(5, fun("0 1 0 0").as_bytes())
                .obj(6, fun("1 0 0 0").as_bytes());
        }
        let input = doc.bytes();
        let edited = edit(&input, &convert_mode(OverprintZero::EraseVector)).unwrap();
        if !indirect {
            dump_trace(
                "ink_two_alternates",
                &input,
                &edited.bytes,
                &["Cyan", "Magenta"],
            );
        }
        let (before, after) = (plates(&input), plates(&edited.bytes));
        assert_eq!(
            cmyk100(&after, 40, 40),
            [0, 0, 0, 0],
            "the top over the bottom"
        );
        assert_eq!(
            cmyk100(&after, 70, 70),
            [0, 0, 255, 0],
            "the top over the background"
        );
        assert_eq!(cmyk100(&after, 20, 20), [0, 255, 0, 0], "the bottom");
        assert_eq!(plate(&after, "Yellow"), plate(&before, "Yellow"));
        let Object::Dict(page) = object(&edited.bytes, 3) else {
            panic!("page");
        };
        let Some(Object::Dict(resources)) = page.get(b"Resources") else {
            panic!("resources");
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
            panic!("spaces");
        };
        let cs1 = match spaces.get(b"CS1") {
            Some(Object::Ref(id)) => object(&edited.bytes, id.num),
            Some(other) => other.clone(),
            None => panic!("/CS1"),
        };
        assert!(
            is_process_devicen(&cs1, &["Cyan", "Magenta"]),
            "{indirect}: {cs1:?}"
        );
    }
}

/// The trace plates of the output = the input through the alternate (the object paints all
/// channels, with zero too), the other process plates = the input with X (overprint is kept) — our
/// renderer, ±1.
fn trace_relation(input: &[u8], output: &[u8], trace: &[&str]) {
    let (out, with_x) = (plates(output), plates(input));
    let alternate = plates_device(input, &["X", "Z"]);
    for name in ["Cyan", "Magenta", "Yellow", "Black"] {
        let reference = if trace.contains(&name) {
            &alternate
        } else {
            &with_x
        };
        let (a, b) = (plate(&out, name), plate(reference, name));
        let worst = a.iter().zip(b).map(|(p, q)| p.abs_diff(*q)).max();
        // ±1 — the rounding of M = 0.5 · 255 (the image table against the renderer's evaluation).
        assert!(a.len() == b.len() && worst <= Some(1), "{name}: {worst:?}");
    }
}

/// A black background, the lower square X at tint 1 (10–60, without overprint), under `OP` (without
/// `/OPM`): `under` — over the lower one (30–50), `over` — over the background outside the trace
/// (65–85). X → C = t, M = 0.5 · t (object 20); DeviceN `[/X /Z]` → (x, 0.5 · x, z, 0) by a type 4
/// function (object 21, `/XZ`): the trace of X and Z — Cyan, Magenta, Yellow (a group through the
/// common DeviceN).
fn op_objects(under: &str, over: &str, resources: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let page = Page::new(
        format!(
            "0 0 0 1 k 0 0 100 100 re f /X cs 1 scn 10 10 50 50 re f /OP gs \
             q 30 30 20 20 re W n {under} Q q 65 65 20 20 re W n {over} Q"
        )
        .as_bytes(),
        &format!("<</ColorSpace <</X 20 0 R /XZ 21 0 R>> {OP} {resources}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let mut doc = Doc::new(vec![page])
        .obj(
            20,
            b"[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
              /C1 [1 0.5 0 0] /N 1>>]",
        )
        .obj(21, b"[/DeviceN [/X /Z] /DeviceCMYK 22 0 R]")
        .obj(
            22,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.5 mul 3 -1 roll 0 }",
            ),
        );
    for (number, body) in extra {
        doc = doc.obj(*number, body);
    }
    doc.bytes()
}

fn convert_xz() -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: vec!["X".into(), "Z".into()],
            ..Default::default()
        }),
    }
}

/// X and Z, `erase` — the whole trace for images and shadings (item 7, decision 2; item 8, decision
/// 2).
fn convert_xz_erase() -> Ticket {
    let mut ticket = convert_xz();
    if let Some(convert) = ticket.convert.as_mut() {
        convert.overprint_zero = OverprintZero::Erase;
    }
    ticket
}

/// Images under overprint at `erase` — the whole trace, with zero too (item 8 — the parameter
/// value): an image `[/X /Z]` with the sample (0, 0) over the lower square X erases the trace
/// channels (in the input it erases the X and Z plates; before — by nonzero samples — it was
/// removed as 'without painting channels'); with the sample (255, 0) over a black background it
/// does not touch Black, paints Yellow (channel Z) with zero. Output against input — our renderer
/// and gs.
#[test]
fn image_under_overprint_paints_trace() {
    let image = |x: u8| {
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace 21 0 R",
            &[x, 0],
        )
    };
    let input = op_objects(
        "30 0 0 30 25 25 cm /I0 Do",
        "30 0 0 30 60 60 cm /I1 Do",
        "/XObject <</I0 30 0 R /I1 31 0 R>>",
        &[(30, image(0)), (31, image(255))],
    );
    let edited = edit(&input, &convert_xz_erase()).unwrap();
    let trace = ["Cyan", "Magenta", "Yellow"];
    dump_trace("image_trace", &input, &edited.bytes, &trace);
    let out = plates(&edited.bytes);
    assert_eq!(cmyk100(&out, 40, 40), [0, 0, 0, 0], "erases the bottom");
    let over = cmyk100(&out, 75, 75);
    assert!(over[0] == 255 && matches!(over[1], 127 | 128) && over[2..] == [0, 255]);
    trace_relation(&input, &edited.bytes, &trace);
}

/// Shadings under overprint at `erase` — the same (decision 2): an axial shading `[/X /Z]` with f ≡
/// (0, 0) over the lower square erases the trace channels, with f ≡ (1, 0) over a black background
/// it does not touch Black (before — by parsing a type 4 g 'unknown' — DeviceCMYK, Black was
/// knocked out). Output against input — our renderer and gs.
#[test]
fn shading_under_overprint_paints_trace() {
    let shading = |x: &str| {
        format!(
            "<</ShadingType 2 /ColorSpace 21 0 R /Coords [0 0 100 0] /Extend [true true] \
             /Function [<</FunctionType 2 /Domain [0 1] /C0 [{x}] /C1 [{x}] /N 1>> \
             <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] /N 1>>]>>"
        )
        .into_bytes()
    };
    let input = op_objects(
        "/S0 sh",
        "/S1 sh",
        "/Shading <</S0 30 0 R /S1 31 0 R>>",
        &[(30, shading("0")), (31, shading("1"))],
    );
    let edited = edit(&input, &convert_xz_erase()).unwrap();
    let trace = ["Cyan", "Magenta", "Yellow"];
    dump_trace("shading_trace", &input, &edited.bytes, &trace);
    let out = plates(&edited.bytes);
    assert_eq!(cmyk100(&out, 40, 40), [0, 0, 0, 0], "erases the bottom");
    let over = cmyk100(&out, 75, 75);
    assert!(over[0] == 255 && matches!(over[1], 127 | 128) && over[2..] == [0, 255]);
    trace_relation(&input, &edited.bytes, &trace);
}

/// An uncoloured pattern over X under overprint without `/OPM 1` (before — refusal): `[/Pattern
/// <DeviceN of the trace>]`, the `scn` operands — the values in the trace channels (X 1 → Cyan
/// 0.8, Yellow 0.4, Black 0.2). Our renderer does not paint `PaintType 2` patterns (neither in the
/// input nor in the output) — output against input only with gs (the trace mode of
/// `gs_convert.py`: the Magenta of the background = the input with X, the trace channels = the
/// input through the alternate).
#[test]
fn uncolored_pattern_under_overprint_trace() {
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 10 10 re f",
    );
    let page = Page::new(
        format!("{BACK}/OP gs /P cs 1 /T scn 10 10 30 30 re f").as_bytes(),
        &format!("<</ColorSpace <</P [/Pattern {X}]>> /Pattern <</T 41 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page]).obj(41, &cell).bytes();
    let edited = edit(&input, &convert()).unwrap();
    dump_trace(
        "pattern_trace",
        &input,
        &edited.bytes,
        &["Cyan", "Yellow", "Black"],
    );
    let Object::Dict(page) = object(&edited.bytes, 3) else {
        panic!("page");
    };
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("resources");
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("spaces");
    };
    match deref(&edited.bytes, spaces.get(b"P")) {
        Some(Object::Array(items)) => {
            assert_eq!(
                items.first(),
                Some(&Object::Name(ifpdf_model::Name::new("Pattern")))
            );
            assert!(is_process_devicen(
                items.get(1).expect("base"),
                &["Cyan", "Yellow", "Black"]
            ));
        }
        other => panic!("/P: {other:?}"),
    }
    let text = String::from_utf8_lossy(&edited.bytes).into_owned();
    assert!(text.contains("/P cs 0.8 0.4 0.2 /T scn"), "operands");
}

/// A value outside the trace in image samples: DeviceN `[/X /Z]` → (x, 0, z, k), k = 1 only at
/// 0.9700 < x < 0.9705 (narrower than the probe grid step); an image under overprint with `/Decode
/// [0.9702 0.9702 0 1]` gives K outside the trace — a refusal with the object, not a silent loss of
/// a channel.
#[test]
fn image_value_outside_trace_refused() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace [/DeviceN [/X /Z] /DeviceCMYK 33 0 R] /Decode [0.9702 0.9702 0 1]",
        &[255, 0],
    );
    let page = Page::new(
        format!("{BACK}/OP gs q 30 0 0 30 10 10 cm /I Do Q").as_bytes(),
        &format!("<</XObject <</I 30 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page])
        .obj(30, &image)
        .obj(
            33,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 1 index dup 0.9700 gt exch 0.9705 lt and { 1 } { 0 } ifelse 0 3 1 roll }",
            ),
        )
        .bytes();
    assert_eq!(refused(&input, &convert_xz()), "inks.convert_unsupported");
}

/// X by a type 4 function: (t, 0, 0, k), k = 1 only at 0.9725 < t < 0.9726 — between the points of
/// the probe grid (995/1024 and 996/1024), but 248/255 and 0.97 + 0.01 · 257/1024 fall in.
const NARROW: &[u8] = b"{ dup dup 0.9725 gt exch 0.9726 lt and { 1 } { 0 } ifelse 0 0 3 -1 roll }";

/// A value outside the trace in an Indexed table (decision 4): Indexed over X, record 0 (t = 0)
/// under `OP`+`OPM 1` — a trace zero, the base — the DeviceN of the trace [Cyan]; record 1 (byte
/// F8, t = 248/255) is converted with K = 1 outside the trace — a refusal, not a silent loss.
#[test]
fn indexed_value_outside_trace_refused() {
    let page = Page::new(
        format!("{BACK}/OP gs /I cs 0 sc 10 10 30 30 re f").as_bytes(),
        &format!(
            "<</ColorSpace <</I [/Indexed [/Separation /X /DeviceCMYK 33 0 R] 1 <00F8>]>> \
             {OPM1}>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        NARROW,
    );
    let input = Doc::new(vec![page]).obj(33, &function).bytes();
    assert_eq!(refused(&input, &convert()), "inks.convert_unsupported");
}

/// A value outside the trace in a shading function (decision 4): an axial shading X under
/// overprint, f(t) = 0.97 + 0.01 · t; g ∘ f on the grid of the shading domain gives K outside the
/// trace — a refusal.
#[test]
fn shading_value_outside_trace_refused() {
    let page = Page::new(
        format!("{BACK}/OP gs /S sh").as_bytes(),
        &format!("<</Shading <</S 30 0 R>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    let input = Doc::new(vec![page])
        .obj(
            30,
            b"<</ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 33 0 R] \
              /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0.97] \
              /C1 [0.98] /N 1>>>>",
        )
        .obj(
            33,
            &stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                NARROW,
            ),
        )
        .bytes();
    assert_eq!(refused(&input, &convert()), "inks.convert_unsupported");
}

/// A 100 × 100 page: a Cyan 60 % background, a square and a stroke of X at tint 0.5 under `OP`
/// without `/OPM`; X → (0, t, 0, 0) by the function `tint` (object 5).
///
fn cyan_back(tint: &[u8]) -> Vec<u8> {
    let page = Page::new(
        b"0.6 0 0 0 k 0 0 100 100 re f /OP gs /CS0 cs 0.5 scn 25 25 50 50 re f \
          0.5 SCN /CS0 CS 4 w 10 90 m 90 90 l S",
        &format!("<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK 5 0 R]>> {OP}>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page]).obj(5, tint).bytes()
}

/// A vector under `OP` without `/OPM 1` with a tint function of types 4 and 0 whose trace is only
/// Magenta: the mask — a probe grid, not parsing of the kind of the function (type 4 — 'unknown',
/// type 0 — 'nonzero' for all four). The Cyan of the background under the object = the input with
/// X (153), Magenta = the input through the alternate — at all three values; our renderer (gs —
/// the dump `S143_DUMP`, `gs_convert.py`).
#[test]
fn opm0_trace_by_probes_type4_and_type0() {
    let type4 = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{0 exch 0 0}",
    );
    let type0 = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
        &[0, 0, 0, 0, 0, 255, 0, 0],
    );
    for (name, tint) in [("type4", type4), ("type0", type0)] {
        let input = cyan_back(&tint);
        assert_eq!(cmyk100(&plates(&input), 50, 50)[0], 153, "{name}: input");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            if mode == OverprintZero::default() {
                dump_trace(&format!("opm0_{name}"), &input, &edited.bytes, &["Magenta"]);
            }
            trace_relation(&input, &edited.bytes, &["Magenta"]);
        }
    }
}

/// X → (0, t, 0, 0): Indexed `/I` over X (records 0 and 1 — tint 0 and 1) and an uncoloured pattern
/// `/P` over X; `/G1` — `OP` with `/OPM 1`.
fn opm1_wrapped(body: &str) -> Vec<u8> {
    let x = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 1 0 0] /N 1>>]";
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources <<>>",
        b"0 0 10 10 re f",
    );
    let page = Page::new(
        body.as_bytes(),
        &format!(
            "<</ColorSpace <</X {x} /I [/Indexed {x} 1 <00FF>] /P [/Pattern {x}]>> \
             /ExtGState <</G1 <</OP true /op true /OPM 1>>>> /Pattern <</T 41 0 R>>>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page]).obj(41, &cell).bytes()
}

/// Indexed (vector) over X under `OP` with `/OPM 1` (probes `p3_idxvec`, `p2_idxvec_opm1`): the
/// current space is Indexed, `/OPM 1` does not apply (ISO 32000-2 §8.6.7) — the record in the
/// DeviceN of the trace [Magenta] at any value of the parameter. Record 1 over Cyan 60 %: Cyan =
/// the input with X (153). Record 0 over the left half (X 100 % under `OPM 1`) and the right (Cyan
/// 60 %): Magenta on the left is erased, Cyan on the right is intact. Our renderer (gs — the dump
/// `S143_DUMP`, `gs_convert.py`).
#[test]
fn indexed_opm1_trace_any_mode() {
    let cases = [
        (
            "idx_opm1_one",
            "0.6 0 0 0 k 0 0 100 100 re f /G1 gs /I cs 1 sc 25 25 50 50 re f",
        ),
        (
            "idx_opm1_zero",
            "/G1 gs /X cs 1 scn 0 0 50 100 re f 0.6 0 0 0 k 50 0 50 100 re f \
             /I cs 0 sc 25 25 50 50 re f",
        ),
    ];
    for (name, body) in cases {
        let input = opm1_wrapped(body);
        let before = plates(&input);
        assert_eq!(cmyk100(&before, 60, 50)[0], 153, "{name}: input");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            if mode == OverprintZero::default() {
                dump_trace(name, &input, &edited.bytes, &["Magenta"]);
            }
            trace_relation(&input, &edited.bytes, &["Magenta"]);
        }
    }
}

/// An uncoloured pattern over X under `OP` with `/OPM 1` (S2, decision 2; probe `p3_tile`): the
/// base — the DeviceN of the trace [Magenta] at any value of the parameter, the operands — the
/// value in the trace channel. Our renderer does not paint `PaintType 2` patterns — output against
/// input with gs (the dump `S143_DUMP`, `gs_convert.py`: the Cyan of the background = the input
/// with X, Magenta = the input through the alternate).
#[test]
fn uncolored_pattern_opm1_trace_any_mode() {
    let input = opm1_wrapped("0.6 0 0 0 k 0 0 100 100 re f /G1 gs /P cs 1 /T scn 25 25 50 50 re f");
    for mode in MODES {
        let edited = edit(&input, &convert_mode(mode)).unwrap();
        if mode == OverprintZero::default() {
            dump_trace("pattern_opm1", &input, &edited.bytes, &["Magenta"]);
        }
        let Object::Dict(page) = object(&edited.bytes, 3) else {
            panic!("page");
        };
        let Some(Object::Dict(resources)) = page.get(b"Resources") else {
            panic!("resources");
        };
        let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
            panic!("spaces");
        };
        let Some(Object::Array(items)) = deref(&edited.bytes, spaces.get(b"P")) else {
            panic!("/P");
        };
        assert!(
            is_process_devicen(items.get(1).expect("base"), &["Magenta"]),
            "{mode:?}: {items:?}"
        );
        let text = String::from_utf8_lossy(&edited.bytes).into_owned();
        assert!(text.contains("/P cs 1 /T scn"), "{mode:?}: operands");
    }
}

/// X → (0, t, 0, 0) (`/CS0`); `/G1` — `OP`, with `/OPM 1` at `opm1`; `/St` — a 1 × 1 stencil
/// (`/ImageMask true`), `/F3` — a Type 3 font with the glyph `a` on `d1` (a square over the whole
/// field; the colour — the current fill colour, ISO 32000-2 §9.6.4).
fn stencil_doc(body: &str, opm1: bool) -> Vec<u8> {
    let opm = if opm1 { " /OPM 1" } else { "" };
    let page = Page::new(
        body.as_bytes(),
        &format!(
            "<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>> /ExtGState <</G1 <</OP true /op true{opm}>>>> \
             /XObject <</St 50 0 R>> /Font <</F3 51 0 R>>>>"
        ),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page])
        .obj(
            50,
            &stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 \
                 /ImageMask true /Decode [1 0]",
                &[0xFF],
            ),
        )
        .obj(
            51,
            b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
              /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 52 0 R>> \
              /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 \
              /Widths [1000] /Resources <<>>>>",
        )
        .obj(
            52,
            &stream("", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
        )
        .bytes()
}

const STENCIL: &str = "q 50 0 0 50 25 25 cm /St Do Q";
const GLYPH: &str = "BT /F3 50 Tf 25 25 Td (a) Tj ET";
const INLINE: &str =
    "q 50 0 0 50 25 25 cm BI /W 1 /H 1 /BPC 1 /IM true /D [1 0] /F /AHx ID FF> EI Q";

/// A stencil (XObject and `BI /IM true`) and a Type 3 glyph on `d1` in the colour of X under
/// overprint (probes `p1_f2_opm0_stencil`, `p2_stencil_opm1`) — as an outline: (a) at tint 0.5
/// under `OP` without `/OPM` over Cyan 60 % — Cyan = the input with X (153), Magenta = the input
/// through the alternate at all values; (b) at tint 0 under `OP` with `/OPM 1` over X 100 % (the
/// left half): `erase` and `erase_vector` erase Magenta (as the input through the alternate),
/// `keep` — no (the former X 100 % on the left, 255); the zero — in the count of the warning of the
/// kind 'vector' (for a glyph — the show and the outline of the glyph, two paintings). Our renderer
/// (gs — the dump `S143_DUMP`, `gs_convert.py`).
#[test]
fn stencil_and_type3_d1_under_overprint() {
    for (name, paint) in [("stencil", STENCIL), ("inline", INLINE), ("glyph", GLYPH)] {
        let input = stencil_doc(
            &format!("0.6 0 0 0 k 0 0 100 100 re f /G1 gs /CS0 cs 0.5 scn {paint}"),
            false,
        );
        assert_eq!(cmyk100(&plates(&input), 50, 50)[0], 153, "{name}: input");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            if mode == OverprintZero::default() {
                dump_trace(&format!("{name}_opm0"), &input, &edited.bytes, &["Magenta"]);
            }
            trace_relation(&input, &edited.bytes, &["Magenta"]);
        }
        let input = stencil_doc(
            &format!(
                "/G1 gs /CS0 cs 1 scn 0 0 50 100 re f 0.6 0 0 0 k 50 0 50 100 re f \
                 /CS0 cs 0 scn {paint}"
            ),
            true,
        );
        let before = plates(&input);
        assert_eq!(at(&before, "X", 35, 50), 0, "{name}: the input erases X");
        for mode in MODES {
            let edited = edit(&input, &convert_mode(mode)).unwrap();
            let warning = edited
                .applied
                .warnings
                .iter()
                .find(|w| w.code == "inks.convert_overprint_zero")
                .map(|w| w.text.clone())
                .unwrap_or_default();
            // A `d1` glyph — two paintings: the show (`Tj`) and the outline of the glyph.
            let count = if name == "glyph" {
                ": 2: vector 2,"
            } else {
                ": 1: vector 1,"
            };
            assert!(warning.contains(count), "{name} {mode:?}: {warning}");
            if mode == OverprintZero::Keep {
                let after = plates(&edited.bytes);
                assert_eq!(
                    at(&after, "Magenta", 35, 50),
                    at(&before, "X", 10, 50),
                    "{name}: keep"
                );
                assert_eq!(
                    plate(&after, "Cyan"),
                    plate(&before, "Cyan"),
                    "{name}: keep"
                );
            } else {
                if mode == OverprintZero::default() {
                    dump_trace(&format!("{name}_opm1"), &input, &edited.bytes, &["Magenta"]);
                }
                trace_relation(&input, &edited.bytes, &["Magenta"]);
            }
        }
    }
}

/// Overprint by a reference to a boolean (`/OP 30 0 R`, ISO 32000-2 §7.3.10: any object can be
/// indirect): a vector, a shading and an image X under `OP` by a reference to `true` — as under a
/// direct one: the Cyan of the background = the input with X, Magenta = the input through the
/// alternate, at all values of the parameter. By a reference to `false` there is no overprint: in
/// the input X knocks out Cyan, the output on all plates = the input through the alternate, there
/// is no overprint pass (no census). An object that is not read — an error of a broken input.
///
#[test]
fn indirect_overprint_flag() {
    let f4 = "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]";
    for (name, paint) in [
        ("vector", "/CS0 cs 0.5 scn 25 25 50 50 re f"),
        ("shading", "q 25 25 50 50 re W n /Sh sh Q"),
        ("image", "q 50 0 0 50 25 25 cm /Im Do Q"),
    ] {
        let input = |flag: &[u8]| {
            let page = Page::new(
                format!("0.6 0 0 0 k 0 0 100 100 re f /G1 gs {paint}").as_bytes(),
                "<</ColorSpace <</CS0 [/Separation /X /DeviceCMYK 5 0 R]>> \
                  /ExtGState <</G1 <</OP 30 0 R /op 30 0 R>>>> \
                  /Shading <</Sh <</ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 5 0 R] \
                  /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0.5] \
                  /C1 [0.5] /N 1>>>>>> /XObject <</Im 31 0 R>>>>",
            )
            .extra(" /MediaBox [0 0 100 100]");
            Doc::new(vec![page])
                .obj(5, &stream(f4, b"{0 exch 0 0}"))
                .obj(30, flag)
                .obj(
                    31,
                    &stream(
                        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                         /ColorSpace [/Separation /X /DeviceCMYK 5 0 R]",
                        &[128],
                    ),
                )
                .bytes()
        };
        for (flag, cyan, trace) in [
            (&b"true"[..], 153, &["Magenta"][..]),
            (b"false", 0, &["Cyan", "Magenta", "Yellow", "Black"]),
        ] {
            let input = input(flag);
            let what = format!("{name}, {}", String::from_utf8_lossy(flag));
            assert_eq!(cmyk100(&plates(&input), 50, 50)[0], cyan, "{what}: input");
            let planned = ifpdf_inks::plan(&open(&input), &convert()).unwrap();
            assert_eq!(planned.overprint_census().is_some(), cyan != 0, "{what}");
            for mode in MODES {
                let edited = edit(&input, &convert_mode(mode)).unwrap();
                trace_relation(&input, &edited.bytes, trace);
            }
        }
        assert_eq!(
            refused(&input(b"tr ue"), &convert()),
            "pdf.malformed",
            "{name}"
        );
    }
}

/// `/OPM` by a reference: the value is read — a reference to 1 does not switch on the overprint
/// pass (`/OPM 1` without `OP`), to 0 — it does (the census exists), as a direct value.
///
#[test]
fn indirect_overprint_mode() {
    let input = |opm: &str, value: &[u8]| {
        let page = Page::new(
            b"/G1 gs /CS0 cs 0.5 scn 25 25 50 50 re f",
            &format!("<</ColorSpace <</CS0 {X}>> /ExtGState <</G1 <</OPM {opm}>>>>>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page]).obj(30, value).bytes()
    };
    for (value, census) in [(&b"1"[..], false), (b"0", true)] {
        let census_of = |bytes: &[u8]| {
            ifpdf_inks::plan(&open(bytes), &convert())
                .unwrap()
                .overprint_census()
                .is_some()
        };
        let what = String::from_utf8_lossy(value);
        assert_eq!(census_of(&input(&what, b"null")), census, "direct {what}");
        assert_eq!(
            census_of(&input("30 0 R", value)),
            census,
            "by reference {what}"
        );
    }
}

/// An error of the trace survey is an error of the operation: X with an invalid tint transform
/// (`min`, ISO 32000-1 §7.10.5 — there is no such operator) in object 40, which the page does not
/// use, with overprint in the document — the same refusal with the same object as for a page that
/// paints with it (before, the survey silently skipped it, the traces came out incomplete).
///
#[test]
fn survey_error_is_operation_error() {
    let broken = "[/Separation /X /DeviceCMYK 41 0 R]";
    let doc = |space: &str| {
        let page = Page::new(
            b"/OP gs /CS0 cs 1 scn 10 10 30 30 re f",
            &format!("<</ColorSpace <</CS0 {space}>> {OP}>>"),
        )
        .extra(" /MediaBox [0 0 100 100]");
        Doc::new(vec![page])
            .obj(40, broken.as_bytes())
            .obj(
                41,
                &stream(
                    "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ min 0 0 0 }",
                ),
            )
            .bytes()
    };
    let used = doc("40 0 R");
    let orphan = doc(X);
    let code = refused(&used, &convert());
    assert_eq!(refused(&orphan, &convert()), code);
    let object = |bytes: &[u8]| {
        ifpdf_inks::plan(&open(bytes), &convert())
            .unwrap_err()
            .object
            .map(|id| id.num)
    };
    assert_eq!(object(&orphan), object(&used));
}

/// A `Do` place in a Type 3 glyph without its own `/Resources` (the font has none — the name is
/// looked up in the page resources, ISO 32000-2 §9.6.4) paints on p. 1 an image X at tint 0
/// (`/Decode [0 0]`: any sample — 0), on p. 2 — DeviceCMYK K 100 %; `sh` in a glyph form — the same
/// with a shading. Under overprint the image X paints nothing, but the place must not be removed:
/// on p. 2 it paints something else. The output — the refusal `inks.convert_context` or Cyan,
/// Magenta, Yellow, Black of both pages = the input with X.
///
#[test]
fn removal_site_draws_other_object() {
    let cases: [(&str, &str, &[u8], &[u8]); 2] = [
        (
            "XObject",
            "q 100 0 0 100 0 0 cm /Im0 Do Q",
            b"<</Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 \
             /Decode [0 0] /ColorSpace [/Separation /X /DeviceCMYK 20 0 R] /Length 1>>\nstream\n\x00\nendstream",
            b"<</Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace /DeviceCMYK /Length 4>>\nstream\n\x00\x00\x00\xff\nendstream",
        ),
        (
            "Shading",
            "/Im0 sh",
            b"<</ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 20 0 R] \
             /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0] \
             /N 1>>>>",
            b"<</ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Function \
             <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [0 0 0 1] /N 1>>>>",
        ),
    ];
    for (category, call, first, second) in cases {
        let page = |object: u32| {
            Page::new(
                b"0.6 0 0 0 k 0 0 100 100 re f /G gs BT /T 1 Tf 0 0 Td (a) Tj ET",
                &format!(
                    "<</ExtGState <</G <</OP true /op true>>>> /Font <</T 50 0 R>> \
                     /{category} <</Im0 {object} 0 R>>>>"
                ),
            )
            .extra(" /MediaBox [0 0 100 100]")
        };
        let input = Doc::new(vec![page(10), page(11)])
            .obj(
                50,
                b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] \
                  /FontMatrix [1 0 0 1 0 0] /CharProcs <</a 51 0 R>> \
                  /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
                  /LastChar 97 /Widths [100]>>",
            )
            .obj(51, &stream("", format!("100 0 d0 {call}").as_bytes()))
            .obj(
                20,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>",
            )
            .obj(10, first)
            .obj(11, second)
            .bytes();
        let with_x = plates(&input);
        assert_eq!(
            cmyk100(&with_x, 50, 50),
            [153, 0, 0, 0],
            "{category}: input"
        );
        assert_eq!(
            cmyk100(&with_x[1..], 50, 50),
            [0, 0, 0, 255],
            "{category}: input"
        );
        for mode in MODES {
            match edit(&input, &convert_mode(mode)) {
                Ok(edited) => {
                    let out = plates(&edited.bytes);
                    for page in 0..2 {
                        for name in ["Cyan", "Magenta", "Yellow", "Black"] {
                            let (a, b) = (plate(&out[page..], name), plate(&with_x[page..], name));
                            let worst = a.iter().zip(b).map(|(p, q)| p.abs_diff(*q)).max();
                            assert!(
                                worst <= Some(1),
                                "{category}, {mode:?}, page {}, {name}: {worst:?}",
                                page + 1
                            );
                        }
                    }
                }
                Err(error) => assert_eq!(error.code, "inks.convert_context", "{category}"),
            }
        }
    }
}

/// The default `convert.overprint_zero` — `keep` (a zero tint under overprint paints nothing; the
/// ground — the product journal): a ticket without the field is read as `keep`, and an edit
/// without the field gives the same bytes as with `keep`, not with `erase_vector` (on this input
/// they differ).
#[test]
fn overprint_zero_default_keep() {
    let parsed: Ticket = serde_json::from_str(r#"{"convert": {"inks": ["X"]}}"#).expect("ticket");
    assert_eq!(
        parsed.convert.map(|c| c.overprint_zero),
        Some(OverprintZero::Keep)
    );
    let input = zero_tint(ZERO_TINT, "1 0.5 0 0");
    let bytes = |ticket: &Ticket| edit(&input, ticket).unwrap().bytes;
    let plain = bytes(&convert());
    assert_eq!(plain, bytes(&convert_mode(OverprintZero::Keep)));
    assert_ne!(plain, bytes(&convert_mode(OverprintZero::EraseVector)));
}

/// The clamp of the output profile's `/Range` under overprint: an ink of magenta alone, and a
/// channel that only the clamp paints, is in the trace. Its twin has DeviceCMYK as the alternate
/// and the clamp as the `/Range` of the tint function. Yellow as that channel tells the pairs of
/// the trace's channels from the first pairs of the `/Range`.
#[test]
fn clamp_of_the_output_profile_in_the_trace() {
    let gs = format!("{OPM1} /XObject <</Im 30 0 R /Fm 31 0 R>> /Shading <</Sh 32 0 R>>");
    for range in ["[.3 1 0 1 0 1 0 1]", "[0 1 0 1 .3 1 0 1]"] {
        let input = |alternate: &str, tint: &str| {
            let x = format!(
                "[/Separation /X {alternate} <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [0 .6 0 0] /N 1 {tint}>>]"
            );
            let image = stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace 21 0 R",
                &[64, 255],
            );
            let form = stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                b".5 scn 40 0 30 30 re f",
            );
            let shading = b"<</ShadingType 2 /ColorSpace 21 0 R /Coords [0 0 100 0] /Function \
                <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>";
            let profile = stream(
                &format!("/N 4 /Range {range}"),
                ifpdf_color::builtin_cmyk_profile(),
            );
            let page = Page::new(
                b"0 0 0 .5 k 0 0 100 100 re f /OP gs /X cs 1 scn 0 0 30 30 re f /Fm Do \
                  q 100 0 0 20 0 40 cm /Im Do Q q 0 70 100 30 re W n /Sh sh Q",
                &format!("<</ColorSpace <</X 21 0 R>> {gs}>>"),
            )
            .extra(" /MediaBox [0 0 100 100]");
            Doc::new(vec![page])
                .obj(21, x.as_bytes())
                .obj(30, &image)
                .obj(31, &form)
                .obj(32, shading)
                .obj(41, &profile)
                .bytes()
        };
        let converted = |input: Vec<u8>| plates(&edit(&input, &convert()).unwrap().bytes);
        let got = converted(input("[/ICCBased 41 0 R]", ""));
        let twin = converted(input("/DeviceCMYK", &format!("/Range {range}")));
        for ((name, got), (_, twin)) in got[0].iter().zip(&twin[0]) {
            let worst = got.iter().zip(twin).map(|(a, b)| a.abs_diff(*b)).max();
            assert_eq!(worst, Some(0), "{name}, /Range {range}");
        }
        let black = [15, 55].map(|x| at(&got, "Black", x, 15));
        assert!(black.iter().all(|k| matches!(k, 127 | 128)), "{black:?}");
    }
}

/// A 100 × 100 page of the backdrop `back` with `body`, X as `x`, the image or the shading `object`
/// (30) and overprint in the state `/OP`.
fn backed(back: &str, body: &str, x: &str, object: &[u8]) -> Vec<u8> {
    let page = Page::new(
        format!("{back} k 0 0 100 100 re f {body}").as_bytes(),
        &format!("<</ColorSpace <</X {x}>> {OP} /XObject <</Im 30 0 R>> /Shading <</Sh 30 0 R>>>>"),
    )
    .extra(" /MediaBox [0 0 100 100]");
    Doc::new(vec![page]).obj(30, object).bytes()
}

/// An ink over an alternate other than DeviceCMYK leaves the process inks its colour does not have,
/// under overprint without `/OPM`, in each writer that asks for the trace: the plate of the
/// backdrop is that of the page without the object, the plate of the colour that of the page
/// without overprint. The colour conversion gives a yellow of Lab a Black of less than a level,
/// which is no ink.
#[test]
fn colour_step_under_overprint_keeps_the_backdrop() {
    let gray =
        "[/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [.3] /N 1>>]";
    let lab = "[/Separation /X [/Lab <</WhitePoint [0.9642 1 0.8249]>>] \
               <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [80 10 70] /N 1>>]";
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {gray}"
        ),
        &[128, 255],
    );
    let shading = format!(
        "<</ShadingType 2 /ColorSpace {gray} /Coords [0 0 100 0] \
         /Function <</FunctionType 2 /Domain [0 1] /C0 [.5] /C1 [1] /N 1>>>>"
    );
    let fill = "/X cs 1 scn 10 10 60 60 re f";
    let (magenta, black) = ("0 1 0 0", "0 0 0 1");
    for (row, back, body, x, object, [kept, painted]) in [
        (
            "fill",
            magenta,
            fill,
            gray,
            &b"null"[..],
            ["Magenta", "Black"],
        ),
        (
            "image",
            magenta,
            "q 60 0 0 60 10 10 cm /Im Do Q",
            gray,
            &image,
            ["Magenta", "Black"],
        ),
        (
            "shading",
            magenta,
            "10 10 60 60 re W n /Sh sh",
            gray,
            shading.as_bytes(),
            ["Magenta", "Black"],
        ),
        ("noise", black, fill, lab, b"null", ["Black", "Yellow"]),
    ] {
        let input = backed(back, &format!("/OP gs {body}"), x, object);
        let edited = edit(&input, &convert()).unwrap();
        let got = plates(&edited.bytes);
        let without = plates(&backed(back, "", x, object));
        assert_eq!(plate(&got, kept), plate(&without, kept), "{row}: {kept}");
        let solid = plates_device(&backed(back, body, x, object), &["X"]);
        let pairs = plate(&got, painted).iter().zip(plate(&solid, painted));
        let worst = pairs.map(|(a, b)| a.abs_diff(*b)).max();
        let most = if row == "shading" { 5 } else { 1 };
        assert!(worst.is_some_and(|worst| worst <= most), "{row}: {worst:?}");
        assert!(at(&got, painted, 60, 40) > 100, "{row}");
        assert!(!codes(&edited.applied).contains(&"inks.convert_not_cmyk"));
    }
}

/// A page that the colour step refuses: the file converts at the second attempt.
fn refused_by_the_colour_step() -> Vec<u8> {
    let gray =
        "[/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [.3] /N 1>>]";
    let body = "/OP gs /X cs 1 scn 80 80 9 9 re f \
                q 60 0 0 60 10 10 cm BI /W 2 /H 1 /BPC 1 /CS /X ID \x40 EI Q";
    backed("0 1 0 0", body, gray, b"null")
}

/// As DeviceCMYK an inline image over DeviceGray would need the DeviceN of its trace under
/// overprint, which `BI` cannot hold. Where the colour step ends in a refusal the conversion is the
/// one without it: the image and the fill beside it stay in gray.
#[test]
fn refusal_of_the_colour_step_converts_without_it() {
    let input = refused_by_the_colour_step();
    let edited = edit(&input, &convert()).unwrap();
    assert_eq!(codes(&edited.applied), ["inks.convert_not_cmyk"]);
    let page = String::from_utf8_lossy(&raws(&edited.bytes)[&3]).into_owned();
    assert!(
        page.contains("/DeviceGray") && !page.contains("/DeviceCMYK"),
        "{page}"
    );
    let content = String::from_utf8_lossy(&raws(&edited.bytes)[&4]).into_owned();
    assert!(content.contains("/CS [/I /G 1"), "{content}");
    let (got, want) = (plates(&edited.bytes), plates_device(&input, &["X"]));
    for (name, samples) in &got[0] {
        let pairs = samples.iter().zip(plate(&want, name));
        let worst = pairs.map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst.is_some_and(|worst| worst <= 1), "{name}: {worst:?}");
    }
}

/// A sink that asks for nothing.
struct Nothing;
impl ifpdf_content::Sink for Nothing {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
}

/// Both attempts of a conversion share one count of `Limits::page_work`. The first runs the page in
/// the overprint pass and in the pass of places and is refused after them, the second has no image
/// in CMYK and runs it in the overprint pass alone: three runs.
#[test]
fn both_attempts_share_the_count_of_page_work() {
    let doc = open(&refused_by_the_colour_step());
    let interpreter =
        ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default()).expect("new");
    let page = doc.page(1).expect("page").expect("page");
    let (run, spent) = interpreter.value.run_measured(&page, &mut Nothing);
    run.expect("the page runs");
    let with = |work: u64| {
        let mut limits = ifpdf_inks::Limits::default();
        limits.page_work.work = work;
        ifpdf_inks::plan_with(&doc, &convert(), &limits)
    };
    assert!(
        with(3 * spent.work).is_ok(),
        "{:?}",
        with(3 * spent.work).err()
    );
    let error = with(3 * spent.work - 1).expect_err("a limit");
    assert_eq!(error.code, "pdf.limit", "{}", error.text);
}
