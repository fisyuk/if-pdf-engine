//! Replacing a spot ink with process, vector (V1–V4, V9, V11). The relation — the output on an
//! ordinary device = the input on a device without the ink (`unavailable`, R10); under `OP` + `OPM
//! 1` — a twin with `k` (overprint is kept).
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{
    Compose, Convert, Destination, Filter, Limits, OverprintZero, Ticket, plan_composed,
};
use support::*;

const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]";
const Y: &str = "[/Separation /Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.3 0.9 0] /N 1>>]";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";

fn page(body: &str, resources: &str) -> Page {
    Page::new(format!("{BACK}{body}").as_bytes(), resources).extra(" /MediaBox [0 0 100 100]")
}

fn b1(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}/X cs 0.5 scn 10 10 30 30 re f /X CS 1 SCN 4 w 60 15 m 90 15 l S /X cs 60 60 30 30 re f \
             BT /F 12 Tf 0 Tr 5 80 Td (a) Tj 1 Tr (b) Tj 2 Tr (c) Tj ET"
        ),
        &format!(
            "<</ColorSpace <</X {X}>> {GS} /Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>"
        ),
    )
}

fn b1_twin(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}0.4 0 0.2 0.1 k 10 10 30 30 re f 0.8 0 0.4 0.2 K 4 w 60 15 m 90 15 l S 0.8 0 0.4 0.2 k 60 60 30 30 re f \
             BT /F 12 Tf 0 Tr 5 80 Td (a) Tj 1 Tr (b) Tj 2 Tr (c) Tj ET"
        ),
        &format!("<<{GS} /Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>"),
    )
}

fn b3() -> Page {
    page(
        "/D cs 0.5 0.7 scn 10 10 30 30 re f /C cs 0.6 0.3 scn 60 60 30 30 re f",
        "<</ColorSpace <</D [/DeviceN [/X /Y] /DeviceCMYK 100 0 R] \
         /C [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R]>>>>",
    )
}

fn b4(other: bool) -> Page {
    let p = if other {
        "/P cs 0.5 0.7 scn 65 5 25 25 re f "
    } else {
        ""
    };
    let q = if other {
        format!(
            "/P [/DeviceN [/X /Y] /DeviceCMYK 100 0 R <</Subtype /NChannel /Colorants <</X {X} /Y {Y}>>>>]"
        )
    } else {
        String::new()
    };
    page(
        &format!("/N cs 0.5 0.3 scn 5 5 25 25 re f /M cs 0.5 0.3 scn 35 5 25 25 re f {p}"),
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {X}>>>>] \
             /M [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R <</Subtype /NChannel>>] {q}>> {GS}>>"
        ),
    )
}

fn doc(pages: Vec<Page>) -> Vec<u8> {
    Doc::new(pages)
        .obj(
            100,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul exch 0.2 mul 3 -1 roll dup 0.3 mul exch 0.9 mul 3 -1 roll }",
            ),
        )
        .obj(
            101,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul 3 -1 roll add 1 2 copy gt { exch } if pop exch 0 exch dup 0.4 mul exch 0.2 mul }",
            ),
        )
        .bytes()
}

fn convert(inks: &[&str]) -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: inks.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }),
    }
}

fn ink_names(bytes: &[u8]) -> Vec<String> {
    let doc = open(bytes);
    ifpdf_info::inks_with(&doc, &ifpdf_info::Limits::default(), None)
        .unwrap()
        .inks
        .into_iter()
        .map(|ink| ink.name)
        .collect()
}

/// Dump for comparison with gs: `S143_DUMP=<directory>` — files
/// `c_<case>_<in|out|twin>.pdf`.
fn dump(name: &str, files: &[(&str, &[u8])]) {
    let Ok(dir) = std::env::var("S143_DUMP") else {
        return;
    };
    for (kind, bytes) in files {
        let path = std::path::Path::new(&dir).join(format!("c_{name}_{kind}.pdf"));
        std::fs::write(path, bytes).expect("entry");
    }
}

/// V1 without overprint: output = input on a device without X — byte for byte (vector), the initial
/// colour after `cs` — tint 1; X is not in the output.
#[test]
fn b1_equals_unavailable() {
    let input = doc(vec![b1(false)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b1", &[("in", &input), ("out", &edited.bytes)]);
    let twin = doc(vec![b1_twin(false)]);
    dump(
        "b1t",
        &[("in", &input), ("out", &edited.bytes), ("twin", &twin)],
    );
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    assert!(
        codes(&edited.applied).is_empty(),
        "{:?}",
        edited.applied.warnings
    );
}

/// V1 under `OP` + `OPM 1` (answer (B)): process zeros are not touched — output = the twin with
/// `k`.
#[test]
fn b1_overprint_keeps_zeros() {
    let input = doc(vec![b1(true)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let twin = doc(vec![b1_twin(true)]);
    dump(
        "b1op",
        &[("in", &input), ("out", &edited.bytes), ("twin", &twin)],
    );
    assert_eq!(plates(&edited.bytes), plates(&twin));
}

/// The pass that looks for the state of the paints ends at a limit of the interpreter, where the
/// conversion needs no pass. The definition then stays in Lab, with the warning.
#[test]
fn past_a_limit_of_the_interpreter() {
    let marks = ifpdf_content::Limits::default().marks + 1;
    let body = format!("/X cs 1 scn 10 10 30 30 re f {}", "/P BMC ".repeat(marks));
    let lab = "[/Separation /X [/Lab <</WhitePoint [0.9642 1 0.8249]>>] \
               <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 40] /N 1>>]";
    let input = doc(vec![page(&body, &format!("<</ColorSpace <</X {lab}>>>>"))]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert_eq!(codes(&edited.applied), ["inks.convert_not_cmyk"]);
    assert!(find(&edited.bytes, b"Separation", &[]).hits == 0);
    assert!(find(&edited.bytes, b"Lab", &[]).hits > 0);
}

/// V3: DeviceN `[/X /Y]` — as a whole, `inks.convert_devicen` names Y.
#[test]
fn b3_devicen_whole() {
    let input = doc(vec![b3()]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b3", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X", "Y"]));
    let warning = edited
        .applied
        .warnings
        .iter()
        .find(|w| w.code == "inks.convert_devicen")
        .expect("convert_devicen");
    assert!(warning.text.contains('Y'), "{}", warning.text);
}

/// NChannel `[/X /Cyan]` under `OP` + `OPM 1` and the twin: X 1 → (0.8 0 0.4 0.2), Cyan 0.2 → C = 1
/// − 0.8·0.8 = 0.84 (R9); Magenta of the background is not touched (answer (B)).
fn b4_op(twin: bool) -> Page {
    let body = if twin {
        "/OP gs 0.84 0 0.4 0.2 k 5 60 25 25 re f"
    } else {
        "/OP gs /N cs 1 0.2 scn 5 60 25 25 re f"
    };
    page(
        body,
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {X}>>>>]>> {GS}>>"
        ),
    )
}

/// V4: NChannel `[/X /Cyan]` — by components (R9), without a record of X — as a whole
/// (`inks.convert_nchannel`); under overprint — a twin with `k`; with another spot ink —
/// `inks.convert_unsupported`, the document is as before.
#[test]
fn b4_nchannel() {
    let input = doc(vec![b4(false)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b4", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    assert!(codes(&edited.applied).contains(&"inks.convert_nchannel"));
    let input = doc(vec![b4_op(false)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates(&doc(vec![b4_op(true)])));
    let input = doc(vec![b4(true)]);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
}

/// A form without `cs`, a colour from the caller (R12, V9): one caller with X — rewritten by the
/// interpreter; two with different spaces — `inks.convert_context`.
#[test]
fn b9_inherited_color() {
    let form = |number: u32| {
        (
            number,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                b"0.5 scn 20 20 20 20 re f",
            ),
        )
    };
    let one = Doc::new(vec![page(
        "/X cs /F Do",
        &format!("<</ColorSpace <</X {X}>> /XObject <</F 30 0 R>>>>"),
    )])
    .obj(form(30).0, &form(30).1)
    .bytes();
    let edited = edit(&one, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&one, &["X"]));
    let two = Doc::new(vec![page(
        "q /X cs /F Do Q q /G cs /F Do Q",
        &format!("<</ColorSpace <</X {X} /G /DeviceGray>> /XObject <</F 30 0 R>>>>"),
    )])
    .obj(form(30).0, &form(30).1)
    .bytes();
    assert_eq!(refused(&two, &convert(&["X"])), "inks.convert_context");
}

/// A form that inherits X over the output profile with a `/Range`: the profile is read once, not
/// for each `scn` from the budget of the document; and for a caller's scope of DeviceCMYK
/// alternates it is not DeviceCMYK, so the space and the form both stay.
#[test]
fn inherited_color_over_the_output_profile() {
    let mut body = String::new();
    for k in 0..300 {
        let (x, y) = (k % 20 * 5, k / 20 * 5);
        body += &format!("{} scn {x} {y} 5 5 re f ", f64::from(k) / 299.0);
    }
    let x = X.replace("/DeviceCMYK", "[/ICCBased 41 0 R]");
    let input = Doc::new(vec![page(
        "/X cs /F Do",
        &format!("<</ColorSpace <</X {x}>> /XObject <</F 30 0 R>>>>"),
    )])
    .obj(
        30,
        &stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
            body.as_bytes(),
        ),
    )
    .obj(
        41,
        &stream(
            "/N 4 /Range [0 .5 0 .5 0 .5 0 .5] /Filter /FlateDecode",
            &ifpdf_cos::testing::zlib(ifpdf_color::builtin_cmyk_profile()),
        ),
    )
    .bytes();
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let samples = |plates: Vec<Vec<(String, Vec<u8>)>>| {
        let planes = plates.concat().into_iter();
        planes.flat_map(|plane| plane.1).collect::<Vec<_>>()
    };
    let got = samples(plates(&edited.bytes));
    let want = samples(plates_device(&input, &["X"]));
    assert_eq!(got.len(), want.len());
    assert!(got.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 1));

    let doc = open(&input);
    let edits = |alternate: Option<ifpdf_model::Name>| {
        let compose = Compose {
            scope: Filter::new(true, true, alternate),
            ..Default::default()
        };
        let plan = plan_composed(
            &doc,
            &convert(&["X"]),
            &Limits::default(),
            Destination::Render,
            compose,
        )
        .expect("plan");
        (plan.replaced().len(), plan.stream_edits().count())
    };
    assert!(edits(None) > (1, 299), "the form is converted");
    assert_eq!(edits(Some(ifpdf_model::Name::new("DeviceCMYK"))), (0, 0));
}

