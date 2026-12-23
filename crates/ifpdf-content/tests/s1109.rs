//! S1-109 P1: pages gs draws and the engine refused. The inputs repeat the cases of the measures
//! `s1109_kinds` and `s1109_shapes` (`docs/tasks/S1-109/method`), the expectations are their gs
//! outcomes: gs draws nothing and prints nothing (the page is ready), or gs draws its own
//! appearance or prints a message (the page keeps its refusing kind).
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{
    ANNOT_NO_POLYGON_VERTICES, ANNOT_NO_VERTICES, Feature, Flow, Font, Force, Interpreter,
    Operator, Options, Outcome, Paint, PaintKind, Sink, StreamRef,
};
use ifpdf_model::{
    ANNOT_LINK_BORDER_SHORT, ANNOT_LINK_C_COUNT, ANNOT_LINK_NO_STYLE, ANNOT_OWN_NULL_ALPHA, Bytes,
    Document, GS_STOP, Limits, ObjId, Repair,
};

/// One print annotation without `/AP` on a page 200 × 200, as `annot` of the generators.
fn annot(body: &str) -> Vec<u8> {
    Page::new(
        b"0.2 0 0 0 k 0 0 200 200 re f ",
        b"<< /Font << /Helv 6 0 R >> >>",
    )
    .size(200)
    .page_extra(b" /Annots [5 0 R]")
    .obj(
        5,
        format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>").as_bytes(),
    )
    .obj(6, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    // An appearance stream a body may name (S1-263 P1-5).
    .obj(
        7,
        &stream(
            b"/Type /XObject /Subtype /Form /BBox [0 0 120 120]",
            b"0 0 1 rg 0 0 120 120 re f",
        ),
    )
    .bytes()
}

/// T1 (brief S1-109, D1): the `an_` cases of the rows N1–N6 of both generators. `true`: gs draws
/// nothing, silently, and the page has no `annotation_synth`; `false`: a neighbour gs draws or
/// reports, the feature stays. Catches a shape made empty that gs draws and a measured shape left
/// refusing. T3 of S1-145 (D4; measures `s1145_polyline`, `s1145_polyoc`): a `PolyLine` without
/// `/AP`, `/Path` and `/IC` whose `/Vertices` is absent, null, a number or of an odd count is
/// empty with the `ANNOT_NO_VERTICES` note (drawn, no refusal without the switch); with `[]` or
/// one point, and a `Polygon` without `/Vertices`, empty and silent; with `/Path` synthesized as
/// before; hidden by its `/OC` (§8.11.3.3) not drawn and no note, under the switch too. T5 of
/// S1-179 (D2; measure `s1179_p1`): with `/IC` as without it; a name item stops a `PolyLine`; a
/// `Polygon` stops with its own note on null, an odd count and a name item, and is empty with
/// `[]`. Catches a shape in the wrong row, `/Path` ignored, `/IC` still excluding, the item scan
/// skipped, the `Polygon` text wrong, and the stop noted for a hidden annotation.
#[test]
fn own_view_is_empty_where_gs_draws_nothing() {
    let mut cases: Vec<(String, String, bool)> = Vec::new();
    let mut case = |name: String, body: String, empty: bool| cases.push((name, body, empty));
    // N1.
    for subtype in ["Movie", "Foo"] {
        case(
            format!("an_{}", subtype.to_lowercase()),
            format!("/Subtype /{subtype} /C [1 0 0] /Border [0 0 3]"),
            true,
        );
    }
    // N2.
    case(
        "an_stamp_noname".into(),
        "/Subtype /Stamp /C [1 0 0] /Border [0 0 3]".into(),
        true,
    );
    case(
        "an_stamp_noname_plain".into(),
        "/Subtype /Stamp".into(),
        true,
    );
    case(
        "an_stamp_draft".into(),
        "/Subtype /Stamp /Name /Draft /C [1 0 0]".into(),
        false,
    );
    // N3–N5: `(subtype, geometry, [_b0, _plain, _b0c, _c, _b3, _bs])`; `None`: no such case.
    let shapes: [(&str, &str, [Option<bool>; 6]); 6] = [
        ("Square", "", [Some(true); 6]),
        ("Circle", "", [Some(true); 6]),
        (
            "Polygon",
            " /Vertices [50 50 150 60 100 150]",
            [Some(true); 6],
        ),
        (
            "PolyLine",
            " /Vertices [50 50 150 60 100 150]",
            [Some(true), Some(false), Some(true), Some(false), None, None],
        ),
        (
            "Line",
            " /L [50 100 150 100]",
            [Some(true), Some(false), Some(true), Some(false), None, None],
        ),
        (
            "Ink",
            " /InkList [[50 50 100 150 150 50]]",
            [
                Some(true),
                Some(true),
                Some(false),
                Some(false),
                Some(true),
                Some(true),
            ],
        ),
    ];
    for (subtype, geometry, mut rows) in shapes {
        // `_c`: a colour and the default width 1 is drawn for every subtype of these rows.
        rows[3] = Some(false);
        let base = format!("/Subtype /{subtype}{geometry}");
        let low = subtype.to_lowercase();
        let tails = [
            ("b0", " /Border [0 0 0]"),
            ("plain", ""),
            ("b0c", " /Border [0 0 0] /C [1 0 0]"),
            ("c", " /C [1 0 0]"),
            ("b3", " /Border [0 0 3]"),
            ("bs", " /BS << /W 3 >>"),
        ];
        for ((tag, tail), empty) in tails.into_iter().zip(rows) {
            if let Some(empty) = empty {
                case(format!("an_{low}_{tag}"), format!("{base}{tail}"), empty);
            }
        }
        if matches!(subtype, "Square" | "Circle" | "Polygon") {
            case(
                format!("an_{low}_b0ic"),
                format!("{base} /Border [0 0 0] /IC [0 1 0]"),
                false,
            );
        }
    }
    for (name, body, empty) in [
        ("an_polygon_nogeo_plain", "/Subtype /Polygon", true),
        (
            "an_polygon_nogeo_b0c",
            "/Subtype /Polygon /Border [0 0 0] /C [1 0 0]",
            true,
        ),
        (
            "an_polyline_b0_le",
            "/Subtype /PolyLine /Vertices [50 50 150 60 100 150] /LE [/ClosedArrow /Circle] /Border [0 0 0]",
            true,
        ),
        (
            "an_line_b0_le",
            "/Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /Circle] /Border [0 0 0]",
            true,
        ),
        (
            "an_line_b0_le_ic",
            "/Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /Circle] /Border [0 0 0] /IC [0 1 0]",
            false,
        ),
        ("an_line_nogeo_b0", "/Subtype /Line /Border [0 0 0]", true),
        (
            "an_polyline_nogeo_b0",
            "/Subtype /PolyLine /Border [0 0 0]",
            true,
        ),
        // T3 of S1-145: the shapes of `s1145_polyline` and two not measured.
        (
            "pl_vnull",
            "/Subtype /PolyLine /Vertices null /C [1 0 0]",
            true,
        ),
        ("pl_vnum", "/Subtype /PolyLine /Vertices 5 /C [1 0 0]", true),
        (
            "pl_vodd",
            "/Subtype /PolyLine /Vertices [50 50 150 60 100] /C [1 0 0]",
            true,
        ),
        (
            "pl_vempty",
            "/Subtype /PolyLine /Vertices [] /C [1 0 0]",
            true,
        ),
        (
            "pl_vone",
            "/Subtype /PolyLine /Vertices [50 50] /C [1 0 0]",
            true,
        ),
        ("pg_nov_c", "/Subtype /Polygon /C [1 0 0]", true),
        (
            "pl_path",
            "/Subtype /PolyLine /Path [[50 50] [150 60] [100 150]] /Border [0 0 0]",
            false,
        ),
        // T5 of S1-179 (D2; measure `s1179_p1`, `v_` cases): `/IC` no longer excludes; a name
        // or a string, as a value or an item, stops; a `Polygon` stops by its own note.
        (
            "pl_ic",
            "/Subtype /PolyLine /IC [0 1 0] /Border [0 0 0]",
            true,
        ),
        (
            "v_pl_vname",
            "/Subtype /PolyLine /Vertices /V /C [1 0 0]",
            true,
        ),
        (
            "v_pl_vitem",
            "/Subtype /PolyLine /Vertices [50 50 /a 60] /C [1 0 0]",
            true,
        ),
        (
            "v_pg_vnull",
            "/Subtype /Polygon /Vertices null /C [1 0 0]",
            true,
        ),
        (
            "v_pg_vodd",
            "/Subtype /Polygon /Vertices [50 50 150 60 100] /C [1 0 0]",
            true,
        ),
        (
            "v_pg_vitem",
            "/Subtype /Polygon /Vertices [50 50 /a 60 100 150] /C [1 0 0]",
            true,
        ),
        (
            "v_pg_vempty",
            "/Subtype /Polygon /Vertices [] /C [1 0 0]",
            true,
        ),
        ("an_ink_nogeo_plain", "/Subtype /Ink", true),
        ("an_highlight_nogeo", "/Subtype /Highlight", true),
    ] {
        case(name.into(), body.into(), empty);
    }
    // N6.
    for subtype in ["Highlight", "Underline", "StrikeOut", "Squiggly"] {
        let base = format!("/Subtype /{subtype} /QuadPoints [40 120 160 120 40 100 160 100]");
        let low = subtype.to_lowercase();
        for (tag, tail, empty) in [
            ("noc", " /Border [0 0 0]", true),
            ("plain", "", true),
            ("b3", " /Border [0 0 3]", true),
            ("bs", " /BS << /W 3 >>", true),
            ("c", " /C [1 0 0]", false),
        ] {
            case(format!("an_{low}_{tag}"), format!("{base}{tail}"), empty);
        }
    }
    // 2 of N1, 3 of N2, 35 by the tails, 23 named, 20 of N6.
    assert_eq!(cases.len(), 83);
    // Empty means no repair, but these: the one drawn note of D4 of S1-145 and D2 of S1-179.
    let noted = [
        ("an_polyline_nogeo_b0", ANNOT_NO_VERTICES),
        ("pl_vnull", ANNOT_NO_VERTICES),
        ("pl_vnum", ANNOT_NO_VERTICES),
        ("pl_vodd", ANNOT_NO_VERTICES),
        ("pl_ic", ANNOT_NO_VERTICES),
        ("v_pl_vname", ANNOT_NO_VERTICES),
        ("v_pl_vitem", ANNOT_NO_VERTICES),
        ("v_pg_vnull", ANNOT_NO_POLYGON_VERTICES),
        ("v_pg_vodd", ANNOT_NO_POLYGON_VERTICES),
        ("v_pg_vitem", ANNOT_NO_POLYGON_VERTICES),
    ];
    let mut wrong = Vec::new();
    for (name, body, empty) in &cases {
        let (outcome, _) = run(&annot(body));
        let synth = outcome.features.contains(&Feature::AnnotationSynth);
        let repairs = match noted.iter().find(|(noted, _)| noted == name) {
            Some((_, text)) => {
                outcome.repairs.len() == 1
                    && outcome.repairs.iter().all(|note| {
                        note.code == "pdf.gs_repair"
                            && note.text == *text
                            && note.object == Some(ObjId::new(5, 0))
                    })
                    && outcome.drawn == [*text]
                    && !outcome.features.contains(&Feature::GsRepair)
            }
            None => outcome.repairs.is_empty(),
        };
        if synth == *empty || (*empty && !repairs) {
            wrong.push(name.as_str());
        }
    }
    // `oc_pl_off` (`method/s1145_polyoc_gen.py`): the group off by `/D /OFF`, under the switch.
    let hidden = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f ", b"<< >>")
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .catalog_extra(b" /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>")
        .obj(
            5,
            b"<< /Type /Annot /Subtype /PolyLine /C [1 0 0] /Rect [40 40 160 160] /F 4 /OC 6 0 R >>",
        )
        .obj(6, b"<< /Type /OCG /Name (Hidden) >>")
        .bytes();
    let doc =
        Document::open_gs_reading_stop(Bytes::from(hidden), &Limits::default(), Repair::off())
            .expect("the file opens");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let outcome = interpreter
        .run(&page, &mut Recorder::default())
        .expect("a run");
    if !outcome.repairs.is_empty()
        || !outcome
            .features
            .is_disjoint(&[Feature::GsRepair, Feature::AnnotationSynth].into())
        || outcome
            .warnings
            .iter()
            .any(|note| note.code == "pdf.by_standard")
    {
        wrong.push("oc_pl_off");
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// T5 of brief S1-171 P2 (E1; S1-145 D4): `sq_ic_c2` (a drawing that ends in a stop) on a
/// switched-off `/OC`, viewer appearances on, under `open_gs_reading_stop`: not drawn, no note, no
/// stop, no `pdf.by_standard` note. Catches a drawing-then-stop counted as drawn when hidden.
#[test]
fn hidden_drawing_then_stop_is_silent() {
    let hidden = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f ", b"<< >>")
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .catalog_extra(b" /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>")
        .obj(
            5,
            b"<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 /OC 6 0 R >>",
        )
        .obj(6, b"<< /Type /OCG /Name (Hidden) >>")
        .bytes();
    let doc =
        Document::open_gs_reading_stop(Bytes::from(hidden), &Limits::default(), Repair::off())
            .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let outcome = interpreter
        .run(&page, &mut Recorder::default())
        .expect("a run");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
    assert!(
        outcome
            .features
            .is_disjoint(&[Feature::GsRepair, Feature::AnnotationSynth].into()),
        "{:?}",
        outcome.features
    );
    assert!(
        !outcome
            .warnings
            .iter()
            .any(|note| note.code == "pdf.by_standard"),
        "{:?}",
        outcome.warnings
    );
}

const RED: &[u8] = b"0 1 1 0 k 20 20 60 60 re f ";
const BLUE: &[u8] = b"1 1 0 0 k 110 110 50 50 re f ";
const TEXT: &[u8] = b"0 0 0 1 k BT /H 20 Tf 20 100 Td ";
const HELV: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const FONT: &[u8] = b"<< /Font << /H 5 0 R >> >>";
const XOBJECT: &[u8] = b"<< /XObject << /X 5 0 R >> >>";
const STATE: &[u8] = b"<< /ExtGState << /G 5 0 R >> >>";
const DO: &[u8] = b"q 1 0 0 1 20 20 cm /X Do Q ";
const SQUARE: &[u8] = b"0 1 1 0 k 0 0 50 50 re f";
const IMAGE: &str = "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray";

/// A page 200 × 200 with the content, the resources and object 5, as `content` of the generators.
fn page(content: &[u8], resources: &[u8], five: &[u8]) -> Vec<u8> {
    Page::new(content, resources).size(200).obj(5, five).bytes()
}

/// The same content inside a form XObject (object 9) that the page calls.
fn nested(content: &[u8], resources: &[u8], five: &[u8]) -> Vec<u8> {
    Page::new(b"/F0 Do ", b"<< /XObject << /F0 9 0 R >> >>")
        .size(200)
        .obj(5, five)
        .obj(9, &form(content, Some(resources), b""))
        .bytes()
}

/// T4 (brief S1-109, D3): the repairs R1–R5. `true`: a case gs draws as the engine does (measures
/// `s1109_kinds`, `s1109_shapes`, `s1121_kinds`): the note stays, with today's text, and is a
/// drawn one. `false`: the same kind in a shape gs draws otherwise or that is not measured: the
/// page kept the refusing kind until brief S1-263 (P5-3), now skipped with its note drawn. T1 of S1-121: the form rows of R1, R2 (both XObject sites), R4,
/// R5 are drawn. Catches the switch made too wide: a nested stream for R3, the `TJ` array, another
/// operator, another operand, a held note lost at the end of the stream, two held notes moved as
/// one, a token gs executes in parts, an image-like stream, the shared exit of the ExtGState keys.
#[test]
fn repairs_are_drawn_only_in_the_measured_shapes() {
    const Q: &str = "Q without q: skipped";
    const UNKNOWN: &str = "XObject of unknown /Subtype: skipped";
    const ABSENT: &str = "XObject without /Subtype: executed as a form";
    const HEX: &str = "operand not parsed: invalid character in a hexadecimal string";
    const TJ: &str = "operator Tj skipped: operand not parsed";
    const MODE: &str = "/BM /Custom: unknown mode (error executing PDF token)";
    let cat = |parts: &[&[u8]]| parts.concat();
    let xobject = |dict: &str, data: &[u8]| stream(dict.as_bytes(), data);
    let form_like = "/Type /XObject /BBox [0 0 50 50]";
    let blend: &[u8] = b"<< /Type /ExtGState /BM /Custom /CA 0.5 /ca 0.5 /LW 5 >>";
    let cases: Vec<(&str, Vec<u8>, &[&str], bool)> = vec![
        (
            "rp_q",
            page(&cat(&[b"Q ", RED, BLUE]), b"<<>>", b"null"),
            &[Q],
            true,
        ),
        (
            "rp_q_mid",
            page(
                &cat(&[
                    b"q 0.5 0 0 0.5 0 0 cm Q Q ",
                    RED,
                    b"q ",
                    BLUE,
                    b"Q Q ",
                    BLUE,
                ]),
                b"<<>>",
                b"null",
            ),
            &[Q],
            true,
        ),
        (
            "rp_xsub",
            page(
                &cat(&[DO, BLUE]),
                XOBJECT,
                &xobject(&format!("{form_like} /Subtype /Foo"), SQUARE),
            ),
            &[UNKNOWN],
            true,
        ),
        (
            "rp_xsub_none",
            page(&cat(&[DO, BLUE]), XOBJECT, &xobject(form_like, SQUARE)),
            &[ABSENT],
            true,
        ),
        (
            "rp_xsub_none_notype",
            page(
                &cat(&[DO, BLUE]),
                XOBJECT,
                &xobject("/BBox [0 0 50 50]", SQUARE),
            ),
            &[ABSENT],
            true,
        ),
        (
            "rp_hex",
            page(&cat(&[TEXT, b"<48G5> Tj (AB) Tj ET ", BLUE]), FONT, HELV),
            &[HEX, TJ],
            true,
        ),
        (
            "rp_hex_slash",
            page(&cat(&[TEXT, b"<48/5> Tj (AB) Tj ET ", BLUE]), FONT, HELV),
            &[HEX, TJ],
            true,
        ),
        (
            "rp_op",
            page(&cat(&[RED, b"UnknownOperator ", BLUE]), b"<<>>", b"null"),
            &["unknown operator UnknownOperator: skipped"],
            true,
        ),
        (
            "rp_op_args",
            page(&cat(&[RED, b"1 2 (x) /N Foo ", BLUE]), b"<<>>", b"null"),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "rp_op_path",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re Foo f ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "rp_op_text",
            page(&cat(&[TEXT, b"(A) Tj Foo (B) Tj ET ", BLUE]), FONT, HELV),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "rp_op_x",
            page(&cat(&[RED, b"x ", BLUE]), b"<<>>", b"null"),
            &["unknown operator x: skipped"],
            true,
        ),
        (
            "rp_op_pre_f",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re fX n ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator fX: skipped"],
            true,
        ),
        (
            "rp_bm",
            page(&cat(&[b"/G gs ", RED, BLUE]), STATE, blend),
            &[MODE],
            true,
        ),
        (
            "rp_bm_stroke",
            page(
                &cat(&[b"/G gs 0 1 1 0 K 20 20 60 60 re S ", BLUE]),
                STATE,
                b"<< /Type /ExtGState /LW 9 /BM /Custom /ca 0.5 >>",
            ),
            &[MODE],
            true,
        ),
        // The five kinds inside a form XObject: R1, R2, R4, R5 are drawn in every stream kind
        // (S1-121 D1, measure `s1121_kinds`); R3 keeps its page-level gate.
        (
            "form: R1",
            nested(&cat(&[b"Q ", RED]), b"<<>>", b"null"),
            &[Q],
            true,
        ),
        (
            "form: R2",
            nested(
                DO,
                XOBJECT,
                &xobject(&format!("{form_like} /Subtype /Foo"), SQUARE),
            ),
            &[UNKNOWN],
            true,
        ),
        (
            "form: R2 without /Subtype",
            nested(DO, XOBJECT, &xobject(form_like, SQUARE)),
            &[ABSENT],
            true,
        ),
        (
            "form: R3",
            nested(&cat(&[TEXT, b"<48G5> Tj ET"]), FONT, HELV),
            &[HEX, TJ],
            false,
        ),
        (
            "form: R4",
            nested(&cat(&[RED, b"Foo "]), b"<<>>", b"null"),
            &["unknown operator Foo: skipped"],
            true,
        ),
        (
            "form: R5",
            nested(&cat(&[b"/G gs ", RED]), STATE, blend),
            &[MODE],
            true,
        ),
        // R3: the string in a `TJ` array, before another operator, without an operator, two strings.
        (
            "rp_hex_tj",
            page(
                &cat(&[TEXT, b"[(A) <4Z> (B)] TJ (C) Tj ET ", BLUE]),
                FONT,
                HELV,
            ),
            &[HEX, "operator ] skipped: operand not parsed"],
            false,
        ),
        (
            "hex before '",
            page(&cat(&[TEXT, b"<48G5> ' ET ", BLUE]), FONT, HELV),
            &[HEX, "operator ' skipped: operand not parsed"],
            false,
        ),
        // A space follows: a token that ends the stream is the class 2 note of a cut stream.
        (
            "hex at the end",
            page(&cat(&[TEXT, b"<48G5> "]), FONT, HELV),
            &[HEX],
            false,
        ),
        (
            "two hex before Tj",
            page(&cat(&[TEXT, b"<4G> <4H> Tj ET ", BLUE]), FONT, HELV),
            &[HEX, TJ],
            false,
        ),
        // R3: another operand beside the bad string (gs differs: measure `s1109_review`).
        (
            "hx_str_before",
            page(
                &cat(&[TEXT, b"(A) <48G5> Tj (AB) Tj ET ", BLUE]),
                FONT,
                HELV,
            ),
            &[HEX, TJ],
            false,
        ),
        (
            "hx_str_after",
            page(
                &cat(&[TEXT, b"<48G5> (A) Tj (AB) Tj ET ", BLUE]),
                FONT,
                HELV,
            ),
            &[HEX, TJ],
            false,
        ),
        // R4: a name of several operators, a name that starts as a number.
        (
            "rp_op_glued_fq",
            page(
                &cat(&[b"q 0 1 1 0 k 20 20 60 60 re fQ ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator fQ: skipped"],
            false,
        ),
        (
            "rp_op_pre_fill",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re fill n ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator fill: skipped"],
            false,
        ),
        (
            "rp_op_num_f",
            page(
                &cat(&[b"0 1 1 0 k 20 20 60 60 re 1f n ", BLUE]),
                b"<<>>",
                b"null",
            ),
            &["unknown operator 1f: skipped"],
            false,
        ),
        // R2: a stream with image keys, a stream without `/BBox`.
        (
            "rp_xsub_unk_image",
            page(
                &cat(&[b"q 50 0 0 50 20 20 cm /X Do Q ", BLUE]),
                XOBJECT,
                &xobject(
                    &format!("/Type /XObject /Subtype /Foo {IMAGE}"),
                    b"\x00\x80\xff\x40",
                ),
            ),
            &[UNKNOWN],
            false,
        ),
        (
            "rp_xsub_none_bare",
            page(&cat(&[DO, BLUE]), XOBJECT, &xobject("", SQUARE)),
            &[ABSENT],
            false,
        ),
        // R5: another text of the shared exit; drawn clamped since S1-172 D4 (measure
        // `s1172_main`, `ca_*`).
        (
            "/CA 2",
            page(
                &cat(&[b"/G gs ", RED, BLUE]),
                STATE,
                b"<< /Type /ExtGState /CA 2 >>",
            ),
            &["/CA"],
            true,
        ),
    ];
    assert_eq!(cases.len(), 33);
    let mut wrong = Vec::new();
    // Since brief S1-263 (P5-3) the unmeasured shapes (`false` below) are drawn too without the
    // stop variant, their notes kept: every case is drawn.
    for (name, pdf, texts, _measured) in &cases {
        let (outcome, _) = run(pdf);
        let noted = |text: &str, drawn: bool| {
            outcome.repairs.iter().any(|note| {
                note.code == "pdf.gs_repair"
                    && note.text.contains(text)
                    && outcome.drawn.contains(&note.text) == drawn
            })
        };
        let refusing = outcome.features.contains(&Feature::GsRepair);
        let other = outcome
            .repairs
            .iter()
            .any(|note| !outcome.drawn.contains(&note.text));
        let right = texts.iter().all(|text| noted(text, true)) && !refusing && !other;
        if !right {
            wrong.push(format!(
                "{name}: {:?} drawn {:?}",
                outcome.repairs, outcome.drawn
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A run of page 1 of `pdf` with the gs reading `gs`, with the stop variant `stop`.
fn run_gs(pdf: &[u8], gs: bool, stop: bool) -> (Outcome, Recorder) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open(bytes, &Limits::default())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = Recorder::default();
    let outcome = interpreter.run(&page, &mut sink).expect("a run");
    (outcome, sink)
}

/// T10 (brief S1-165, D9; measure `s1165_main`, `xs_img`, `xs_ps`): an XObject of an unknown
/// `/Subtype` without `/BBox`. With `/Width` and `/Height` it is drawn as an image under the gs
/// reading with a note that stops with the stop variant, and is skipped with its note without the
/// gs reading (refused before brief S1-263 P5-3); with none of `/Width`, `/Height`, `/BBox` it is
/// skipped with a drawn note naming the subtype, in both readings; with `/Width` only skipped with
/// its note. Catches (a) drawn without
/// the gs reading, (b) left refusing, partial keys swept in.
#[test]
fn unknown_subtype_xobjects_as_gs() {
    const UNKNOWN: &str = "XObject of unknown /Subtype: skipped";
    const AS_IMAGE: &str = "XObject of unknown /Subtype with /Width and /Height: drawn as an image";
    const PS: &str = "XObject of /Subtype /PS without /BBox, /Width and /Height: not drawn";
    let content = [b"q 50 0 0 50 20 20 cm /X Do Q ".as_slice(), BLUE].concat();
    let xobject = |dict: &str| {
        let data: &[u8] = b"\x00\x80\xff\x40";
        page(&content, XOBJECT, &stream(dict.as_bytes(), data))
    };
    let images = |sink: &Recorder| {
        sink.events
            .iter()
            .filter(|event| matches!(event, Event::Paint { kind: "image", .. }))
            .count()
    };
    let noted = |outcome: &Outcome, text: &str, drawn: bool| {
        outcome
            .repairs
            .iter()
            .any(|note| note.text.contains(text) && outcome.drawn.contains(&note.text) == drawn)
    };
    let refusing = |outcome: &Outcome| outcome.features.contains(&Feature::GsRepair);
    let mut wrong = Vec::new();
    let foo = xobject(&format!("/Type /XObject /Subtype /Foo {IMAGE}"));
    let (outcome, sink) = run_gs(&foo, true, false);
    if images(&sink) != 1 || !noted(&outcome, AS_IMAGE, true) || refusing(&outcome) {
        wrong.push(format!("/Foo, gs reading: {:?}", outcome.repairs));
    }
    let (outcome, _) = run_gs(&foo, true, true);
    if !outcome
        .repairs
        .iter()
        .any(|note| note.text == format!("{AS_IMAGE}{GS_STOP}"))
    {
        wrong.push(format!("/Foo, stop: {:?}", outcome.repairs));
    }
    let (outcome, sink) = run_gs(&foo, false, false);
    if images(&sink) != 0 || !noted(&outcome, UNKNOWN, true) || refusing(&outcome) {
        wrong.push(format!("/Foo, no gs reading: {:?}", outcome.repairs));
    }
    let ps = page(
        &content,
        XOBJECT,
        &stream(b"/Type /XObject /Subtype /PS", b"0 0 0 1 k 0 0 1 1 re f"),
    );
    for gs in [true, false] {
        let (outcome, sink) = run_gs(&ps, gs, false);
        if images(&sink) != 0 || !noted(&outcome, PS, true) || refusing(&outcome) {
            wrong.push(format!("/PS, gs reading {gs}: {:?}", outcome.repairs));
        }
    }
    let width = xobject("/Type /XObject /Subtype /Foo /Width 2 /BitsPerComponent 8");
    let (outcome, sink) = run_gs(&width, true, false);
    if images(&sink) != 0 || !noted(&outcome, UNKNOWN, true) || refusing(&outcome) {
        wrong.push(format!("/Width only: {:?}", outcome.repairs));
    }
    // In a text object the stop variant cuts there: no image, nothing after it (diff review P1
    // of S1-165, DR4, DR9).
    let in_text = page(
        &[b"BT /X Do ET ".as_slice(), BLUE].concat(),
        XOBJECT,
        &stream(
            format!("/Type /XObject /Subtype /Foo {IMAGE}").as_bytes(),
            b"\x00\x80\xff\x40",
        ),
    );
    let (outcome, sink) = run_gs(&in_text, true, true);
    let paints = sink
        .events
        .iter()
        .filter(|event| matches!(event, Event::Paint { .. }))
        .count();
    if paints != 0 {
        wrong.push(format!(
            "/Foo in a text object, stop: {:?}",
            outcome.repairs
        ));
    }
    // A `/Subtype` that is not a name is not measured: the repair of `main` (DR5, DR9).
    let number = xobject(&format!("/Type /XObject /Subtype 5 {IMAGE}"));
    let (outcome, sink) = run_gs(&number, true, false);
    if images(&sink) != 0 || !noted(&outcome, UNKNOWN, true) || refusing(&outcome) {
        wrong.push(format!("/Subtype 5: {:?}", outcome.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The fonts of the text shows of a page run, in order.
#[derive(Default)]
struct Shown(Vec<Arc<Font>>);

impl Sink for Shown {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind {
            self.0.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// A page whose font `/F` (object 5) has the descriptor 6 with the font program 7 under `key`,
/// as `case` of the generator of the measure `s1109_font`; `filter` `None`: the twin, a descriptor
/// without a program. The font is set twice.
fn font_page(font: &str, base: &str, key: &str, inner: &str, filter: Option<&str>) -> Vec<u8> {
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /{base} /Flags 32 /ItalicAngle 0 /Ascent 800 \
         /Descent -200 /CapHeight 700 /StemV 80 /FontBBox [-100 -200 1000 900]{} >>",
        if filter.is_some() {
            format!(" /{key} 7 0 R")
        } else {
            String::new()
        }
    );
    let program = stream(
        format!(
            "{inner}/Filter {} /Length1 380",
            filter.unwrap_or("/XXXDecode")
        )
        .as_bytes(),
        &b"not a font program ".repeat(20),
    );
    Page::new(
        b"0 0 0 1 k BT /F 24 Tf 10 40 Td (Hamburg) Tj /F 12 Tf (Hamburg) Tj ET",
        b"<< /Font << /F 5 0 R >> >>",
    )
    .size(200)
    .obj(
        5,
        format!("<< /Type /Font {font} /FontDescriptor 6 0 R >>").as_bytes(),
    )
    .obj(6, descriptor.as_bytes())
    .obj(7, &program)
    .bytes()
}

fn shown(pdf: &[u8]) -> (Outcome, Vec<Arc<Font>>) {
    let doc = open(pdf);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("an interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let mut sink = Shown::default();
    let outcome = interpreter.run(&page, &mut sink).expect("a run");
    (outcome, sink.0)
}

/// T5 (brief S1-109, D4), the half of `ifpdf-content`: a simple font whose program has one of the
/// six filters gs cannot decode (measure `s1109_font`) is loaded as its twin without a program,
/// with one drawn `pdf.gs_repair` note for the two `Tf`. A filter after a known one and another
/// unknown name keep the font embedded, without the note. Catches the predicate applied to a
/// filter that is not the first or not measured, and the note repeated per `Tf`. T1 of S1-155
/// (D2): a `/Type0` font whose CIDFont program has the filter is read as its twin without
/// `/FontFile2`; catches `type0` not taking the filter.
#[test]
fn font_program_with_an_undrawn_filter_is_read_as_not_embedded() {
    const NOTE: &str = "font program with filter /XXXDecode: read as not embedded";
    let simple = |subtype: &str, base: &str| {
        format!("/Subtype /{subtype} /BaseFont /{base} /Encoding /WinAnsiEncoding")
    };
    let unknown = "BCDEEE+Unknown-Regular";
    let truetype = simple("TrueType", unknown);
    let cases: [(&str, &str, &str, &str, &str, &str, bool); 6] = [
        (
            "tt_unk",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "/XXXDecode",
            true,
        ),
        (
            "tt_chain",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "[/XXXDecode /FlateDecode]",
            true,
        ),
        (
            "t1_helv",
            &simple("Type1", "Helvetica"),
            "Helvetica",
            "FontFile",
            "",
            "/XXXDecode",
            true,
        ),
        (
            "t1c_unk",
            &simple("Type1", unknown),
            unknown,
            "FontFile3",
            "/Subtype /Type1C ",
            "/XXXDecode",
            true,
        ),
        (
            "after a known filter",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "[/FlateDecode /XXXDecode]",
            false,
        ),
        (
            "/YYYDecode",
            &truetype,
            unknown,
            "FontFile2",
            "",
            "/YYYDecode",
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, font, base, key, inner, filter, moved) in cases {
        let (outcome, fonts) = shown(&font_page(font, base, key, inner, Some(filter)));
        let (twin, twin_fonts) = shown(&font_page(font, base, key, inner, None));
        let notes: Vec<_> = outcome
            .repairs
            .iter()
            .filter(|note| note.text.starts_with("font program with filter"))
            .collect();
        let first = fonts.first().expect("a text show");
        let twin_first = twin_fonts.first().expect("a text show");
        let right = if moved {
            notes.len() == 1
                && notes.iter().all(|note| note.text == NOTE)
                && outcome.drawn == [NOTE]
                && outcome.repairs.len() == twin.repairs.len() + 1
                && outcome.warnings == twin.warnings
                && outcome.features == twin.features
                && !first.embedded
                && first.substitute == twin_first.substitute
                && twin_first.substitute.is_some()
        } else {
            notes.is_empty() && first.embedded && first.substitute.is_none()
        };
        if !right {
            wrong.push(format!(
                "{name}: {:?} {:?} embedded {}",
                outcome.repairs, outcome.features, first.embedded
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // D2 of S1-155 (measures `s1155`, `s1155_cidf`): a `/Type0` font whose descendant has the
    // same stream is read as its twin without `/FontFile2`.
    let type0 = |program: bool, encoding: &str| {
        let file = if program { " /FontFile2 7 0 R" } else { "" };
        Page::new(
            b"BT /F 24 Tf 10 40 Td <00410042> Tj ET",
            b"<< /Font << /F 5 0 R >> >>",
        )
        .size(200)
        .obj(
            5,
            format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /Unknown /Encoding /{encoding} \
                 /DescendantFonts [8 0 R] >>"
            )
            .as_bytes(),
        )
        .obj(
            6,
            format!("<< /Type /FontDescriptor /FontName /Unknown /Flags 4{file} >>").as_bytes(),
        )
        .obj(
            7,
            &stream(
                b"/Filter /XXXDecode /Length1 380",
                &b"not a font program ".repeat(20),
            ),
        )
        .obj(
            8,
            b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Unknown /FontDescriptor 6 0 R \
              /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>",
        )
        .bytes()
    };
    let (outcome, fonts) = shown(&type0(true, "Identity-H"));
    let (twin, twin_fonts) = shown(&type0(false, "Identity-H"));
    let first = fonts.first().expect("a text show");
    let twin_first = twin_fonts.first().expect("a text show");
    assert!(!first.embedded);
    assert!(twin_first.substitute.is_some());
    assert_eq!(first.substitute, twin_first.substitute);
    assert_eq!(outcome.drawn, [NOTE]);
    assert_eq!(
        outcome.repairs.len(),
        twin.repairs.len() + 1,
        "{:?}",
        outcome.repairs
    );
    assert_eq!(outcome.warnings, twin.warnings);
    assert_eq!(outcome.features, twin.features);
    // The same font refused by CMap is not drawn with its program or without it: it keeps
    // `embedded`, and nothing is said of the filter. Catches the program read before the CMap.
    let (outcome, fonts) = shown(&type0(true, "Nope-H"));
    assert!(fonts.first().expect("a text show").embedded);
    assert!(outcome.drawn.is_empty(), "{:?}", outcome.drawn);
}

/// The operators of a page run: the name and the stream of the span, in order.
#[derive(Default)]
struct Operators(Vec<(Vec<u8>, StreamRef)>);

impl Sink for Operators {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.0.push((op.name.to_vec(), op.span.from.stream));
        Flow::Continue
    }
}

/// T7 (brief S1-109 P2, E1, E3): a page with a background fill and a print `Link` without `/AP`,
/// `/BS`, `/Border`, `/C` (`ln_plain` of measure `s1109_link`), run twice. The default
/// interpreter, the one of every consumer that checks, converts or edits, keeps
/// `annotation_synth` and sees no operator of the annotation; with
/// `set_viewer_appearances(true)` the feature is gone and the border is the seven operators
/// whose spans point to the annotation dictionary. Catches the border reaching a consumer that
/// keeps the default, and the switch read wrongly.
#[test]
fn link_border_is_run_only_with_viewer_appearances() {
    let pdf = annot("/Subtype /Link");
    let doc = open(&pdf);
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let link = StreamRef::Object(ObjId::new(5, 0));
    let run = |on: Option<bool>| {
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("an interpreter")
            .value;
        if let Some(on) = on {
            interpreter.set_viewer_appearances(on);
        }
        let mut sink = Operators::default();
        let outcome = interpreter.run(&page, &mut sink).expect("a run");
        let border: Vec<Vec<u8>> = sink
            .0
            .iter()
            .filter(|(_, stream)| *stream == link)
            .map(|(name, _)| name.clone())
            .collect();
        (
            outcome.features.contains(&Feature::AnnotationSynth),
            border,
            sink.0.len(),
        )
    };
    let (synth, border, content) = run(None);
    assert!(synth, "the default keeps annotation_synth");
    assert!(border.is_empty(), "the default runs {border:?}");
    assert_eq!(run(Some(false)), (true, Vec::new(), content));
    let (synth, border, all) = run(Some(true));
    assert!(!synth, "the border is drawn: no annotation_synth");
    let names: Vec<&[u8]> = border.iter().map(Vec::as_slice).collect();
    assert_eq!(names, [&b"q"[..], b"G", b"w", b"d", b"re", b"S", b"Q"]);
    assert_eq!(all, content + 7, "the page content runs the same");
}

/// T3 of brief S1-171 P1 (D1): a print `Square /C` without `/AP` keeps `annotation_synth` and
/// runs no operator of it with the viewer appearances off, as every consumer that checks,
/// converts or edits runs it; on, its own appearance runs in their place. Catches the builder
/// called with the switch off.
#[test]
fn own_appearance_is_run_only_with_viewer_appearances() {
    let pdf = annot("/Subtype /Square /C [1 0 0] /BS << /W 4 >>");
    let doc = open(&pdf);
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let square = StreamRef::Object(ObjId::new(5, 0));
    let run = |on: bool| {
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("an interpreter")
            .value;
        interpreter.set_viewer_appearances(on);
        let mut sink = Operators::default();
        let outcome = interpreter.run(&page, &mut sink).expect("a run");
        let own = sink
            .0
            .iter()
            .filter(|(_, stream)| *stream == square)
            .count();
        (outcome.features.contains(&Feature::AnnotationSynth), own)
    };
    assert_eq!(run(false), (true, 0), "off");
    let (synth, own) = run(true);
    assert!(!synth && own > 0, "on: {synth}, {own} operators");
}

/// S1-280 P3 M5, diff review (item 5): the interpreter's gs mode reaches the reading of a `Link`
/// style. A print `Link` without `/AP` with `/BS /S /U` runs in the gs mode what the `Link`
/// without `/S` runs, with no `pdf.by_standard` note, as gs 10.08 draws both the same (measure
/// `s1109_link`, `ln_bs_under`); outside it, other operators with the note (the bottom line, ISO
/// 32000-2 Table 168). Catches the mode not passed to `Annotation::own_appearance_read`.
#[test]
fn link_underline_follows_the_gs_mode() {
    let run = |style: &str, gs: bool| {
        let pdf = annot(&format!("/Subtype /Link /BS << /W 2 {style} >>"));
        let doc = open(&pdf);
        let page = doc.page(1).expect("page 1").expect("the page reads");
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("an interpreter")
            .value;
        interpreter.set_viewer_appearances(true);
        interpreter.set_gs_mode(gs);
        let mut sink = Operators::default();
        let outcome = interpreter.run(&page, &mut sink).expect("a run");
        let link = StreamRef::Object(ObjId::new(5, 0));
        sink.0.retain(|(_, stream)| *stream == link);
        let noted = (outcome.warnings.iter()).any(|note| note.code == "pdf.by_standard");
        (sink.0, noted)
    };
    let (solid, noted) = run("", true);
    assert!(!solid.is_empty() && !noted, "the solid frame: {solid:?}");
    assert_eq!(run("/S /U", true), (solid.clone(), false), "the gs mode");
    let (line, noted) = run("/S /U", false);
    assert!(line != solid && noted, "the standard: {line:?}, {noted}");
}

/// S1-280 P3 M5, T7 of brief S1-308 P1 (D6, D13–D16; measures `s308_loop`, `s308_kinds`): a value
/// of an annotation that refers to itself costs at most the annotation, not the page. `/CA`, `/ca`
/// and `/BM` are then read as absent, with the note of the key: the operators are those of the
/// annotation without it, but for a `/ca` a fill of the engine's own drawing would take: nothing.
/// Under `-dPDFSTOPONERROR` the page is drawn and refused. A null `/ca` is an absent key, noted
/// where gs differs, without a stop. A field whose parent's `/DA` loops is left to the reader.
/// Catches the loop refusing the run, a wrong picture, note or stop.
#[test]
fn a_looping_value_of_an_annotation_leaves_the_page() {
    const OWN: &str = "/Subtype /Square /IC [1 1 0] /C [1 0 0]";
    const AP: &str = "/Subtype /Square /AP << /N 7 0 R >>";
    const KID: &str = "/Subtype /Widget /FT /Tx /V (Abc) /MK << /BG [0 1 0] >>";
    let run = |version: &str, body: &str, keys: &str, stop: bool| {
        let mut pdf = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f", b"<< >>")
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .obj(
                5,
                format!("<< /Type /Annot {body} {keys} /Rect [40 40 160 160] /F 4 >>").as_bytes(),
            )
            .obj(6, b"6 0 R")
            .obj(7, &form(b"0 1 0 0 k 0 0 100 100 re f", None, b""))
            .obj(8, b"<< /FT /Tx /T (f) /Kids [5 0 R] /DA 6 0 R >>")
            .bytes();
        pdf[..8].copy_from_slice(format!("%PDF-{version}").as_bytes());
        let mut sink = Operators::default();
        let outcome = if stop {
            let doc =
                Document::open_gs_reading_stop(Bytes::from(pdf), &Limits::default(), Repair::off())
                    .expect("the file opens");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("an interpreter")
                .value;
            interpreter.set_gs_reading(true);
            interpreter.set_viewer_appearances(true);
            let page = doc.page(1).expect("page 1").expect("the page reads");
            interpreter.run(&page, &mut sink).expect("a run")
        } else {
            viewer_run(pdf, Force::default(), &mut sink)
        };
        let drawn: Vec<Vec<u8>> = (sink.0.into_iter())
            .filter(|(_, stream)| {
                [5, 7]
                    .map(|num| StreamRef::Object(ObjId::new(num, 0)))
                    .contains(stream)
            })
            .map(|(name, _)| name)
            .collect();
        let notes: Vec<(&str, String)> = (outcome.warnings.iter())
            .chain(&outcome.repairs)
            .map(|note| (note.code, note.text.clone()))
            .collect();
        let synth = outcome.features.contains(&Feature::AnnotationSynth);
        (drawn, synth, notes, outcome.refused)
    };
    let looped = |key: &str| {
        format!(
            "annotation /{key} refers to a reference chain that loops at object 6 0: read as no /{key}"
        )
    };
    let own = |key: &str, then: &str| {
        format!("annotation without /AP: /{key} refers to a reference chain that loops; {then}")
    };
    let ca = own("CA", "drawn opaque");
    let halted = own("ca", "drawn up to it, then the annotation ends");
    // The version, the annotation and the key; whether it is drawn, the note it gives.
    for (version, body, keys, drawn, code, text) in [
        ("2.0", AP, "/CA 6 0 R", true, "pdf.gs_repair", looped("CA")),
        ("2.0", AP, "/ca 6 0 R", true, "pdf.gs_repair", looped("ca")),
        ("2.0", AP, "/BM 6 0 R", true, "pdf.gs_repair", looped("BM")),
        ("2.0", OWN, "/BM 6 0 R", true, "pdf.gs_repair", looped("BM")),
        ("1.7", OWN, "/CA 6 0 R", true, "pdf.gs_repair", ca.clone()),
        ("1.7", OWN, "/ca 6 0 R", false, "pdf.gs_repair", halted),
        (
            "1.7",
            OWN,
            "/ca null",
            true,
            "pdf.by_standard",
            ANNOT_OWN_NULL_ALPHA.into(),
        ),
    ] {
        let (twin, synth, before, _) = run(version, body, "", false);
        assert!(!twin.is_empty() && !synth, "{version} {body}: {twin:?}");
        let (operators, synth, notes, refused) = run(version, body, keys, false);
        let expected = if drawn { twin } else { Vec::new() };
        assert_eq!((operators, synth), (expected, false), "{version} {keys}");
        let given: Vec<_> = (notes.into_iter())
            .filter(|note| !before.contains(note))
            .collect();
        assert_eq!(given, [(code, text)], "{version} {body} {keys}");
        assert!(refused.is_empty(), "{version} {keys}: {refused:?}");
    }
    let (twin, ..) = run("1.7", OWN, "", true);
    let (operators, _, _, refused) = run("1.7", OWN, "/CA 6 0 R", true);
    assert_eq!(operators, twin, "/CA under -dPDFSTOPONERROR");
    assert_eq!(refused, [format!("{ca}{GS_STOP}")]);
    let (operators, synth, ..) = run("1.7", KID, "/Parent 8 0 R", false);
    assert_eq!((operators.len(), synth), (0, true), "/DA of the parent");
}

/// T4 of brief S1-171 P1 (D5; measure `s1171_twins`, `ns_none`): a print annotation with an
/// appearance stream and no `/Subtype`, in a document with the gs reading, runs no operator of
/// the entry or of its appearance and gives exactly one note at its object, `pdf.gs_reading` with
/// the D5 text. Catches the run writing `WIDGET_NO_FIELD` for it.
#[test]
fn annotation_without_a_subtype_is_skipped_with_its_note() {
    let pdf = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f", b"<< >>")
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .obj(
            5,
            b"<< /Type /Annot /AP << /N 6 0 R >> /Rect [40 40 160 160] /F 4 >>",
        )
        .obj(6, &form(b"0 1 0 0 k 0 0 100 100 re f", None, b""))
        .bytes();
    let doc = Document::open_gs_reading(Bytes::from(pdf), &Limits::default(), Repair::off())
        .expect("the file opens");
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("an interpreter")
        .value;
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    let mut sink = Operators::default();
    let outcome = interpreter.run(&page, &mut sink).expect("a run");
    let (entry, form) = (ObjId::new(5, 0), ObjId::new(6, 0));
    assert!(
        sink.0.iter().all(
            |(_, stream)| ![StreamRef::Object(entry), StreamRef::Object(form)].contains(stream)
        ),
        "an operator of the entry ran"
    );
    let notes: Vec<(&str, &str)> = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|note| note.object == Some(entry))
        .map(|note| (note.code, note.text.as_str()))
        .collect();
    assert_eq!(notes, [("pdf.gs_reading", ifpdf_model::ANNOT_NO_SUBTYPE)]);
}

/// T2 (brief S1-156 P1, D3, D4; measures `s1156_bs`, `s1156_b0`): print `Link` pages without
/// `/AP`, `/BS 5` and `/BS 5 /Border [0 0 0]` (D4) and `/BS null` (D3), run with
/// `set_viewer_appearances(true)` on the document opened plainly and with
/// `open_gs_reading_stop`. D4: no operator of the annotation, no `annotation_synth`, the one
/// `pdf.gs_repair` note with `ANNOT_LINK_NO_STYLE` at the annotation, drawn when opened plainly,
/// refused with `GS_STOP` under the switch. D3: the seven operators of the border and one
/// `pdf.by_standard` note naming `/BS`, never refused. Catches the stop wired as
/// `annotation_synth` or drawn, the stop ending lost, the width-0 test taken before the builder
/// (the second page draws nothing either way: only its note shows it), and the D3 page refused.
/// S1-162 P1 (diff review DR1, DR2): `c_2` (`/C [1 0]`, D5 (b)) and `c_2_ap_m` (the same with
/// `/AP` referring to an undefined object, null by ISO 32000-2 §7.3.10; plainly opened only: the
/// switch refuses that `/AP` with the list) as the D4 rows, one note; `b_short` (`/Border [0 0]`,
/// D5 (c)): no operator, the one `pdf.gs_repair` note `ANNOT_LINK_BORDER_SHORT`, drawn, never
/// refused. Catches the model's `/C` repair kept beside the builder, the `Noted` arm not marking
/// the note drawn. S1-263 P1-5: `c_2_apn` (`/AP << /N … >>`) and `c_2_apr` (`/AP << /R … >>`) as
/// the D4 rows with `ANNOT_LINK_C_COUNT`. Catches the stop lost under the switch and the Link's
/// note lost to `NO_N`. Diff review P1-1: `r_cnull_b2` (`/AP << /R … >>`, `/C` null, `/Border
/// [0 0]`) keeps the `NO_N` arm of the base: drawn, one note, never refused. Catches the short
/// `/Border` repair taking the place of `NO_N`.
#[test]
fn link_style_stops_or_reads_null_as_absent() {
    #[derive(PartialEq, Clone, Copy)]
    enum Kind {
        /// Not drawn, the note of this text: drawn plain, refused under the switch.
        Stop(&'static str),
        Null,
        Short,
        /// The `NO_N` arm: the `/R` appearance drawn with its `pdf.content` note, never refused.
        NoN,
    }
    let link = ObjId::new(5, 0);
    let mut wrong = Vec::new();
    let both = &[false, true][..];
    let (no_style, c_count) = (
        Kind::Stop(ANNOT_LINK_NO_STYLE),
        Kind::Stop(ANNOT_LINK_C_COUNT),
    );
    for (case, body, kind, readings) in [
        ("bs_num", "/Subtype /Link /BS 5", no_style, both),
        (
            "b0_bs_num",
            "/Subtype /Link /BS 5 /Border [0 0 0]",
            no_style,
            both,
        ),
        ("bs_null", "/Subtype /Link /BS null", Kind::Null, both),
        ("c_2", "/Subtype /Link /C [1 0]", no_style, both),
        (
            "c_2_ap_m",
            "/Subtype /Link /C [1 0] /AP 99 0 R",
            no_style,
            &[false][..],
        ),
        // S1-263 P1-5 (measures `p1`, `p1g`): with `/AP`, `/N` or only `/R`, the Link's own note.
        (
            "c_2_apn",
            "/Subtype /Link /C [1 0] /AP << /N 7 0 R >>",
            c_count,
            both,
        ),
        (
            "c_2_apr",
            "/Subtype /Link /C [1 0] /AP << /R 7 0 R >>",
            c_count,
            both,
        ),
        ("b_short", "/Subtype /Link /Border [0 0]", Kind::Short, both),
        // S1-263 diff review P1-1: the short `/Border` repair yields to `NO_N` (drawn).
        (
            "r_cnull_b2",
            "/Subtype /Link /AP << /R 7 0 R >> /C null /Border [0 0]",
            Kind::NoN,
            both,
        ),
    ] {
        for &gs_stop in readings {
            let pdf = annot(body);
            let doc = if gs_stop {
                Document::open_gs_reading_stop(Bytes::from(pdf), &Limits::default(), Repair::off())
                    .expect("the file opens")
            } else {
                open(&pdf)
            };
            let page = doc.page(1).expect("page 1").expect("the page reads");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("an interpreter")
                .value;
            interpreter.set_viewer_appearances(true);
            let mut sink = Operators::default();
            let outcome = interpreter.run(&page, &mut sink).expect("a run");
            let border: Vec<&[u8]> = sink
                .0
                .iter()
                .filter(|(_, stream)| *stream == StreamRef::Object(link))
                .map(|(name, _)| name.as_slice())
                .collect();
            let synth = outcome.features.contains(&Feature::AnnotationSynth);
            let right = if kind == Kind::NoN {
                outcome.repairs.is_empty()
                    && outcome.refused.is_empty()
                    && outcome.drawn.len() == 1
                    && outcome
                        .drawn
                        .iter()
                        .all(|text| text.starts_with("annotation /AP without /N"))
            } else if kind == Kind::Short {
                let text = ANNOT_LINK_BORDER_SHORT.to_string();
                border.is_empty()
                    && !synth
                    && outcome.repairs.len() == 1
                    && outcome.repairs.iter().all(|note| {
                        note.code == "pdf.gs_repair"
                            && note.text == text
                            && note.object == Some(link)
                    })
                    && outcome.drawn == [text]
                    && outcome.refused.is_empty()
            } else if let Kind::Stop(base) = kind {
                let text = if gs_stop {
                    format!("{base}{GS_STOP}")
                } else {
                    base.to_string()
                };
                let (drawn, refused) = if gs_stop {
                    (Vec::new(), vec![text.clone()])
                } else {
                    (vec![text.clone()], Vec::new())
                };
                border.is_empty()
                    && !synth
                    && outcome.repairs.len() == 1
                    && outcome.repairs.iter().all(|note| {
                        note.code == "pdf.gs_repair"
                            && note.text == text
                            && note.object == Some(link)
                    })
                    && outcome.drawn == drawn
                    && outcome.refused == refused
            } else {
                let noted: Vec<_> = outcome
                    .warnings
                    .iter()
                    .filter(|note| note.code == "pdf.by_standard" && note.object == Some(link))
                    .collect();
                border == [&b"q"[..], b"G", b"w", b"d", b"re", b"S", b"Q"]
                    && !synth
                    && noted.len() == 1
                    && noted
                        .iter()
                        .all(|note| note.text.starts_with("/BS is null"))
                    && outcome.repairs.is_empty()
                    && outcome.refused.is_empty()
            };
            if !right {
                wrong.push(format!("{case} stop={gs_stop}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The `/Helv` fonts of measure `s1171_p2_twins` (`HELV`, `COUR` of its generator).
const P2_HELV: &str =
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
const P2_COUR: &str =
    "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>";

/// The run of one print annotation without `/AP` (`body`, object 5) with the viewer appearances
/// on and the gs reading, the page content `content` and resources `resources`, the catalog keys
/// `catalog`, objects 6… `more`: the outcome and the `/BaseFont` of every font shown.
fn own_text_run(
    body: &str,
    content: &[u8],
    resources: &str,
    catalog: &str,
    more: &[(u32, Vec<u8>)],
    force: Force,
) -> (Outcome, Vec<Vec<u8>>) {
    own_text_run_in(
        "40 40 160 160",
        body,
        content,
        resources,
        catalog,
        more,
        force,
    )
}

/// The run of page 1 of `pdf` with the viewer appearances on and the gs reading.
fn viewer_run<S: Sink>(pdf: Vec<u8>, force: Force, sink: &mut S) -> Outcome {
    let doc = Document::open_gs_reading(Bytes::from(pdf), &Limits::default(), Repair::off())
        .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_force(force);
    let page = doc.page(1).expect("page 1").expect("page");
    interpreter.run(&page, sink).expect("a run")
}

/// [`own_text_run`] with the `/Rect` `rect`.
fn own_text_run_in(
    rect: &str,
    body: &str,
    content: &[u8],
    resources: &str,
    catalog: &str,
    more: &[(u32, Vec<u8>)],
    force: Force,
) -> (Outcome, Vec<Vec<u8>>) {
    let pdf = Page::new(content, resources.as_bytes())
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .catalog_extra(catalog.as_bytes())
        .obj(
            5,
            format!("<< /Type /Annot {body} /Rect [{rect}] /F 4 >>").as_bytes(),
        )
        .objs(more)
        .bytes();
    let mut sink = Shown::default();
    let outcome = viewer_run(pdf, force, &mut sink);
    let names = sink
        .0
        .iter()
        .filter_map(|font| match font.value.dict()?.get(b"BaseFont")? {
            ifpdf_model::Object::Name(name) => Some(name.as_bytes().to_vec()),
            _ => None,
        })
        .collect();
    (outcome, names)
}

/// T6 of brief S1-171 P2 (E2, E10; measure `s1171_p2_twins`, the `pdfwrite` font names). The
/// `/DA` font: `ft_dr_std` and `wd_dr_std` show the Courier of `/AcroForm /DR` with no font note
/// (ISO 32000-2 12.7.4.3, the dictionary Table 177 `DA` names; gs reads another, A57); the T6
/// widget `wd_t6` and `ft_res_dr`, whose font is not in `/AcroForm /DR`, show the font of
/// `docs/research/29` §1.6.17, which gs took (the widget's `/DR` Courier; the page's Helvetica, the
/// annotation's `/DR` not read beside its `/Resources`). Run refusals: a `Highlight` under
/// `Force::opaque` (`-dNOTRANSPARENCY`, research/29 §5 item 10) and a `FreeText` text after a
/// hidden marked-content sequence left open (§5 item 8) give `annotation_synth`, and so does a
/// `/DA` font found nowhere whose name the engine map gives another font than Helvetica (gs measured
/// only on unmapped names, `t_nf_nope`, `t_nf_tiro`, `t_nf_helv`); each without its cause is drawn. Catches `/AcroForm /DR` not read or read after gs's order, in one branch only,
/// the `/DR` read beside `/Resources`, and a group or a text drawn where gs is not measured.
#[test]
fn own_text_font_by_the_standard_first() {
    let acro_cour = format!(" /AcroForm << /Fields [] /DR << /Font << /Helv {P2_COUR} >> >> >>");
    let page_helv = format!("<< /Font << /Helv {P2_HELV} >> >>");
    let back = b"0.2 0 0 0 k 0 0 200 200 re f ".as_slice();
    let widget = "/Subtype /Widget /FT /Tx /T (f) /V (Hello Hy) /DA (/Helv 12 Tf 1 0 0 rg) /Q 1";
    let font_notes = [
        ifpdf_model::ANNOT_OWN_FREETEXT_FONT,
        ifpdf_model::ANNOT_OWN_WIDGET_FONT,
    ];
    for (case, body, catalog, base) in [
        (
            "ft_dr_std",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /Contents (Hy) /Border [0 0 0]".to_string(),
            acro_cour.clone(),
            "Courier",
        ),
        (
            "wd_dr_std",
            format!("{widget} /DR << /Font << /Helv {P2_HELV} >> >>"),
            acro_cour.clone(),
            "Courier",
        ),
        (
            "wd_t6",
            format!("{widget} /DR << /Font << /Helv {P2_COUR} >> >>"),
            String::new(),
            "Courier",
        ),
        (
            "ft_res_dr",
            format!(
                "/Subtype /FreeText /DA (/Helv 12 Tf) /Contents (Hy) /Border [0 0 0] /Resources \
                 << /Font << /X {P2_HELV} >> >> /DR << /Font << /Helv {P2_COUR} >> >>"
            ),
            String::new(),
            "Helvetica",
        ),
    ] {
        let (outcome, names) =
            own_text_run(&body, back, &page_helv, &catalog, &[], Force::default());
        assert!(
            !outcome.features.contains(&Feature::AnnotationSynth),
            "{case}: drawn"
        );
        assert!(
            !names.is_empty() && names.iter().all(|name| name == base.as_bytes()),
            "{case}: {:?}",
            names
                .iter()
                .map(|name| String::from_utf8_lossy(name).into_owned())
                .collect::<Vec<_>>()
        );
        assert!(
            !outcome
                .warnings
                .iter()
                .any(|note| font_notes.contains(&note.text.as_str())),
            "{case}: {:?}",
            outcome.warnings
        );
    }
    let opaque = Force {
        opaque: true,
        ..Force::default()
    };
    let highlight = "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80] /C [0 0 1 0]";
    let freetext = format!(
        "/Subtype /FreeText /DA (/Helv 12 Tf) /Contents (Hy) /Border [0 0 0] /DR << /Font << \
         /Helv {P2_HELV} >> >>"
    );
    let hidden = b"/OC /L BDC 0.2 0 0 0 k 0 0 200 200 re f ".as_slice();
    let layer = " /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>";
    let properties = "<< /Properties << /L 6 0 R >> >>";
    let ocg = [(6, b"<< /Type /OCG /Name (Hidden) >>".to_vec())];
    for (case, body, content, resources, catalog, force, synth) in [
        (
            "hl_c",
            highlight,
            back,
            "<< >>",
            "",
            Force::default(),
            false,
        ),
        ("hl_c, opaque", highlight, back, "<< >>", "", opaque, true),
        (
            "ft_text",
            freetext.as_str(),
            back,
            "<< >>",
            layer,
            Force::default(),
            false,
        ),
        (
            "ft_text, hidden BDC",
            freetext.as_str(),
            hidden,
            properties,
            layer,
            Force::default(),
            true,
        ),
        (
            "ft_text, Courier found nowhere",
            "/Subtype /FreeText /DA (/Courier 12 Tf) /Contents (Hy) /Border [0 0 0]",
            back,
            "<< >>",
            "",
            Force::default(),
            true,
        ),
    ] {
        let more: &[(u32, Vec<u8>)] = if catalog.is_empty() { &[] } else { &ocg };
        let (outcome, _) = own_text_run(body, content, resources, catalog, more, force);
        assert_eq!(
            outcome.features.contains(&Feature::AnnotationSynth),
            synth,
            "{case}: {:?}",
            outcome.features
        );
    }
}

/// T7 of brief S1-179 P1 (D3, coordinator decision P1 (1)): above 45 pt the run draws own
/// appearance text only in a non-embedded font whose name the engine's font map holds (the outline
/// gauges are measured on map faces only, measures `s1179_p1`, `s1179_p1c`). A `0 Tf` widget of
/// height 80 (size 60, a limit the `/Rect` gate does not lower, `w_tf60_low`) is drawn in the
/// non-embedded `/Helvetica-Bold` of its `/DR`, and not drawn here in a non-embedded font of a
/// name outside the map, or in `/Helvetica-Bold` embedded (the program
/// `ifpdf-font/tests/fixtures/pdfetest-sans.ttf`). Catches the font class missing or inverted.
#[test]
fn own_text_above_45_pt_only_in_a_map_font() {
    let program = stream(
        b"",
        include_bytes!("../../ifpdf-font/tests/fixtures/pdfetest-sans.ttf"),
    );
    let descriptor = "<< /Type /FontDescriptor /FontName /Helvetica-Bold /Flags 32 /FontBBox \
                      [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight \
                      700 /StemV 80 /FontFile2 8 0 R >>";
    for (case, font, more, synth) in [
        (
            "Helvetica-Bold",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
            vec![],
            false,
        ),
        (
            "a name outside the map",
            "<< /Type /Font /Subtype /Type1 /BaseFont /NoSuchSans /Encoding /WinAnsiEncoding >>",
            vec![],
            true,
        ),
        (
            "Helvetica-Bold embedded",
            "<< /Type /Font /Subtype /TrueType /BaseFont /Helvetica-Bold /Encoding \
             /WinAnsiEncoding /FontDescriptor 7 0 R >>",
            vec![(7, descriptor.as_bytes().to_vec()), (8, program.clone())],
            true,
        ),
    ] {
        let more: Vec<(u32, Vec<u8>)> = [(6, font.as_bytes().to_vec())]
            .into_iter()
            .chain(more)
            .collect();
        let (outcome, _) = own_text_run_in(
            "40 40 160 120",
            "/Subtype /Widget /FT /Tx /T (f) /V (Hy) /DA (/HB 0 Tf 0 g) /DR << /Font << /HB 6 0 R \
             >> >>",
            b"0.2 0 0 0 k 0 0 200 200 re f ",
            "<< >>",
            "",
            &more,
            Force::default(),
        );
        assert_eq!(
            outcome.features.contains(&Feature::AnnotationSynth),
            synth,
            "{case}: {:?}",
            outcome.features
        );
    }
}

/// A sink whose glyph gauge answers the unbounded box the device answers for an outline frame it
/// does not fill (coordinator decision P1 (2), `ifpdf-render` `device/marked.rs` `REFUSED`).
#[derive(Default)]
struct Unbounded;

impl Sink for Unbounded {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, _: &Paint<'_>) -> Flow {
        Flow::Continue
    }

    fn marked(&mut self, _: &Arc<Font>, _: &[ifpdf_content::Glyph]) -> Option<[f64; 4]> {
        Some([
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::INFINITY,
        ])
    }
}

/// Diff review P1, DR3 (coordinator decision P1 (2)): a 12 pt widget in a map font is drawn when
/// the gauge measures nothing, and not drawn here when the gauge answers the unbounded box of a
/// refused frame, the same page. Catches the run's check of an unbounded gauge dropped.
#[test]
fn own_text_refused_by_an_unbounded_gauge() {
    let pdf = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f ", b"<< >>")
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .obj(
            5,
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (Hy) /DA (/HB 12 Tf 0 g) /DR \
              << /Font << /HB 6 0 R >> >> /Rect [40 40 160 120] /F 4 >>",
        )
        .obj(
            6,
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
        )
        .bytes();
    let doc = Document::open_gs_reading(Bytes::from(pdf), &Limits::default(), Repair::off())
        .expect("the file opens");
    for unbounded in [false, true] {
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(true);
        interpreter.set_viewer_appearances(true);
        let page = doc.page(1).expect("page 1").expect("page");
        let outcome = if unbounded {
            interpreter.run(&page, &mut Unbounded)
        } else {
            interpreter.run(&page, &mut Shown::default())
        }
        .expect("a run");
        assert_eq!(
            outcome.features.contains(&Feature::AnnotationSynth),
            unbounded,
            "unbounded {unbounded}: {:?}",
            outcome.features
        );
    }
}

/// T6 of brief S1-308 P1 (D3, D6, D8–D11; measures `s308_t0`, `s308b_t0`, `s308_wd`): what a
/// `Widget` without `/AP` draws by the keys of its `/Parent` chain and of the form, its notes and
/// its record. A field value gs does not show (`/V` of the parent alone; any `/V` of a widget
/// without its own `/FT`) leaves `annotation_synth` beside the `/MK` fill, unless the field is a
/// button or the value has no text. Catches a value lost in silence, a blank field left with the
/// record, the note of the mark or of `/Q 2` not given by the run, a wrong type passed by for the
/// `/DA` of the form, a font not found taken for a repair.
#[test]
fn a_widget_is_drawn_by_the_keys_of_its_field() {
    const MK: &str = "/MK << /BG [0 1 0] >>";
    const DA: &str = "/DA (/Helv 12 Tf 0 g)";
    let own = |keys: &str| format!("/FT /Tx {keys}");
    let up = |keys: &str| Some(format!("<< /T (f) /Kids [5 0 R] {keys} >>"));
    let (kid, text) = (format!("/V (Abc) {MK}"), own("/V (Abc)"));
    // The name, the keys of the widget, its parent, whether the form has a `/DA`; the fill and
    // the text drawn, the record, the codes of the notes.
    type Row<'a> = (
        &'a str,
        String,
        Option<String>,
        bool,
        [bool; 3],
        &'a [&'a str],
    );
    let (fill, shown, none) = ([true, false], [false, true], [false, false]);
    let with = |[fill, text]: [bool; 2], record: bool| [fill, text, record];
    let rows: [Row<'_>; 9] = [
        (
            "/V of the parent",
            own(MK),
            up("/FT /Tx /V (Abc)"),
            false,
            with(fill, true),
            &[],
        ),
        (
            "a kid's own /V, no own /FT",
            kid.clone(),
            up("/FT /Tx"),
            false,
            with(fill, true),
            &[],
        ),
        (
            "the same kid of a button",
            kid,
            up("/FT /Btn /V /Yes"),
            false,
            with(fill, false),
            &[],
        ),
        (
            "/V of the parent without text",
            MK.into(),
            up("/FT /Tx /V <FEFF>"),
            false,
            with(fill, false),
            &[],
        ),
        (
            "a marked value",
            own(&format!("/T (f) {DA} /V <FEFF0142>")),
            None,
            false,
            with(shown, false),
            &["pdf.by_standard"],
        ),
        (
            "/DA of the parent, a wrong type",
            text.clone(),
            up("/DA 5"),
            true,
            with(none, true),
            &[],
        ),
        (
            "/Q 2 of the parent",
            text,
            up(&format!("{DA} /Q 2")),
            false,
            with(shown, false),
            &["pdf.by_standard", "pdf.gs_repair"],
        ),
        ("no /DA", own(MK), up(""), false, with(fill, false), &[]),
        (
            "nothing to draw, the font not found",
            own("/T (f) /DA (/Nope 12 Tf 0 g)"),
            None,
            false,
            with(none, false),
            &["pdf.content"],
        ),
    ];
    for (name, keys, parent, form, drawn, codes) in rows {
        let link = parent.as_ref().map_or("", |_| "/Parent 6 0 R");
        let more: Vec<_> = parent
            .map(|body| (6, body.into_bytes()))
            .into_iter()
            .collect();
        let da = if form { DA } else { "" };
        let pdf = Page::new(b"", b"<< >>")
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .catalog_extra(
                format!(" /AcroForm << /Fields [] {da} /DR << /Font << /Helv {P2_HELV} >> >> >>")
                    .as_bytes(),
            )
            .obj(
                5,
                format!(
                    "<< /Type /Annot /Subtype /Widget {keys} {link} /Rect [40 40 160 160] /F 4 >>"
                )
                .as_bytes(),
            )
            .objs(&more)
            .bytes();
        let mut sink = Operators::default();
        let outcome = viewer_run(pdf, Force::default(), &mut sink);
        let ran = |operator: &[u8]| {
            (sink.0.iter()).any(|(name, stream)| {
                name == operator && *stream == StreamRef::Object(ObjId::new(5, 0))
            })
        };
        let record = outcome.features.contains(&Feature::AnnotationSynth);
        assert_eq!([ran(b"f"), ran(b"Tj"), record], drawn, "{name}");
        let given: std::collections::BTreeSet<&str> = (outcome.warnings.iter())
            .map(|note| note.code)
            .chain(outcome.repairs.iter().map(|_| "pdf.gs_repair"))
            .filter(|code| ["pdf.by_standard", "pdf.content", "pdf.gs_repair"].contains(code))
            .collect();
        assert!(given.iter().eq(codes.iter()), "{name}: {given:?}");
    }
}