/// Bomb: 10⁵ different `scn` with an expensive replacement function — the work estimate
/// (`Function::cost`: type 4 operators, including in a non-executed branch) is debited from one
/// `function_ops` budget of the edit; beyond it — `pdf.limit`, the document as before, in bounded
/// time (cheap computations are executed).
#[test]
fn bomb_function_work_is_limited() {
    let mut body = String::from("/X cs");
    for i in 0..100_000u32 {
        body.push_str(&format!(" {} scn", f64::from(i) / 100_000.0));
    }
    let mut program = String::from("{ 0 1 eq {");
    for _ in 0..200_000 {
        program.push_str(" 1 pop");
    }
    program.push_str(" } if dup dup dup }");
    let input = Doc::new(vec![page(
        &body,
        "<</ColorSpace <</X [/Separation /X /DeviceCMYK 100 0 R]>>>>",
    )])
    .obj(
        100,
        &stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            program.as_bytes(),
        ),
    )
    .bytes();
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The plan and the edit run on the calling
    // thread.
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, code) = cpu_time::spent(|| refused(&input, &convert(&["X"])));
        last = Some(code);
        spent
    });
    let code = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(code, "pdf.limit");
    assert!(elapsed.as_secs() < 60, "{elapsed:?}");
}

type Plates = Vec<Vec<(String, Vec<u8>)>>;

/// Plates are equal within a tolerance of `tol` levels (class '±1' of R13: table quantization).
fn assert_close(got: &Plates, want: &Plates, tol: u8) {
    assert_eq!(got.len(), want.len(), "page count");
    for (page, (a, b)) in got.iter().zip(want).enumerate() {
        let names = |p: &Vec<(String, Vec<u8>)>| p.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        assert_eq!(names(a), names(b), "plates of page {}", page + 1);
        for ((name, x), (_, y)) in a.iter().zip(b) {
            let worst = x
                .iter()
                .zip(y)
                .map(|(p, q)| p.abs_diff(*q))
                .max()
                .unwrap_or(0);
            assert!(worst <= tol, "page {} {name}: difference {worst}", page + 1);
        }
    }
}

/// Output = input on a device without X byte for byte, X is not in `inks`.
fn same_as_unavailable(name: &str, input: &[u8]) -> Vec<u8> {
    let edited = edit(input, &convert(&["X"])).unwrap();
    dump(name, &[("in", input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(input, &["X"]));
    assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    edited.bytes
}

/// An inline image 2 × 2 (`/AHx`): `/CS` and the other keys of the `BI` dictionary.
fn inline(cs: &str, extra: &str, data: &str) -> String {
    format!("q 40 0 0 40 30 30 cm BI /W 2 /H 2 /CS {cs} {extra} /F /AHx ID {data}> EI Q")
}

/// V6: `/CS` — resource X with the alternate DeviceCMYK → Indexed in `BI` (`/D` folded), ±1; a
/// resource Indexed over X → `BI` without an edit; the alternate Lab, where it stays (painted under
/// two intents), and a DeviceN resource — refusal.
#[test]
fn b6_inline_images() {
    let lab = "[/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089]>>] \
               <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 -30] /N 1>>]";
    let res = format!(
        "<</ColorSpace <</S {X} /I [/Indexed {X} 1 <00FF>] /L {lab} \
         /D [/DeviceN [/X /Y] /DeviceCMYK 100 0 R]>>>>"
    );
    for (k, body) in [
        inline("/S", "/BPC 8", "0040A0FF"),
        inline("/S", "/BPC 1 /D [1 0]", "40C0"),
        inline("/S", "/BPC 4 /Decode [0.2 0.9]", "1F00E700"),
    ]
    .iter()
    .enumerate()
    {
        let input = doc(vec![page(body, &res)]);
        let edited = edit(&input, &convert(&["X"])).unwrap();
        dump(
            &format!("b6_{k}"),
            &[("in", &input), ("out", &edited.bytes)],
        );
        assert_close(&plates(&edited.bytes), &plates_device(&input, &["X"]), 1);
        assert!(!ink_names(&edited.bytes).contains(&"X".to_string()));
    }
    let input = doc(vec![page(&inline("/I", "/BPC 8", "0001FF00"), &res)]);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    dump("b6_i", &[("in", &input), ("out", &edited.bytes)]);
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X"]));
    for (cs, extra, data) in [
        ("/L", "/BPC 8", "0040A0FF"),
        ("/D", "/BPC 8", "0040A0FF0040A0FF"),
    ] {
        let body = inline(cs, extra, data);
        let input = doc(vec![page(&format!("{body} /Perceptual ri {body}"), &res)]);
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_unsupported",
            "{cs}"
        );
    }
}

/// S2 (R12): a form with direct `/Resources /ColorSpace` with X — the form entry `/DeviceCMYK`, the
/// stream operands converted (a dictionary edited in the transaction is not overwritten by the
/// stream write).
#[test]
fn c2_form_with_direct_resources() {
    let input = Doc::new(vec![page("/F Do", "<</XObject <</F 30 0 R>>>>")])
        .obj(
            30,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Resources <</ColorSpace <</CS0 {X}>>>>"
                ),
                b"/CS0 cs 0.5 scn 20 20 40 40 re f",
            ),
        )
        .bytes();
    let output = same_as_unavailable("c2", &input);
    let doc = open(&output);
    let page = doc.page(1).unwrap().unwrap();
    let form = page
        .resources()
        .category(ifpdf_model::Category::XObject)
        .unwrap()
        .value
        .unwrap()
        .lookup(b"F")
        .unwrap()
        .value
        .unwrap();
    let dict = form.dict().unwrap();
    let Some(ifpdf_model::Object::Dict(resources)) = dict.get(b"Resources") else {
        panic!("/Resources");
    };
    let Some(ifpdf_model::Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("/ColorSpace");
    };
    assert_eq!(
        spaces.get(b"CS0"),
        Some(&ifpdf_model::Object::Name(ifpdf_model::Name::new(
            "DeviceCMYK"
        )))
    );
}

/// V8: an uncoloured pattern with base X (after `cs` Pattern the initial colour is not inserted,
/// `scn` with the pattern name is converted) and a coloured one with X inside the cell.
#[test]
fn b8_patterns() {
    let cell = |paint: u8, body: &[u8], res: &str| {
        stream(
            &format!(
                "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] \
                 /XStep 10 /YStep 10 /Resources {res}"
            ),
            body,
        )
    };
    let uncolored = Doc::new(vec![page(
        "/P cs 0.5 /T scn 10 10 80 80 re f",
        &format!("<</ColorSpace <</P [/Pattern {X}]>> /Pattern <</T 30 0 R>>>>"),
    )])
    .obj(30, &cell(2, b"0 0 5 5 re f", "<<>>"))
    .bytes();
    same_as_unavailable("b8u", &uncolored);
    let colored = Doc::new(vec![page(
        "/Pattern cs /T scn 10 10 80 80 re f",
        "<</Pattern <</T 30 0 R>>>>",
    )])
    .obj(
        30,
        &cell(
            1,
            b"/CS0 cs 0.7 scn 0 0 5 5 re f",
            &format!("<</ColorSpace <</CS0 {X}>>>>"),
        ),
    )
    .bytes();
    same_as_unavailable("b8c", &colored);
}

/// V10: hidden content (`/OC` off) and a non-printing annotation with X — converted by the same
/// pass: X is neither in `inks` nor in the output objects.
#[test]
fn b10_hidden_and_annotation() {
    let page = Page::new(
        format!("{BACK}/OC /oc1 BDC /CS0 cs 1 scn 10 10 20 20 re f EMC").as_bytes(),
        &format!("<</ColorSpace <</CS0 {X}>> /Properties <</oc1 30 0 R>>>>"),
    )
    .extra(
        " /MediaBox [0 0 100 100] /Annots [<</Type /Annot /Subtype /Square /Rect [50 50 90 90] \
         /F 0 /AP <</N 31 0 R>>>>]",
    );
    let input = Doc::new(vec![page])
        .catalog(" /OCProperties <</OCGs [30 0 R] /D <</OFF [30 0 R]>>>>")
        .obj(30, b"<</Type /OCG /Name (hidden)>>")
        .obj(
            31,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 40 40] \
                     /Resources <</ColorSpace <</CS0 {X}>>>>"
                ),
                b"/CS0 cs 0.5 scn 0 0 40 40 re f",
            ),
        )
        .bytes();
    assert!(find(&input, b"X", &[]).hits > 0);
    let output = same_as_unavailable("b10", &input);
    assert_eq!(find(&output, b"X", &[]).hits, 0, "X in the output objects");
}

/// V12: X in an isolated transparency group (CMYK and RGB) under `ca 0.5` — output = reference.
#[test]
fn b12_transparency_groups() {
    let group = |cs: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Group <</S /Transparency /I true /CS /{cs}>> \
                 /Resources <</ColorSpace <</CS0 {X}>>>>"
            ),
            b"/CS0 cs 1 scn 10 10 50 50 re f 0.4 scn 30 30 50 50 re f",
        )
    };
    for cs in ["DeviceCMYK", "DeviceRGB"] {
        let input = Doc::new(vec![page(
            "/H gs /F Do",
            "<</ExtGState <</H <</ca 0.5>>>> /XObject <</F 30 0 R>>>>",
        )])
        .obj(30, &group(cs))
        .bytes();
        same_as_unavailable(&format!("b12_{cs}"), &input);
    }
}

/// V13: X inside a luminosity soft mask group — the output colour = the reference.
#[test]
fn b13_luminosity_mask() {
    let input = Doc::new(vec![page(
        "/M gs 0 0 1 0 k 0 0 100 100 re f",
        "<</ExtGState <</M <</SMask <</S /Luminosity /G 30 0 R>>>>>>>>",
    )])
    .obj(
        30,
        &stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Group <</S /Transparency /CS /DeviceCMYK>> \
                 /Resources <</ColorSpace <</CS0 {X}>>>>"
            ),
            b"/CS0 cs 0.6 scn 10 10 60 60 re f",
        ),
    )
    .bytes();
    same_as_unavailable("b13", &input);
}

/// V14: `/DefaultCMYK` with X — refusal, the document as before.
#[test]
fn b14_default_space() {
    let input = doc(vec![page(
        "0.5 0 0 0 k 10 10 30 30 re f",
        "<</ColorSpace <</DefaultCMYK [/DeviceN [/X /Cyan /Magenta /Yellow] /DeviceCMYK 101 0 R]>>>>",
    )]);
    assert_eq!(
        refused(&input, &convert(&["X"])),
        "inks.convert_unsupported"
    );
}

/// Two forms with a colour from the caller, X and Y — the value cache by the stable conversion
/// number, not by the address of a temporary: the colour of one form does not get into the other.
///
#[test]
fn ra1_cache_by_stable_key() {
    let form = |number: u32| {
        (
            number,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                b"0.5 scn 20 20 20 20 re f",
            ),
        )
    };
    let input = Doc::new(vec![page(
        "q /X cs /F1 Do Q q 1 0 0 1 40 40 cm /Y cs /F2 Do Q",
        &format!("<</ColorSpace <</X {X} /Y {Y}>> /XObject <</F1 30 0 R /F2 31 0 R>>>>"),
    )])
    .obj(form(30).0, &form(30).1)
    .obj(form(31).0, &form(31).1)
    .bytes();
    let edited = edit(&input, &convert(&["X", "Y"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&input, &["X", "Y"]));
}

/// `BI` in a form and in a Type 3 glyph without `/Resources`, the `/CS` name — from the caller's
/// resources. A convertible space at the caller — `inks.convert_context` (`BI` data by an
/// inherited name is not converted, the caller's record must not be converted without it); an
/// unconvertible one — the conversion of the rest goes on, output = the reference.
///
#[test]
fn ra2_inline_name_from_caller() {
    let bi = "q 40 0 0 40 30 30 cm BI /W 2 /H 2 /CS /CS0 /BPC 8 /F /AHx ID 00FF80C0> EI Q";
    let form = |cs0: &str| {
        Doc::new(vec![page(
            "/X cs 1 scn 0 0 10 10 re f /F Do",
            &format!("<</ColorSpace <</X {X} /CS0 {cs0}>> /XObject <</F 30 0 R>>>>"),
        )])
        .obj(
            30,
            &stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                bi.as_bytes(),
            ),
        )
        .bytes()
    };
    assert_eq!(refused(&form(X), &convert(&["X"])), "inks.convert_context");
    same_as_unavailable("ra2_gray", &form("/DeviceGray"));
}

/// A-S2, the same in a Type 3 glyph without `/Resources`.
#[test]
fn ra2_glyph_inline_name_from_caller() {
    let glyph = Doc::new(vec![page(
        "BT /T3 50 Tf 10 10 Td (a) Tj ET",
        &format!("<</ColorSpace <</CS0 {X}>> /Font <</T3 125 0 R>>>>"),
    )])
    .obj(
        125,
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
          /CharProcs <</a 126 0 R>> /Encoding <</Type /Encoding /Differences [97 /a]>> \
          /FirstChar 97 /LastChar 97 /Widths [10]>>",
    )
    .obj(
        126,
        &stream(
            "",
            b"10 0 0 0 10 10 d1 q 10 0 0 10 0 0 cm BI /W 2 /H 2 /CS /CS0 /BPC 8 /F /AHx ID 00FF80C0> EI Q",
        ),
    )
    .bytes();
    assert_eq!(refused(&glyph, &convert(&["X"])), "inks.convert_context");
}

const Z: &str = "[/Separation /Z /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]";

/// The shared part of `/Contents` of two pages, `/CS0` — X on one and Z on the other: a place that
/// one page edits and the other does not — `inks.convert_context` (R12); edited differently — also;
/// with one X at both — conversion, output = the reference.
///
#[test]
fn ra3_shared_contents_edit_and_keep() {
    let shared = |cs0: &str| {
        let p1 = page(
            "/CS0 cs 0.5 scn 10 10 30 30 re f",
            &format!("<</ColorSpace <</CS0 {X}>>>>"),
        );
        Doc::new(vec![p1.clone(), p1])
            .obj(
                5,
                format!(
                    "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
                     /Resources <</ColorSpace <</CS0 {cs0}>>>> /Contents 4 0 R>>"
                )
                .as_bytes(),
            )
            .bytes()
    };
    assert_eq!(
        refused(&shared(Z), &convert(&["X"])),
        "inks.convert_context"
    );
    // Both pages edit the place, but differently (X and Y) — also a conflict.
    assert_eq!(
        refused(&shared(Y), &convert(&["X", "Y"])),
        "inks.convert_context"
    );
    same_as_unavailable("ra3_same", &shared(X));
}

/// `g`, `rg`, `k` set a Device* space — the next `sc` is not X (no edit); `Q` returns the space
/// from before `q` — `sc` after `q /X cs Q` is not X either. Output = the reference `unavailable`.
///
#[test]
fn space_reset_by_device_and_q() {
    let res = format!("<</ColorSpace <</X {X}>>>>");
    for body in [
        "/X cs 0.5 scn 10 10 20 20 re f 0.5 g 0.3 sc 40 10 20 20 re f",
        "/X cs 0.5 scn 10 10 20 20 re f 0 0 1 rg 0.2 0.4 0.6 sc 40 10 20 20 re f",
        "/X cs 0.5 scn 10 10 20 20 re f 0 0 0 1 k 0.3 0.2 0.1 0 sc 40 10 20 20 re f",
        "/X CS 0.5 SCN 4 w 5 5 m 90 5 l S 0.5 G 0.3 SC 5 50 m 90 50 l S",
        "/X CS 0.5 SCN 4 w 5 5 m 90 5 l S 0 0 0 1 K 0.3 0.2 0.1 0 SC 5 50 m 90 50 l S",
        "0.5 g q /X cs 0.7 scn 10 10 20 20 re f Q 0.3 sc 40 10 20 20 re f",
        "0.5 G 4 w q /X CS 0.7 SCN 5 5 m 90 5 l S Q 0.3 SC 5 50 m 90 50 l S",
    ] {
        let input = doc(vec![page(body, &res)]);
        same_as_unavailable("space_reset", &input);
    }
}

/// An annotation appearance (`/AP`) starts with DeviceGray, as a part of `/Contents`: `0.5 sc` in
/// it is grey, no edit; a non-printing and a printing annotation with X on the page — conversion,
/// output = the reference, the appearance data without X — byte for byte. X in the appearance's
/// own resources — converted. An appearance that is also an XObject of the resources (`Do`) with a
/// colour from the caller — `inks.convert_context`.
///
#[test]
fn ra6_appearance_starts_gray() {
    let res = format!("<</ColorSpace <</X {X}>> /XObject <</Fm 31 0 R>>>>");
    let annots = |flags: u8, views: &str| {
        format!(
            " /MediaBox [0 0 100 100] /Annots [<</Type /Annot /Subtype /Square \
             /Rect [50 50 90 90] /F {flags} /AP <</N {views}>>>>]"
        )
    };
    let gray = b"0.5 sc 0 0 40 40 re f";
    let form = |data: &[u8], res: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources {res}"),
            data,
        )
    };
    for (flags, views) in [
        (0, "31 0 R"),
        (4, "31 0 R"),
        (4, "<</On 31 0 R /Off 32 0 R>>"),
        // The dictionary of states by reference (ISO 32000-2, 12.5.5, Table 170; 7.3.10).
        (4, "33 0 R"),
    ] {
        let p = Page::new(
            format!("{BACK}/X cs 1 scn 10 10 30 30 re f").as_bytes(),
            &format!("<</ColorSpace <</X {X}>>>>"),
        )
        .extra(&annots(flags, views));
        let input = Doc::new(vec![p])
            .obj(31, &form(gray, "<<>>"))
            .obj(
                32,
                &form(
                    b"/X cs 0.7 scn 0 0 20 20 re f 0.3 sc 20 20 20 20 re f",
                    &format!("<</ColorSpace <</X {X}>>>>"),
                ),
            )
            .obj(33, b"<</On 31 0 R /Off 32 0 R>>")
            .bytes();
        let output = same_as_unavailable("ra6", &input);
        let data = |bytes: &[u8]| match open(bytes).get(ifpdf_model::ObjId::new(31, 0)) {
            Ok(Some(parsed)) => match &parsed.body {
                ifpdf_model::Body::Stream(s) => s.data.as_ref().to_vec(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        assert_eq!(data(&output), data(&input), "{flags} {views}");
    }
    // A printing appearance passes the interpreter too (the start there is DeviceGray — another
    // space, a refusal even without the appearance check); a non-printing one — only through `Do`:
    // the refusal is the appearance check.
    for flags in [0, 4] {
        let p = Page::new(format!("{BACK}/X cs 0.5 scn /Fm Do").as_bytes(), &res)
            .extra(&annots(flags, "31 0 R"));
        let input = Doc::new(vec![p]).obj(31, &form(gray, "<<>>")).bytes();
        assert_eq!(
            refused(&input, &convert(&["X"])),
            "inks.convert_context",
            "{flags}"
        );
    }
}

/// A Type 3 font as a direct dictionary in `/Font` — glyphs (`d0`) with X: by a name from the
/// font's own `/Resources` (direct) and with a colour from the caller (`sc` without `cs`).
/// Conversion, output = the reference, X is not in `inks`. The same font as an indirect object —
/// the same result. The page has `/CS0` of another ink (Y): the glyph name is from the font
/// resources.
#[test]
fn type3_direct_font_dict() {
    let font = format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
         /CharProcs <</a 126 0 R /b 127 0 R>> /Encoding <</Type /Encoding /Differences \
         [97 /a /b]>> /FirstChar 97 /LastChar 98 /Widths [10 10] \
         /Resources <</ColorSpace <</CS0 {X}>>>>>>"
    );
    let build = |direct: bool| {
        let fonts = if direct {
            format!("<</T3 {font}>>")
        } else {
            "<</T3 125 0 R>>".to_string()
        };
        Doc::new(vec![page(
            "/X cs 0.6 scn BT /T3 30 Tf 10 10 Td (ab) Tj ET",
            &format!("<</ColorSpace <</X {X} /CS0 {Y}>> /Font {fonts}>>"),
        )])
        .obj(125, font.as_bytes())
        .obj(126, &stream("", b"10 0 d0 /CS0 cs 0.8 scn 0 0 8 8 re f"))
        .obj(127, &stream("", b"10 0 d0 0.4 sc 0 0 8 8 re f"))
        .bytes()
    };
    for direct in [false, true] {
        same_as_unavailable("type3", &build(direct));
    }
}

/// X at tint 1 (a square 10–45), over it X at tint 0 (20–35) under `OP`+`OPM 1`, the background —
/// Magenta. Input with X: the X plate is knocked out in the window, process C, Y, K — 0, Magenta —
/// the background. Output: X at tint 0 paints its trace (C, Y, K: C1 = [0.8 0 0.4 0.2]) with zero —
/// the window on the process plates is the same as in the input with X; Magenta (not trace) — the
/// background. The former rule (a twin with `k`: zeros do not paint, in the window — the conversion
/// of tint 1) — rollback line ch6-6.
///
fn hidden_backdrop() -> Vec<u8> {
    let body = "/OP gs /X cs 1 scn 10 10 35 35 re f 0 scn 20 20 15 15 re f";
    Doc::new(vec![page(
        body,
        &format!("<</ColorSpace <</X {X}>> {GS}>>"),
    )])
    .bytes()
}

#[test]
fn opm1_zero_conversion_hides_backdrop() {
    let mut erase_vector = convert(&["X"]);
    if let Some(convert) = erase_vector.convert.as_mut() {
        convert.overprint_zero = OverprintZero::EraseVector;
    }
    let input = hidden_backdrop();
    let edited = edit(&input, &erase_vector).unwrap();
    dump("hidden", &[("in", &input), ("out", &edited.bytes)]);
    let (out, with_x) = (plates(&edited.bytes), plates(&input));
    let at = |p: &[Vec<(String, Vec<u8>)>], name: &str, x: usize, y: usize| {
        plate_of(p, name)[(99 - y) * 100 + x]
    };
    for name in ["Cyan", "Magenta", "Yellow", "Black"] {
        for (x, y) in [(21, 21), (27, 27), (34, 34)] {
            assert_eq!(
                at(&out, name, x, y),
                at(&with_x, name, x, y),
                "{name} ({x}, {y})"
            );
        }
    }
    // The ring — the conversion of tint 1 at `/OPM 1`: 255 · (0.8, 0.4, 0.2) = 204, 102, 51;
    // Magenta — the background.
    let ring: Vec<u8> = ["Cyan", "Magenta", "Yellow", "Black"]
        .iter()
        .map(|name| at(&out, name, 12, 12))
        .collect();
    assert_eq!(ring, [204, 255, 102, 51]);
}

/// Plate `name` of the first page.
fn plate_of<'p>(plates: &'p [Vec<(String, Vec<u8>)>], name: &str) -> &'p [u8] {
    plates[0]
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, p)| p.as_slice())
        .expect("plate")
}

/// DeviceN `[/X /Yellow]` (a square 10–40) and NChannel `[/X /Yellow]` (a square 60–90) with the
/// value (0.5, 0) under `OP`+`OPM 1` over a yellow fill. The input paints the named process Yellow
/// explicitly, with zero: both with X available and through the alternate (OPM — only for
/// DeviceCMYK, ISO 32000-1 §8.6.7). The output — the DeviceN of the trace [Cyan Yellow]: C = 0.8 ·
/// 0.5 = 0.4, Y = 0 is painted.
fn named_process() -> Vec<u8> {
    let colorant = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                    /C1 [0.8 0 0 0] /N 1>>]";
    Doc::new(vec![
        Page::new(
            b"0 0 1 0 k 0 0 100 100 re f /OP gs /N cs 0.5 0 scn 10 10 30 30 re f \
              /M cs 0.5 0 scn 60 60 30 30 re f",
            &format!(
                "<</ColorSpace <</N [/DeviceN [/X /Yellow] /DeviceCMYK 102 0 R] \
                 /M [/DeviceN [/X /Yellow] /DeviceCMYK 102 0 R <</Subtype /NChannel \
                 /Colorants <</X {colorant}>>>>]>> {GS}>>"
            ),
        )
        .extra(" /MediaBox [0 0 100 100]"),
    ])
    .obj(
        102,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0.8 mul 0 3 -1 roll 0 }",
        ),
    )
    .bytes()
}

/// A named process ink is painted explicitly, with zero too, at any value of `overprint_zero` (the
/// parameter is only about the spot ink trace).
#[test]
fn opm1_named_process_painted() {
    let input = named_process();
    for mode in [
        OverprintZero::EraseVector,
        OverprintZero::Keep,
        OverprintZero::Erase,
    ] {
        let mut ticket = convert(&["X"]);
        if let Some(convert) = ticket.convert.as_mut() {
            convert.overprint_zero = mode;
        }
        let edited = edit(&input, &ticket).unwrap();
        if mode == OverprintZero::EraseVector {
            dump("named", &[("in", &input), ("out", &edited.bytes)]);
        }
        let out = plates(&edited.bytes);
        let with_x = plates(&input);
        let without_x = plates_device(&input, &["X"]);
        // A named process ink: output = input in both variants.
        assert_eq!(plate_of(&out, "Yellow"), plate_of(&with_x, "Yellow"));
        assert_eq!(plate_of(&out, "Yellow"), plate_of(&without_x, "Yellow"));
        // All process inks — as through the alternate (the background is only Yellow, the trace
        // channel).
        for name in ["Cyan", "Magenta", "Yellow", "Black"] {
            assert_eq!(
                plate_of(&out, name),
                plate_of(&without_x, name),
                "{mode:?} {name}"
            );
        }
        // By hand: C = 255 · 0.4 = 102, Y = 0 in the squares; Y = 255 outside.
        for (x, y) in [(25, 25), (75, 75)] {
            let at = |name: &str| plate_of(&out, name)[(99 - y) * 100 + x];
            assert_eq!((at("Cyan"), at("Yellow")), (102, 0), "({x}, {y})");
        }
        assert_eq!(plate_of(&out, "Yellow")[(99 - 50) * 100 + 50], 255);
        assert!(codes(&edited.applied).contains(&"inks.convert_overprint_zero"));
    }
}

/// Indexed over X with an alternate Lab → Indexed over Lab (a new Lab with `/Range [-128 127 -128
/// 127]`), the table — bytes (ISO 32000-1 §8.6.6.3), the record — the nearest byte round(255·(v −
/// min)/(max − min)) of the tint transform value. Output = the twin with such a table; the
/// difference of the twin from the reference (Lab without quantization) is a property of the
/// format. The image is painted under two intents, so that the definition stays in Lab.
///
fn indexed_lab(twin: bool) -> Vec<u8> {
    let (c0, c1) = ([97.3f32, 0.3, -0.4], [3.1f32, 10.7, -20.3]);
    let lab = "[/Lab <</WhitePoint [0.9505 1 1.089]>>]";
    let space = if twin {
        let lab = "[/Lab <</WhitePoint [0.9505 1 1.089] /Range [-128 127 -128 127]>>]";
        let mut table = String::new();
        for i in 0..256u16 {
            let t = f32::from(i) / 255.0;
            for k in 0..3 {
                let v = c0[k] + t * (c1[k] - c0[k]);
                let (lo, hi) = if k == 0 {
                    (0.0, 100.0)
                } else {
                    (-128.0, 127.0)
                };
                let byte = ((v - lo) / (hi - lo) * 255.0).round() as u8;
                table.push_str(&format!("{byte:02X}"));
            }
        }
        format!("[/Indexed {lab} 255 <{table}>]")
    } else {
        let table: String = (0..256u16).map(|i| format!("{i:02X}")).collect();
        format!(
            "[/Indexed [/Separation /X {lab} <</FunctionType 2 /Domain [0 1] /C0 [97.3 0.3 -0.4] \
             /C1 [3.1 10.7 -20.3] /N 1>>] 255 <{table}>]"
        )
    };
    let data: Vec<u8> = (0..=255u8).collect();
    Doc::new(vec![page(
        "q 96 0 0 48 2 2 cm /Im Do Q /Perceptual ri 96 0 0 48 2 50 cm /Im Do",
        "<</XObject <</Im 103 0 R>>>>",
    )])
    .obj(
        103,
        &stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 16 /Height 16 /BitsPerComponent 8 \
                 /ColorSpace {space}"
            ),
            &data,
        ),
    )
    .bytes()
}

#[test]
fn indexed_lab_table_nearest_byte() {
    let input = indexed_lab(false);
    let edited = edit(&input, &convert(&["X"])).unwrap();
    let twin = indexed_lab(true);
    dump(
        "indexed_lab",
        &[("in", &input), ("out", &edited.bytes), ("twin", &twin)],
    );
    assert_eq!(plates(&edited.bytes), plates(&twin));
    assert!(find(&edited.bytes, b"Lab", &[]).hits > 0);
}

/// The operands of `sc`/`scn` of a convertible space — numbers by the number of its inputs, for a
/// pattern — also a name (ISO 32000-2 §8.6.8, Table 73). An extra number, a string, no operands,
/// one number for a DeviceN of two inks, a name for a Separation, a pattern without a name — the
/// refusal `inks.malformed`, the document as before; the same place in a form with a colour from
/// the caller — also. Valid operands — conversion, output = the input without X.
///
#[test]
fn malformed_operands_refused() {
    let dn = "[/DeviceN [/X /Cyan] /DeviceCMYK 21 0 R]";
    let pattern = format!("[/Pattern {X}]");
    let input = |space: &str, ops: &str| {
        Doc::new(vec![page(
            &format!("/S cs 0.2 scn {ops} 10 10 50 50 re f"),
            &format!("<</ColorSpace <</S {space}>>>>"),
        )])
        .obj(
            21,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch 0 0 }",
            ),
        )
        .bytes()
    };
    for (space, ops) in [
        (X, "0.5 0.3 scn"),
        (X, "(a) scn"),
        (X, "scn"),
        (X, "0.5 /P scn"),
        (dn, "0.5 scn"),
        (&pattern, "0.5 scn"),
    ] {
        assert_eq!(
            refused(&input(space, ops), &convert(&["X"])),
            "inks.malformed",
            "{space} {ops}"
        );
    }
    let good = input(X, "0.5 scn");
    let edited = edit(&good, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&good, &["X"]));
    let inherited = |ops: &str| {
        Doc::new(vec![page(
            "/X cs /F Do",
            &format!("<</ColorSpace <</X {X}>> /XObject <</F 30 0 R>>>>"),
        )])
        .obj(
            30,
            &stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                format!("{ops} 20 20 20 20 re f").as_bytes(),
            ),
        )
        .bytes()
    };
    assert_eq!(
        refused(&inherited("0.5 0.3 scn"), &convert(&["X"])),
        "inks.malformed"
    );
    let good = inherited("0.5 scn");
    let edited = edit(&good, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&good, &["X"]));
}

/// A form with a colour from the caller on two pages, each with its own direct `/CS0`. Equal
/// definitions of X in different resource dictionaries — conversion, output = the input without
/// X; different definitions of X (the conversions differ) — `inks.convert_context`.
///
#[test]
fn inherited_same_direct_definitions() {
    let two = |second: &str| {
        let page = |cs0: &str| {
            page(
                "/CS0 cs 1 scn /F Do",
                &format!("<</ColorSpace <</CS0 {cs0}>> /XObject <</F 30 0 R>>>>"),
            )
        };
        Doc::new(vec![page(X), page(second)])
            .obj(
                30,
                &stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>>",
                    b"0.5 scn 20 20 50 50 re f",
                ),
            )
            .bytes()
    };
    let same = two(X);
    let edited = edit(&same, &convert(&["X"])).unwrap();
    assert_eq!(plates(&edited.bytes), plates_device(&same, &["X"]));
    let other = X.replace("/C1 [0.8 0 0.4 0.2]", "/C1 [0 0.8 0.4 0.2]");
    assert_ne!(other, X);
    assert_eq!(
        refused(&two(&other), &convert(&["X"])),
        "inks.convert_context"
    );
}

/// The ink names of the ticket. `*` alone converts every ink; any other string is one ink name
/// (`#2a` is a literal `*`); a `*` inside a name is `ticket.invalid`, from `check` before the
/// document and from `plan`; a process name is `inks.reserved`.
#[test]
fn ticket_names_are_literal_or_star() {
    const INKS: [&str; 3] = ["PANTONE 185 C", "PANTONE 286 C", "*Star"];
    let separation = |name: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 1 1 0] /N 1>>]"
        )
    };
    let input = doc(vec![page(
        "/A cs 1 scn 10 10 20 20 re f /B cs 1 scn 40 10 20 20 re f /C cs 1 scn 70 10 20 20 re f",
        &format!(
            "<</ColorSpace <</A {} /B {} /C {}>>>>",
            separation("PANTONE#20185#20C"),
            separation("PANTONE#20286#20C"),
            separation("*Star")
        ),
    )]);
    let before = ink_names(&input);
    assert!(
        INKS.iter().all(|ink| before.contains(&ink.to_string())),
        "{before:?}"
    );
    for (ticket, converted) in [
        (&["*"][..], &INKS[..]),
        (&["PANTONE 185 C"], &["PANTONE 185 C"]),
        (&["#2aStar"], &["*Star"]),
    ] {
        let edited = edit(&input, &convert(ticket)).unwrap();
        let after = ink_names(&edited.bytes);
        for ink in INKS {
            assert_eq!(
                after.contains(&ink.to_string()),
                !converted.contains(&ink),
                "{ticket:?}: {ink}"
            );
        }
    }
    let star = convert(&["PANTONE*"]);
    assert_eq!(ifpdf_inks::check(&star).unwrap_err().code, "ticket.invalid");
    assert_eq!(refused(&input, &star), "ticket.invalid");
    assert_eq!(refused(&input, &convert(&["Cyan"])), "inks.reserved");
}

/// A shape of a Separation or DeviceN: the page paints the resources `spaces` by turns,
/// each colorant at 0.6.
struct Shape {
    label: &'static str,
    /// The entry of `/ColorSpace` and its number of colorants.
    spaces: Vec<(String, usize)>,
    objects: Vec<(u32, String)>,
    /// The ticket and the inks the device lacks for the same print; empty: no conversion.
    ink: (&'static str, &'static [&'static str]),
}

impl Shape {
    fn bytes(&self) -> Vec<u8> {
        let mut body = String::new();
        let mut entries = String::new();
        for (k, (space, count)) in self.spaces.iter().enumerate() {
            let (x, colorants) = (5 + 30 * k, "0.6 ".repeat(*count));
            body.push_str(&format!("/S{k} cs {colorants}scn {x} 10 25 60 re f "));
            entries.push_str(&format!("/S{k} {space} "));
        }
        let resources = format!("<</ColorSpace <<{entries}>>>>");
        let mut file = Doc::new(vec![page(&body, &resources)])
            .obj(
                90,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>",
            )
            .obj(
                91,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ 0.3 mul exch 0.8 mul exch 0 0.1 }",
                ),
            )
            .obj(
                92,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ 0.5 mul 3 1 roll 0.3 mul exch 0.8 mul 0.1 }",
                ),
            );
        for (number, object) in &self.objects {
            file = file.obj(*number, object.as_bytes());
        }
        file.bytes()
    }
}

fn shapes() -> Vec<Shape> {
    let shape = |label, spaces: &[(&str, usize)], objects: &[(u32, &str)], ink| Shape {
        label,
        spaces: spaces.iter().map(|(s, n)| (s.to_string(), *n)).collect(),
        objects: objects.iter().map(|(n, o)| (*n, o.to_string())).collect(),
        ink,
    };
    const PROCESS: &str =
        "/Subtype /NChannel /Process <</ColorSpace /DeviceCMYK /Components [/Foo /M /Y /K]>>";
    let foo_z = "[/DeviceN [/Foo /Z] /DeviceCMYK 91 0 R 35 0 R]";
    let attributes =
        format!("<<{PROCESS} /Colorants <</Foo 36 0 R /Z 37 0 R>> /MixingHints 38 0 R>>");
    let shared: [(u32, &str); 5] = [
        (35, &attributes),
        (36, "[/Separation /Foo /DeviceCMYK 90 0 R]"),
        (37, "[/Separation /Z /DeviceCMYK 90 0 R]"),
        (
            38,
            "<</Solidities <</Foo 1 /Z 1>> /DotGain <</Foo 90 0 R /Z 90 0 R>> /PrintingOrder 39 0 R>>",
        ),
        (39, "[/Foo /Z]"),
    ];
    vec![
        shape(
            "a",
            &[("[/DeviceN [/X /Y 24 0 R] /DeviceCMYK 92 0 R]", 3)],
            &[(24, "/W")],
            ("W", &["X", "Y", "W"]),
        ),
        shape(
            "b",
            &[("[26 0 R 24 0 R /DeviceCMYK 90 0 R]", 1)],
            &[
                (24, "25 0 R"),
                (25, "/S"),
                (26, "27 0 R"),
                (27, "/Separation"),
            ],
            ("S", &["S"]),
        ),
        shape(
            "c",
            &[(
                "[/DeviceN 30 0 R /DeviceCMYK 92 0 R <</Subtype 32 0 R /Process \
                 <</ColorSpace /DeviceCMYK /Components [/Foo#00A 27 0 R /Y /K]>> \
                 /Colorants <</Z [/Separation /Z /DeviceCMYK 90 0 R]>>>>]",
                3,
            )],
            &[
                (27, "/M"),
                (30, "31 0 R"),
                (31, "[/Foo /M /Z]"),
                (32, "/NChannel"),
            ],
            ("Z", &["Z"]),
        ),
        shape(
            "d",
            &[
                (
                    &format!("[/DeviceN 30 0 R /DeviceCMYK 90 0 R <<{PROCESS}>>]"),
                    1,
                ),
                ("[/DeviceN 30 0 R /DeviceCMYK 90 0 R]", 1),
            ],
            &[(30, "[/Foo]")],
            ("Foo", &["Foo"]),
        ),
        shape("e", &[(foo_z, 2)], &shared, ("Z", &["Z"])),
        shape(
            "f",
            &[(foo_z, 2), ("36 0 R", 1)],
            &shared,
            ("Foo", &["Foo"]),
        ),
        shape(
            "g",
            &[
                (foo_z, 2),
                (
                    "[/DeviceN [/Foo] /DeviceCMYK 90 0 R <</MixingHints 38 0 R>>]",
                    1,
                ),
            ],
            &shared,
            ("Foo", &["Foo"]),
        ),
        shape(
            "h",
            &[(
                "[/DeviceN [/R /G /B] /DeviceCMYK 92 0 R <</Subtype /NChannel /Process \
                 <</ColorSpace /DeviceRGB /Components [/R /G /B]>>>>]",
                3,
            )],
            &[],
            ("", &[]),
        ),
        shape(
            "i",
            &[
                ("[/Separation /Spot#00X /DeviceCMYK 90 0 R]", 1),
                ("[/Separation /Spot /DeviceCMYK 90 0 R]", 1),
            ],
            &[],
            ("Spot", &["Spot"]),
        ),
        shape(
            "j",
            &[("[/Separation /Cyan#00X /DeviceCMYK 90 0 R]", 1)],
            &[],
            ("", &[]),
        ),
        shape(
            "k",
            &[
                ("[/Separation /X /DeviceCMYK 90 0 R /Rest]", 1),
                ("[/DeviceN [/X] /DeviceCMYK 90 0 R <<>> /Rest]", 1),
            ],
            &[],
            ("X", &["X"]),
        ),
        shape(
            "l",
            &[("[/DeviceN [/X 5] /DeviceCMYK 91 0 R]", 2)],
            &[],
            ("", &[]),
        ),
        // The `/Process`, its `/ColorSpace` and a component behind two references.
        shape(
            "m",
            &[(
                "[/DeviceN [/Foo /M /Z] /DeviceCMYK 92 0 R <</Subtype /NChannel /Process 40 0 R \
                 /Colorants <</Z [/Separation /Z /DeviceCMYK 90 0 R]>>>>]",
                3,
            )],
            &[
                (40, "41 0 R"),
                (41, "<</ColorSpace 42 0 R /Components [44 0 R /M /Y /K]>>"),
                (42, "43 0 R"),
                (43, "/DeviceCMYK"),
                (44, "45 0 R"),
                (45, "/Foo"),
            ],
            ("Z", &["Z"]),
        ),
    ]
}

/// The value at `path` of the object `id`.
fn value_at(
    doc: &ifpdf_model::Document,
    id: ifpdf_model::ObjId,
    path: &[ifpdf_inks::walk::Step],
) -> ifpdf_model::Object {
    use ifpdf_inks::walk::Step;
    let whole = doc.value(id).expect("object").expect("present");
    let end = path.iter().fold(whole, |value, step| {
        match step {
            Step::Key(name) => value.key(name.as_bytes()),
            Step::Index(index) => value.item(*index),
        }
        .expect("the path of a container")
    });
    end.object().expect("a value").clone()
}

/// The walk and the parse give the same spot inks; a caller finds every name of a container again
/// at its place.
#[test]
fn walk_counts_what_the_parse_paints() {
    use ifpdf_inks::walk::Role;
    use ifpdf_model::Object;
    use std::collections::BTreeSet;
    for shape in shapes() {
        let label = shape.label;
        let bytes = shape.bytes();
        let doc = open(&bytes);
        let walk =
            ifpdf_inks::walk::walk(&doc, &mut ifpdf_inks::plan::Budget::default()).expect("walk");
        let counted: BTreeSet<String> = walk
            .containers
            .iter()
            .flat_map(|container| &container.names)
            .map(ifpdf_content::ink_name)
            .filter(|ink| !ifpdf_content::process(ink.as_bytes()))
            .map(|ink| ifpdf_info::name(ink.as_bytes()))
            .collect();
        let painted: BTreeSet<String> =
            ifpdf_info::inks_with(&doc, &ifpdf_info::Limits::default(), None)
                .expect("inks")
                .inks
                .into_iter()
                .filter(|ink| ink.kind == ifpdf_info::InkKind::Spot)
                .map(|ink| ink.name)
                .collect();
        let malformed = walk.warnings.iter().filter(|w| w.code == "inks.malformed");
        if label == "l" {
            assert!(painted.is_empty(), "{painted:?}");
            assert_eq!(counted, BTreeSet::from(["X".to_string()]));
            assert_eq!(malformed.count(), 1);
        } else {
            assert_eq!(counted, painted, "{label}");
        }
        for container in &walk.containers {
            let place = value_at(&doc, container.id, &container.path);
            let Object::Array(items) = &place else {
                continue;
            };
            let names: Vec<_> = match container.role {
                Role::Separation => walk.name_of(&items[1]).into_iter().collect(),
                Role::Names { .. } | Role::Order => {
                    items.iter().filter_map(|item| walk.name_of(item)).collect()
                }
                _ => continue,
            };
            assert!(
                container.names.iter().all(|name| names.contains(&name)),
                "{label}: {container:?}"
            );
        }
        if matches!(label, "e" | "g") {
            // The members of the hints: Foo is a component of every reader of them in e only.
            let hints = walk
                .containers
                .iter()
                .filter(|c| matches!(c.id.num, 38 | 39));
            let foo = hints.map(|c| c.names.iter().any(|name| name.as_bytes() == b"Foo"));
            assert_eq!(foo.collect::<Vec<_>>(), [label == "g"; 3], "{label}");
        }
        if label == "d" {
            let components: Vec<Vec<&[u8]>> = walk
                .spaces
                .iter()
                .map(|space| {
                    space
                        .components
                        .inks()
                        .iter()
                        .map(|i| i.as_bytes())
                        .collect()
                })
                .collect();
            assert_eq!(components, [vec![&b"Foo"[..], b"M", b"Y", b"K"], vec![]]);
        }
    }
}

/// The conversion of an ink of those shapes prints as a device without the ink.
#[test]
fn converts_what_the_parse_paints() {
    for shape in shapes() {
        let label = shape.label;
        let bytes = shape.bytes();
        let (ink, unavailable) = shape.ink;
        if ink.is_empty() {
            let ticket = match label {
                "j" => "*",
                "l" => "X",
                _ => continue,
            };
            let plan = ifpdf_inks::plan(&open(&bytes), &convert(&[ticket])).expect("plan");
            assert!(plan.is_empty(), "{label}");
            continue;
        }
        let edited = edit(&bytes, &convert(&[ink])).expect(label);
        let output = plates(&edited.bytes);
        assert_eq!(output, plates_device(&bytes, unavailable), "{label}");
        assert!(output[0].iter().all(|(name, _)| name != ink), "{label}");
    }
    let page_of =
        |spaces: &str, body: &str| doc(vec![page(body, &format!("<</ColorSpace <<{spaces}>>>>"))]);
    // A name cut to `All` is a spot plate `All`.
    let all = page_of(
        &format!("/A {}", X.replace("/X", "/All#00X")),
        "/A cs 0.6 scn 10 10 30 30 re f",
    );
    assert!(plates(&all)[0].iter().any(|(name, _)| name == "All"));
    for ticket in ["*", "All#00Y"] {
        let edited = edit(&all, &convert(&[ticket])).expect(ticket);
        let names = &plates(&edited.bytes)[0];
        assert!(names.iter().all(|(name, _)| name != "All"), "{ticket}");
    }
    // A space beside the converted one keeps its name with byte 0: the plan is made, the write of
    // the object that holds both is refused.
    let beside = page_of(
        &format!(
            "/A {} /B {}",
            X.replace("/X", "/Z"),
            X.replace("/X", "/Spot#00X")
        ),
        "/A cs 0.6 scn 10 10 30 30 re f /B cs 0.6 scn 50 10 30 30 re f",
    );
    let plan = ifpdf_inks::plan(&open(&beside), &convert(&["Z"])).expect("plan");
    assert!(!plan.is_empty());
    assert_eq!(refused(&beside, &convert(&["Z"])), "pdf.malformed");
}

/// An ink painted only from an inline image is a target of the conversion, by its name and by
/// `*`: converted, or refused where an inline image cannot be.
#[test]
fn inline_image_ink_is_a_target() {
    let image = |alternate: &str, c1: &str| {
        let c0 = if c1.starts_with("[50") {
            "[100 0 0]"
        } else {
            "[0 0 0 0]"
        };
        let space = format!(
            "[/Separation /W {alternate} <</FunctionType 2 /Domain [0 1] /C0 {c0} /C1 {c1} /N 1>>]"
        );
        doc(vec![page(&inline(&space, "/BPC 8", "0040A0FF"), "<<>>")])
    };
    let input = image("/DeviceCMYK", "[0.8 0 0.4 0.2]");
    for ticket in ["W", "*"] {
        let edited = edit(&input, &convert(&[ticket])).expect(ticket);
        let output = plates(&edited.bytes);
        assert_close(&output, &plates_device(&input, &["W"]), 1);
        assert!(output[0].iter().all(|(name, _)| name != "W"), "{ticket}");
    }
    let lab = image("[/Lab <</WhitePoint [0.9505 1 1.089]>>]", "[50 60 -30]");
    assert_eq!(refused(&lab, &convert(&["*"])), "inks.convert_unsupported");
}

/// The plan's edits of streams and its warnings.
fn planned(bytes: &[u8], ticket: &Ticket) -> (Vec<(u32, Vec<u8>)>, Vec<ifpdf_inks::Warning>) {
    let plan = ifpdf_inks::plan(&open(bytes), ticket).expect("plan");
    let edits = plan.stream_edits();
    let edits = edits.map(|(_, span, new)| (span.from.stream.id().num, new.to_vec()));
    (edits.collect(), plan.warnings)
}

/// A glyph of two fonts with one `/CharProcs` and one `/Resources` is converted, and its
/// painting with a zero under overprint counted, as that of one font.
#[test]
fn a_glyph_of_two_like_fonts_is_one() {
    let font =
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
        /CharProcs 122 0 R /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 \
        /LastChar 97 /Widths [10] /Resources 123 0 R>>";
    let build = |second: bool| {
        let doc = Doc::new(vec![page(
            "/OP gs BT /F 30 Tf 10 10 Td (a) Tj ET",
            "<</ExtGState <</OP <</OP true /op true>>>> /Font <</F 120 0 R>>>>",
        )])
        .obj(120, font)
        .obj(122, b"<</a 126 0 R>>")
        .obj(123, format!("<</ColorSpace <</X {X}>>>>").as_bytes())
        .obj(126, &stream("", b"10 0 d0 /X cs 0 scn 0 0 8 8 re f"));
        match second {
            true => doc.obj(121, font).bytes(),
            false => doc.bytes(),
        }
    };
    let ticket = convert(&["X"]);
    let one = planned(&build(false), &ticket);
    assert!(!one.0.is_empty());
    let zeros = |w: &ifpdf_inks::Warning| w.code == "inks.convert_overprint_zero";
    assert!(one.1.iter().any(zeros), "{:?}", one.1);
    assert_eq!(planned(&build(true), &ticket), one);
}

/// Resources given through a reference to a reference (ISO 32000-2, 7.3.10): the space and the
/// colours that use it are converted together.
#[test]
fn resources_through_two_references() {
    let bytes = Doc::new(vec![page("/F Do", "<</XObject <</F 120 0 R>>>>")])
        .obj(
            120,
            &common::form(b"/CS0 cs 0.5 scn 10 10 30 30 re f", "121 0 R", ""),
        )
        .obj(121, b"122 0 R")
        .obj(122, format!("<</ColorSpace <</CS0 {X}>>>>").as_bytes())
        .bytes();
    let out = same_as_unavailable("two_references", &bytes);
    assert_eq!(find(&out, b"X", &[]).hits, 0, "X in the output objects");
    let spaces = object(&out, 122);
    let spaces = spaces
        .as_dict()
        .and_then(|d| d.get(b"ColorSpace")?.as_dict());
    let space = spaces.and_then(|spaces| spaces.get(b"CS0")?.as_name());
    assert_eq!(space, Some(&b"DeviceCMYK"[..]));
}

/// A definition that two references lead to counts once in the warnings. The marks keep it in Lab,
/// as in `past_a_limit_of_the_interpreter`.
#[test]
fn a_definition_of_two_references_is_one() {
    let marks = "/P BMC ".repeat(ifpdf_content::Limits::default().marks + 1);
    let body = format!("/A cs 1 scn 0 0 9 9 re f /B cs 1 scn 9 9 9 9 re f {marks}");
    let bytes = Doc::new(vec![page(
        &body,
        "<</ColorSpace <</A 120 0 R /B 121 0 R>>>>",
    )])
    .obj(
        120,
        b"[/DeviceN [/X] [/Lab <</WhitePoint [0.9642 1 0.8249]>>] \
              <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 40] /N 1>> \
              <</Subtype /NChannel>>]",
    )
    .obj(121, b"120 0 R")
    .bytes();
    let (_, warnings) = planned(&bytes, &convert(&["X"]));
    for code in ["inks.convert_nchannel", "inks.convert_not_cmyk"] {
        let warning = warnings.iter().find(|w| w.code == code).expect(code);
        assert!(warning.text.ends_with(": 1"), "{}", warning.text);
    }
}

/// An NChannel of 64 names, as many as a function has inputs (more than the 32 of ISO 32000-1
/// Annex C; ISO 32000-2, 8.6.6.5, gives no limit), is converted, each ink by its own
/// function: the colour of one ink at 1 is the `/C1` of its entry.
#[test]
fn nchannel_of_64_names() {
    let list = |piece: &dyn Fn(usize) -> String| (0..64).map(piece).collect::<String>();
    let names = list(&|k| format!("/N{k} "));
    let colorants = list(&|k| {
        format!(
            "/N{k} [/Separation /N{k} /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.{k:02}5 0.25 0.5 1] /N 1>>] "
        )
    });
    let content = list(&|k| {
        let tints = list(&|other| if other == k { "1 ".into() } else { "0 ".into() });
        format!("/D cs {tints}scn 0 0 9 9 re f ")
    });
    let program = format!("{{{}}}", "pop ".repeat(60));
    let bytes = Doc::new(vec![page(
        &format!("/OP gs {content}"),
        "<</ColorSpace <</D 120 0 R>> /ExtGState <</OP <</OP true /op true>>>>>>",
    )])
    .obj(
        120,
        format!(
            "[/DeviceN [{names}] /DeviceCMYK 121 0 R \
             <</Subtype /NChannel /Colorants <<{colorants}>>>>]"
        )
        .as_bytes(),
    )
    .obj(
        121,
        &stream(
            &format!(
                "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                "0 1 ".repeat(64)
            ),
            program.as_bytes(),
        ),
    )
    .bytes();
    let names: Vec<String> = (0..64).map(|k| format!("N{k}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (edits, _) = planned(&bytes, &convert(&names));
    let colours: Vec<String> = edits
        .into_iter()
        .map(|(_, new)| String::from_utf8(new).expect("text"))
        .filter(|new| new.ends_with("scn"))
        .collect();
    let want: Vec<String> = (0..64)
        .map(|k| {
            format!(
                "{} 0.25 0.5 1 scn",
                format!("0.{k:02}5").parse::<f32>().expect("number")
            )
        })
        .collect();
    assert_eq!(colours, want);
}
