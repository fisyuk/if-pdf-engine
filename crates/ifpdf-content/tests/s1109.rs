//! Pages gs draws and the engine refused.
//!
//!
//!
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{
    ANNOT_NO_POLYGON_VERTICES, ANNOT_NO_VERTICES, Feature, Flow, Font, Force, Interpreter,
    Operator, Options, Outcome, Paint, PaintKind, Scope, Sink, StreamRef,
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
    // An appearance stream a body may name.
    .obj(
        7,
        &stream(
            b"/Type /XObject /Subtype /Form /BBox [0 0 120 120]",
            b"0 0 1 rg 0 0 120 120 re f",
        ),
    )
    .bytes()
}

/// The `an_` cases of the rows N1–N6 of both generators. `true`: gs draws nothing, silently, and
/// the page has no `annotation_synth`; `false`: a neighbour gs draws or reports, the feature
/// stays. Catches a shape made empty that gs draws and a measured shape left refusing. A
/// `PolyLine` without `/AP`, `/Path` and `/IC` whose `/Vertices` is absent, null, a number or of
/// an odd count is empty with the `ANNOT_NO_VERTICES` note (drawn, no refusal without the
/// switch); with `[]` or one point, and a `Polygon` without `/Vertices`, empty and silent; with
/// `/Path` synthesized as before; hidden by its `/OC` (§8.11.3.3) not drawn and no note, under
/// the switch too. With `/IC` as without it; a name item stops a `PolyLine`; a `Polygon` stops
/// with its own note on an odd count and a name item, and is empty with `[]` and with null (an
/// absent key, as `/C` of an `Underline`, `/Name` of a `Stamp`; a `Widget` whose `/T` refers to a
/// missing object is one without a field). Catches a shape in the wrong row, `/Path` ignored,
/// `/IC` still excluding, the item scan skipped, the `Polygon` text wrong, and the stop noted for
/// a hidden annotation.
///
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
        // The shapes of `s1145_polyline` and two not measured.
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
        // `/IC` no longer excludes; a name or a string, as a value or an item, stops; a
        // `Polygon` stops by its own note.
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
        // Any item that is no number.
        (
            "sh_vx_line_null",
            "/Subtype /PolyLine /Vertices [50 50 null 60 100 150] /C [1 0 0]",
            true,
        ),
        (
            "sh_vx_line_dict",
            "/Subtype /PolyLine /Vertices [50 50 << >> 60 100 150] /C [1 0 0]",
            true,
        ),
        (
            "sh_vx_ygon_arr",
            "/Subtype /Polygon /Vertices [50 50 [1] 60 100 150] /C [1 0 0]",
            true,
        ),
        (
            "sh_vx_ygon_bool",
            "/Subtype /Polygon /Vertices [50 50 true 60 100 150] /C [1 0 0]",
            true,
        ),
        (
            "v_pg_vempty",
            "/Subtype /Polygon /Vertices [] /C [1 0 0]",
            true,
        ),
        ("an_ink_nogeo_plain", "/Subtype /Ink", true),
        // Null, or a missing object, is an absent key.
        (
            "k_ul_c_n",
            "/Subtype /Underline /QuadPoints [40 120 160 120 40 100 160 100] /C null",
            true,
        ),
        ("k_st_name_n", "/Subtype /Stamp /C [1 0 0] /Name null", true),
        (
            "k_wd_t_m",
            "/Subtype /Widget /FT /Tx /T 99 0 R /MK << /BG [0 1 0] >>",
            true,
        ),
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
    // 2 of N1, 3 of N2, 35 by the tails, 26 named, 20 of N6.
    assert_eq!(cases.len(), 90);
    //
    let noted = [
        ("an_polyline_nogeo_b0", ANNOT_NO_VERTICES),
        ("pl_vnull", ANNOT_NO_VERTICES),
        ("pl_vnum", ANNOT_NO_VERTICES),
        ("pl_vodd", ANNOT_NO_VERTICES),
        ("pl_ic", ANNOT_NO_VERTICES),
        ("v_pl_vname", ANNOT_NO_VERTICES),
        ("v_pl_vitem", ANNOT_NO_VERTICES),
        ("sh_vx_line_null", ANNOT_NO_VERTICES),
        ("sh_vx_line_dict", ANNOT_NO_VERTICES),
        ("sh_vx_ygon_arr", ANNOT_NO_POLYGON_VERTICES),
        ("sh_vx_ygon_bool", ANNOT_NO_POLYGON_VERTICES),
        ("k_wd_t_m", ifpdf_model::WIDGET_NO_FIELD),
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
    // `oc_pl_off`: the group off by `/D /OFF`, under the switch.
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

/// `sq_ic_c2` (a drawing that ends in a stop) on a switched-off `/OC`, viewer appearances on,
/// under `open_gs_reading_stop`: not drawn, no note, no stop, no `pdf.by_standard` note. Catches a
/// drawing-then-stop counted as drawn when hidden.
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

/// The repairs R1–R5. `true`: a case gs draws as the engine does: the note stays, with today's
/// text, and is a drawn one. The form rows of R1, R2 (both XObject sites), R4, R5 are drawn.
/// Catches the switch made too wide: a nested stream for R3, the `TJ` array, another operator,
/// another operand, a held note lost at the end of the stream, two held notes moved as one, a token
/// gs executes in parts, an image-like stream, the shared exit of the ExtGState keys.
///
///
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
        // The five kinds inside a form XObject: R1, R2, R4, R5 are drawn in every stream
        // kind; R3 keeps its page-level gate.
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
        // R3: another operand beside the bad string.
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
        //
        //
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
    //
    //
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

/// An XObject of an unknown `/Subtype` without `/BBox`. With `/Width` and `/Height` it is drawn as
/// an image under the gs reading with a note that stops with the stop variant, and is skipped with
/// its note without the gs reading; with none of `/Width`, `/Height`, `/BBox` it is skipped with a
/// drawn note naming the subtype, in both readings; with `/Width` only skipped with its note.
/// Catches (a) drawn without the gs reading, (b) left refusing, partial keys swept in.
///
///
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
    // In a text object the stop variant cuts there: no image, nothing after it.
    //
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
struct Shown(Vec<Arc<Font>>, bool);

impl Sink for Shown {
    /// Whether an unknown CMap has its stand-in, as in the render.
    fn draws_broken_cmaps(&self) -> bool {
        self.1
    }
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind {
            self.0.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// The font is set twice.
///
///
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

/// T5, the half of `ifpdf-content`: a simple font whose program has one of the six filters gs
/// cannot decode is loaded as its twin without a program, with one drawn `pdf.gs_repair` note for
/// the two `Tf`. A filter after a known one and another unknown name keep the font embedded,
/// without the note. Catches the predicate applied to a filter that is not the first or not
/// measured, and the note repeated per `Tf`. A `/Type0` font whose CIDFont program has the filter
/// is read as its twin without `/FontFile2`; catches `type0` not taking the filter.
///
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
    // A `/Type0` font whose descendant has the same stream is read as its twin without
    // `/FontFile2`.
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

/// A page with a background fill and a print `Link` without `/AP`, `/BS`, `/Border`, `/C`, run
/// twice. The default interpreter, the one of every consumer that checks, converts or edits,
/// keeps `annotation_synth` and sees no operator of the annotation; with
/// `set_viewer_appearances(true)` the feature is gone and the border is the seven operators
/// whose spans point to the annotation dictionary. Catches the border reaching a consumer that
/// keeps the default, and the switch read wrongly.
///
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

/// A print `Square /C` without `/AP` keeps `annotation_synth` and runs no operator of it with
/// the viewer appearances off, as every consumer that checks, converts or edits runs it; on,
/// its own appearance runs in their place. Catches the builder called with the switch off.
///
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

/// The interpreter's gs mode reaches the reading of a `Link` style. A print `Link` without `/AP`
/// with `/BS /S /U` runs in the gs mode what the `Link` without `/S` runs, with no
/// `pdf.by_standard` note, as gs 10.08 draws both the same; outside it, other operators with the
/// note (the bottom line, ISO 32000-2 Table 168). Catches the mode not passed to
/// `Annotation::own_appearance_read`.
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

/// The modes and the groups that a run meets.
#[derive(Default)]
struct Modes(Vec<String>);

impl Sink for Modes {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.0.push(String::from_utf8_lossy(op.name).into_owned());
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        self.0.push(format!("{:?} {:?}", state.blend, state.alpha));
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Form { group, caller, .. } = scope {
            self.0
                .push(format!("{} {:?}", group.is_some(), caller.blend));
        }
        Flow::Continue
    }
}

/// gs reads no `/BM` of an annotation, so in the gs mode a stream, an own drawing and the border of
/// a `Link` run as without the key, by the standard they do not; and an appearance's own isolated
/// group, for which gs composes no page, announces nothing. Catches the rule missing in one of the
/// branches.
#[test]
fn a_blend_mode_of_an_annotation_follows_the_gs_mode() {
    let run = |body: &str, gs: bool| {
        let form = form(
            b"0 0 50 50 re f",
            None,
            b" /Group << /S /Transparency /I true >>",
        );
        let pdf = Page::new(b"", b"<< >>")
            .page_extra(b" /Annots [5 0 R]")
            .obj(
                5,
                format!("<< /Type /Annot /Rect [10 10 60 60] /F 4 {body} >>").as_bytes(),
            )
            .obj(7, &form)
            .bytes();
        let doc = open(&pdf);
        let page = doc.page(1).expect("page 1").expect("the page reads");
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("an interpreter")
            .value;
        interpreter.set_viewer_appearances(true);
        interpreter.set_gs_mode(gs);
        let mut sink = Modes::default();
        let outcome = interpreter.run(&page, &mut sink).expect("a run");
        let composes = outcome.features.contains(&Feature::AnnotationComposes);
        (sink.0, composes)
    };
    for body in [
        "/Subtype /Square /AP << /N 7 0 R >>",
        "/Subtype /Square /C [1 0 0]",
        "/Subtype /Link /C [1 0 0]",
    ] {
        let keyed = format!("{body} /BM /Multiply");
        let (plain, composes) = run(body, true);
        assert!(!plain.is_empty() && !composes, "{body}");
        assert_eq!(run(&keyed, true), (plain, false), "{body}: the gs mode");
        assert_ne!(
            run(&keyed, false).0,
            run(body, false).0,
            "{body}: the standard"
        );
    }
    assert!(run("/Subtype /Square /AP << /N 7 0 R >>", false).1);
}

/// A value of an annotation that refers to itself costs at most the annotation, not the page.
/// `/CA`, `/ca` and `/BM` are then read as absent, with the note of the key: the operators are
/// those of the annotation without it, but for a `/ca` a fill of the engine's own drawing would
/// take: nothing. Under `-dPDFSTOPONERROR` the page is drawn and refused. A null `/ca` is an
/// absent key, noted where gs differs, without a stop. A field whose parent's `/DA` loops is left
/// to the reader. Catches the loop refusing the run, a wrong picture, note or stop.
///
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
    // The own drawing up to the key, then the stop; a key outside the table costs the annotation,
    // not the page.
    const POLYGON: &str = "/Subtype /Polygon /IC [1 1 0] /Vertices [50 50 150 60 100 150]";
    const FIELD: &str = "/Subtype /Widget /FT /Tx /T (f) /MK << /BG [0 1 0] >>";
    let end = "drawn up to it, then the annotation ends";
    for (body, keys, key) in [
        (POLYGON, "/C 6 0 R", "C"),
        (FIELD, "/V 6 0 R", "V"),
        (FIELD, "/DA (/Helv 12 Tf) /V (Hy) /Parent 6 0 R", "Parent"),
    ] {
        let (twin, ..) = run("1.7", body, "", false);
        let (operators, synth, notes, _) = run("1.7", body, keys, false);
        assert!(!twin.is_empty() && !synth, "{keys}: {notes:?}");
        assert_eq!(operators, twin, "{keys}");
        assert!(
            notes.contains(&("pdf.gs_repair", own(key, end))),
            "{keys}: {notes:?}"
        );
    }
    let (operators, synth, notes, _) = run("1.7", "/Subtype /Popup", "/Open 6 0 R", false);
    assert_eq!((operators.len(), synth), (0, false), "/Open: {notes:?}");
    assert!(notes.contains(&("pdf.gs_repair", own("Open", end))));
    let (operators, synth, ..) = run("1.7", POLYGON, "/C [1 0 0] /BS 6 0 R", false);
    assert_eq!((operators.len(), synth), (0, true), "/BS of a Polygon");
    let (operators, synth, ..) = run("1.7", KID, "/Parent 8 0 R", false);
    assert_eq!((operators.len(), synth), (0, true), "/DA of the parent");
}

/// A print annotation with an appearance stream and no `/Subtype`, in a document with the gs
/// reading, runs no operator of the entry or of its appearance and gives exactly one note at its
/// object, `pdf.gs_reading` with the D5 text. Catches the run writing `WIDGET_NO_FIELD` for it.
///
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

/// Print `Link` pages without `/AP`, `/BS 5` and `/BS 5 /Border [0 0 0]` (D4) and `/BS null`
/// (D3), run with `set_viewer_appearances(true)` on the document opened plainly and with
/// `open_gs_reading_stop`. D4: no operator of the annotation, no `annotation_synth`, the one
/// `pdf.gs_repair` note with `ANNOT_LINK_NO_STYLE` at the annotation, drawn when opened plainly,
/// refused with `GS_STOP` under the switch. D3: the seven operators of the border and one
/// `pdf.by_standard` note naming `/BS`, never refused. Catches the stop wired as
/// `annotation_synth` or drawn, the stop ending lost, the width-0 test taken before the builder
/// (the second page draws nothing either way: only its note shows it), and the D3 page refused.
/// `c_2` (`/C [1 0]`, D5 (b)) and `c_2_ap_m` (the same with `/AP` referring to an undefined
/// object, null by ISO 32000-2 §7.3.10; plainly opened only: the switch refuses that `/AP` with
/// the list) as the D4 rows, one note; `b_short` (`/Border [0 0]`, D5 (c)): no operator, the one
/// `pdf.gs_repair` note `ANNOT_LINK_BORDER_SHORT`, drawn, never refused. Catches the model's `/C`
/// repair kept beside the builder, the `Noted` arm not marking the note drawn. `c_2_apn` (`/AP <<
/// /N … >>`) and `c_2_apr` (`/AP << /R … >>`) as the D4 rows with `ANNOT_LINK_C_COUNT`. Catches
/// the stop lost under the switch and the Link's note lost to `NO_N`. `r_cnull_b2` (`/AP << /R … >>`,
/// `/C` null, `/Border [0 0]`) keeps the `NO_N` arm of the base: drawn, one note, never refused.
/// Catches the short `/Border` repair taking the place of `NO_N`.
///
///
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
        // With `/AP`, `/N` or only `/R`, the Link's own note.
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
        // The short `/Border` repair yields to `NO_N` (drawn).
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

//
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
    let mut sink = Shown(Vec::new(), true);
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

/// No refusal of the run: a `/DA` font found nowhere whose name the engine map gives a face is that
/// face, with the font note (measure `s316_shapes`, `sh_nm_*`); a `Highlight` under `Force::opaque`
/// and a `FreeText` after a hidden marked-content sequence left open are run. Catches `/AcroForm
/// /DR` not read or read after gs's order, in one branch only, the `/DR` read beside `/Resources`,
/// and Helvetica in the place of a face.
///
///
///
///
///
///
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
        ("hl_c, opaque", highlight, back, "<< >>", "", opaque, false),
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
            false,
        ),
        (
            "ft_text, Courier found nowhere",
            "/Subtype /FreeText /DA (/Courier 12 Tf) /Contents (Hy) /Border [0 0 0]",
            back,
            "<< >>",
            "",
            Force::default(),
            false,
        ),
        // A Type 0 font of an unknown CMap.
        (
            "ft_text, Courier of an unknown CMap",
            "/Subtype /FreeText /DA (/Courier 12 Tf) /Contents (Hy) /Border [0 0 0]",
            back,
            "<< /Font << /Courier << /Type /Font /Subtype /Type0 /BaseFont /Foo /Encoding /Nope \
             /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Foo /CIDSystemInfo \
             << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >> >> >>",
            "",
            Force::default(),
            false,
        ),
    ] {
        let more: &[(u32, Vec<u8>)] = if catalog.is_empty() { &[] } else { &ocg };
        let (outcome, names) = own_text_run(body, content, resources, catalog, more, force);
        assert_eq!(
            outcome.features.contains(&Feature::AnnotationSynth),
            synth,
            "{case}: {:?}",
            outcome.features
        );
        if body.contains("/Courier") {
            assert!(
                !names.is_empty() && names.iter().all(|name| name == b"Courier"),
                "{case}: {names:?}"
            );
            assert!(
                (outcome.repairs.iter()).any(|repair| match resources.contains("/Nope") {
                    true => repair
                        .text
                        .contains("drawn with the standard font of its name"),
                    false => font_notes.contains(&repair.text.as_str()),
                }),
                "{case}: {:?}",
                outcome.repairs
            );
        }
    }
}

/// A gauge whose box is 0.9 of the size, and the text shows of a run: the size, the matrix of the
/// first glyph.
#[derive(Default)]
struct Linear(Vec<(f64, [f64; 6])>);

impl Sink for Linear {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { glyphs, .. } = &paint.kind {
            let matrix = glyphs[0].matrix.expect("a place").exact;
            self.0.push((paint.state.text.size, matrix));
        }
        Flow::Continue
    }
    fn marked(&mut self, _: &Arc<Font>, glyphs: &[ifpdf_content::Glyph]) -> Option<[f64; 4]> {
        let size = f64::from(glyphs[0].gs.expect("a place").matrix[3]).abs();
        assert!(size <= 970.0, "a gauge above 97 pt: {size}");
        Some([0.0, -0.9 * size, size, 0.0])
    }
}

/// A `FreeText` in a font outside the font map, under `Tz` 200, stands by h = 0.9 · |size| below
/// the top line at 158 at every size, with one note above 97 pt; in a Type 3 font, which has no
/// gauge, too (measure `s381_review`).
#[test]
fn own_text_stands_by_its_height_at_every_size() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /NoSuchSans /Encoding /WinAnsiEncoding >>";
    let type3 = type3_font("0 0 750 900");
    let sizes = [52.0, 97.0, 300.0, -300.0].map(|size| (font, size));
    for (font, size) in sizes.into_iter().chain([(type3.as_str(), 98.0)]) {
        let annot = format!(
            "<< /Type /Annot /Subtype /FreeText /DA (200 Tz /F {size} Tf) /Contents (H\\rH) /Border \
             [0 0 0] /Rect [40 40 160 160] /F 4 >>"
        );
        let pdf = Page::new(b"", format!("<< /Font << /F {font} >> >>").as_bytes())
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .obj(5, annot.as_bytes())
            .obj(6, &stream(b"", b""))
            .bytes();
        let mut sink = Linear::default();
        let outcome = viewer_run(pdf, Force::default(), &mut sink);
        let notes: Vec<_> = (outcome.warnings.iter())
            .filter(|note| note.code == "pdf.by_standard")
            .map(|note| note.text.contains("text above 97 points"))
            .collect();
        assert_eq!(
            notes,
            vec![true; usize::from(size != 52.0 && size != 97.0)],
            "{size}"
        );
        let h = 0.9 * f64::abs(size);
        assert_eq!(sink.0.len(), 2, "{size}");
        for ((shown, matrix), lines) in sink.0.iter().zip([1.0, 2.0]) {
            assert_eq!(*shown, size);
            let y = 158.0 - lines * h;
            assert!(
                (matrix[5] - y).abs() < 1e-3,
                "{size}: {} and not {y}",
                matrix[5]
            );
        }
    }
}

/// The text of a `FreeText` whose `/DA` has a size of zero, beside an operator the engine does not
/// know and an `sc` of three operands: 12 points, or 0.75 of the height of a low `/Rect`, and one
/// note for each.
#[test]
fn a_size_of_zero_is_noted_beside_the_other_notes() {
    for (rect, size) in [("40 40 160 160", 12.0), ("40 40 160 50", 7.5)] {
        let annot = format!(
            "<< /Type /Annot /Subtype /FreeText /DA (/Helv 0 Tf 1 0 0 sc foo) /Contents (Hy) \
             /Border [0 0 0] /Rect [{rect}] /F 4 >>"
        );
        let pdf = Page::new(b"", format!("<< /Font << /Helv {P2_HELV} >> >>").as_bytes())
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .obj(5, annot.as_bytes())
            .bytes();
        let mut sink = Linear::default();
        let outcome = viewer_run(pdf, Force::default(), &mut sink);
        let sizes: Vec<f64> = sink.0.iter().map(|(size, _)| *size).collect();
        assert_eq!(sizes, [size], "{rect}");
        for text in [
            "a font size of zero in /DA is auto-size",
            ifpdf_model::ANNOT_OWN_DA_LAST_GRAY,
            ifpdf_model::ANNOT_OWN_FREETEXT_DA,
        ] {
            let count = (outcome.warnings.iter().map(|note| note.text.as_str()))
                .chain(outcome.repairs.iter().map(|repair| repair.text.as_str()))
                .filter(|noted| noted.contains(text))
                .count();
            assert_eq!(
                count, 1,
                "{rect}: {text}: {:?} {:?}",
                outcome.warnings, outcome.repairs
            );
        }
    }
}

/// The font of a text show, the codes and the place of the first glyph.
type Piece = (String, Vec<u32>, [f64; 2]);

/// The text shows of a run; each font of the engine has another width, "Hy" of a Type 0 font marks
/// nothing, else 0.9 of the size.
#[derive(Default)]
struct Pieces(Vec<Piece>);

impl Pieces {
    fn name(font: &Font) -> String {
        match font.value.dict().and_then(|dict| dict.get(b"BaseFont")) {
            Some(ifpdf_model::Object::Name(name)) => {
                String::from_utf8_lossy(name.as_bytes()).into_owned()
            }
            _ => String::new(),
        }
    }
}

impl Sink for Pieces {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, glyphs, .. } = &paint.kind {
            let at = glyphs[0].matrix.expect("a place").exact;
            let codes = glyphs.iter().map(|glyph| glyph.code).collect();
            self.0.push((Self::name(font), codes, [at[4], at[5]]));
        }
        Flow::Continue
    }
    fn width(&mut self, font: &Arc<Font>, code: u32, _: bool) -> Option<f64> {
        Some(match Self::name(font).as_str() {
            "ZapfDingbats" => 800.0,
            _ if code >= 128 => 700.0,
            _ => 500.0,
        })
    }
    fn marked(&mut self, font: &Arc<Font>, glyphs: &[ifpdf_content::Glyph]) -> Option<[f64; 4]> {
        let size = f64::from(glyphs[0].gs.expect("a place").matrix[3]).abs();
        (Self::name(font) != "Sub").then_some([0.0, -0.9 * size, size, 0.0])
    }
}

/// The run of the annotation `keys` with the font `font` as `/F` of the page, object 6 `map`.
fn pieces(keys: &str, font: &str, map: &[u8]) -> (Vec<Piece>, Outcome) {
    pieces_in("", keys, font, map)
}

/// [`pieces`] with the entries `catalog` of the catalog.
fn pieces_in(catalog: &str, keys: &str, font: &str, map: &[u8]) -> (Vec<Piece>, Outcome) {
    let resources = format!("<< /Font << /F {font} >> >>");
    let pdf = Page::new(b"", resources.as_bytes())
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .catalog_extra(catalog.as_bytes())
        .obj(
            5,
            format!("<< /Type /Annot {keys} /Rect [40 40 160 160] /F 4 >>").as_bytes(),
        )
        .objs(&[(6, stream(b"", map))])
        .bytes();
    let mut sink = Pieces::default();
    let outcome = viewer_run(pdf, Force::default(), &mut sink);
    (sink.0, outcome)
}

/// A text in several fonts is one show for each run of one font, in reading order, each where the
/// advances of the codes before it end. The starts are those of the widths of [`Pieces`] at 10
/// points: H and y 5, a space of the font 5 and `3 Tw`, U+0416 7, U+2713 8, U+6F22 10 by `/DW`. A
/// space the font has not is that of the Liberation face, and h is that of its "Hy" where the font
/// marks nothing; under vertical writing neither.
#[test]
fn a_text_in_several_faces_goes_on_where_each_ends() {
    let moved = |outcome: &Outcome| {
        (outcome.warnings.iter())
            .filter(|note| note.text.contains("is shown in another face"))
            .count()
    };
    let synth = |outcome: &Outcome| outcome.features.contains(&Feature::AnnotationSynth);
    let near = |found: &[Piece], wanted: &[(&str, Vec<u32>, [f64; 2])], name: &str| {
        let shape = |(font, codes, _): &Piece| (font.clone(), codes.clone());
        assert_eq!(
            found.iter().map(shape).collect::<Vec<_>>(),
            (wanted.iter())
                .map(|(font, codes, _)| (font.to_string(), codes.clone()))
                .collect::<Vec<_>>(),
            "{name}"
        );
        for ((_, _, at), (font, _, to)) in found.iter().zip(wanted) {
            let off = f64::max((at[0] - to[0]).abs(), (at[1] - to[1]).abs());
            assert!(off < 1e-3, "{name}, {font}: {at:?} and not {to:?}");
        }
    };
    let field = |more: &str| {
        let keys = format!(
            "/Subtype /Widget /FT /Tx /T (f) /Q 2 /DA (/F 10 Tf 3 Tw 0 g) \
             /V <FEFF0048002004160020007900202713 0020 6F22{more}>"
        );
        pieces(&keys, P2_HELV, b"")
    };
    let cjk = ifpdf_content::cmap::load_predefined("UniJIS-UTF16-H")
        .expect("the CMap")
        .expect("reads")
        .mapped(&[0x6F, 0x22])
        .expect("a CID");
    // The ends: 158 - (5 + 8 + 7 + 8 + 5 + 8 + 8 + 8 + 10); y 40 + (120 - 9) / 2 + (9 + 6) / 10.
    let text = [
        ("Helvetica", vec![0x48, 0x20], [91.0, 97.0]),
        ("Helvetica", vec![128 + 0x16], [104.0, 97.0]),
        ("Helvetica", vec![0x20, 0x79, 0x20], [111.0, 97.0]),
        ("ZapfDingbats", vec![], [132.0, 97.0]),
        ("Helvetica", vec![0x20], [140.0, 97.0]),
        ("PDFECJKSans-Regular", vec![cjk], [148.0, 97.0]),
    ];
    let (mut found, outcome) = field("");
    // The place of a sign in its font is that of the table.
    let sign = std::mem::take(&mut found[3].1);
    assert!(sign.len() == 1 && sign[0] >= 128, "{sign:?}");
    near(&found, &text, "several faces");
    assert_eq!((moved(&outcome), synth(&outcome)), (1, false));

    // U+FFFD and a syllable the CJK face has only a CID for.
    let (mut found, outcome) = field("FFFDBDC1");
    found[3].1.clear();
    near(&found, &text, "two characters no face has");
    assert_eq!((moved(&outcome), synth(&outcome)), (1, true));

    let type0 = |cmap: &str, unicode: &str| {
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Sub /Encoding /{cmap} {unicode} \
             /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Sub /CIDSystemInfo \
             << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 600 >>] >>"
        )
    };
    let map = b"1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange \
                <0001> <0003> <0041> endbfrange";
    let note = "/Subtype /FreeText /Border [0 0 0] /DA (/F 10 Tf 0 g) \
                /Contents <FEFF004100200042000D0043>";
    let (found, outcome) = pieces(note, &type0("Identity-H", "/ToUnicode 6 0 R"), map);
    let lines = [
        ("Sub", vec![1], [42.0, 149.0]),
        ("Helvetica", vec![160], [48.0, 149.0]),
        ("Sub", vec![2], [55.0, 149.0]),
        ("Sub", vec![3], [42.0, 140.0]),
    ];
    near(&found, &lines, "a space of another face");
    assert_eq!((moved(&outcome), synth(&outcome)), (0, false));

    let (found, outcome) = pieces(note, &type0("Identity-V", ""), map);
    let own = found.iter().all(|(font, ..)| font == "Sub");
    assert!(own, "vertical: {found:?}");
    assert_eq!((moved(&outcome), synth(&outcome)), (0, true));
}

/// A text that changes the font at each character is a piece for each, which counts in the memory
/// of the run before it is made. Catches the pieces outside the limits: the text of 40,000 bytes
/// itself is far below them.
#[test]
fn the_pieces_of_a_text_in_two_faces_are_bounded() {
    let run = |pairs: usize| {
        let text = "00410416".repeat(pairs);
        let widget = format!("/Subtype /Widget /FT /Tx /T (f) /DA (/F 12 Tf 0 g) /V <FEFF{text}>");
        let catalog = format!(" /AcroForm << /Fields [] /DR << /Font << /F {P2_HELV} >> >> >>");
        limited(annots_page(&[widget], &catalog, &[]), |limits| {
            limits.held = 1 << 21;
        })
    };
    let (shows, _) = run(10).expect("twenty pieces");
    assert_eq!(shows, 20);
    let error = run(10_000).expect_err("the pieces");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit);
}

/// A sink whose glyph gauge answers the unbounded box of a gauge that failed (`ifpdf-render`
/// `device/marked.rs` `REFUSED`).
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

/// After a hidden marked-content sequence left open the graphics of an own appearance are painted
/// as after a closed one, its text and an appearance stream are not, and nothing is recorded as
/// not drawn; the annotation after it is hidden or not by the same rule. Under `-dNOTRANSPARENCY`
/// a `Highlight` is strokes without a group. Catches all hidden or all shown, the state not put
/// back, the refusal left in place.
///
#[test]
fn own_graphics_after_an_open_hidden_sequence() {
    #[derive(Default)]
    struct Paints(Vec<(Option<ObjId>, bool, bool, bool)>);
    impl Sink for Paints {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            let stream = match paint.spans[0].from.stream {
                StreamRef::Object(id) => Some(id),
                _ => None,
            };
            let text = matches!(paint.kind, PaintKind::Text { .. });
            let stroke = matches!(paint.kind, PaintKind::Path { stroke: true, .. });
            self.0.push((stream, paint.visible, text, stroke));
            Flow::Continue
        }
    }
    let run = |bodies: [&str; 2], end: &str, force: Force| {
        let content = format!("/OC /L BDC 0 g 0 0 10 10 re f {end}");
        let annot = |body: &str| {
            format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>").into_bytes()
        };
        let pdf = Page::new(content.as_bytes(), b"<< /Properties << /L 6 0 R >> >>")
            .size(200)
            .page_extra(b" /Annots [5 0 R 8 0 R]")
            .catalog_extra(b" /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>")
            .obj(5, &annot(bodies[0]))
            .obj(6, b"<< /Type /OCG /Name (Hidden) >>")
            .obj(7, &form(b"0 1 0 0 k 0 0 100 100 re f", None, b""))
            .obj(8, &annot(bodies[1]))
            .bytes();
        let mut sink = Paints::default();
        let outcome = viewer_run(pdf, force, &mut sink);
        let shown = |num: u32| -> Vec<(bool, bool)> {
            (sink.0.iter())
                .filter(|(stream, visible, ..)| *stream == Some(ObjId::new(num, 0)) && *visible)
                .map(|(_, _, text, stroke)| (*text, *stroke))
                .collect()
        };
        assert!(
            !outcome.features.contains(&Feature::AnnotationSynth),
            "{bodies:?} {end}: {:?}",
            outcome.features
        );
        ([shown(5), shown(7), shown(8)], outcome)
    };
    let square = "/Subtype /Square /C [1 0 0] /IC [0 0 1]";
    let freetext = "/Subtype /FreeText /DA (/Helv 12 Tf) /C [1 1 0] /Contents (Hy) /BS << /W 2 >>";
    let widget = "/Subtype /Widget /FT /Tx /T (f) /DA (/Helv 12 Tf 0 g) /V (Hy) \
                  /MK << /BG [0 1 0] /BC [1 0 0] >>";
    let stamp = "/Subtype /Stamp /AP << /N 7 0 R >>";
    for body in [square, freetext, widget] {
        let ([own, stream, _], _) = run([body, stamp], "", Force::default());
        let ([twin, twin_stream, _], _) = run([body, stamp], "EMC", Force::default());
        assert!(!twin.is_empty() && !twin_stream.is_empty(), "{body}");
        let graphics: Vec<_> = twin.into_iter().filter(|(text, _)| !text).collect();
        assert!(!graphics.is_empty(), "{body}");
        assert_eq!((own, stream), (graphics, Vec::new()), "{body}");
    }
    let highlight = "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80 50 70 150 70 50 \
                     50 150 50] /C [1 1 0]";
    let opaque = Force {
        opaque: true,
        ..Force::default()
    };
    let ([strokes, ..], outcome) = run([highlight, stamp], "EMC", opaque);
    assert_eq!(strokes, [(false, true); 2], "a stroke per quadrilateral");
    assert!(!outcome.features.contains(&Feature::FormGroup));
}

/// A 12 pt widget in a map font is drawn when the gauge measures nothing, and not drawn here
/// when the gauge answers the unbounded box of a refused frame, the same page. Catches the run's
/// check of an unbounded gauge dropped.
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

/// What a `Widget` without `/AP` draws by the keys of its `/Parent` chain and of the form, its
/// notes and its record. A field value gs does not show (`/V` of the chain alone; any `/V` of a
/// widget without its own `/FT`) is drawn as an own one, unless the field is a button or the value
/// has no text; one that is no string leaves `annotation_synth` beside the `/MK` fill. Catches a
/// value or a character (D9) lost in silence, a value drawn without its note, a chain read up to
/// the parent alone or without an end, a blank field left with the record, the note of the mark or
/// of `/Q 2` not given by the run, a wrong type passed by for the `/DA` of the form, a font not
/// found taken for a repair. The value of a password field, its flag and its value own or
/// inherited, is left out with a note that does not hold it (ISO 32000-2 Table 231), the `/MK`
/// stays; the same bit of a `/Ch` field has no meaning.
///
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
    let both = [true, true];
    let with = |[fill, text]: [bool; 2], record: bool| [fill, text, record];
    let rows: [Row<'_>; 17] = [
        (
            "/V of the parent",
            own(MK),
            up("/FT /Tx /V (Abc)"),
            false,
            with(both, false),
            &["pdf.by_standard"],
        ),
        (
            "/V and /FT of the grandparent, no /MK",
            String::new(),
            up(&format!("/Parent << /FT /Ch /V (Abc) {DA} >>")),
            false,
            with(shown, false),
            &["pdf.by_standard"],
        ),
        (
            "/V of the parent, an array",
            own(MK),
            up("/V [(Abc)]"),
            false,
            with(fill, true),
            &[],
        ),
        (
            "a parent of itself, no /V",
            own(MK),
            up("/Parent 6 0 R"),
            false,
            with(fill, false),
            &[],
        ),
        (
            "a kid's own /V, no own /FT",
            kid.clone(),
            up("/FT /Tx"),
            false,
            with(both, false),
            &["pdf.by_standard"],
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
            own(&format!("/T (f) {DA} /V <FEFF004120AC>")),
            None,
            false,
            with(shown, false),
            &["pdf.by_standard"],
        ),
        (
            "a marked value with a character in no code",
            own(&format!("/T (f) {DA} /V <FEFF0041BDC1>")),
            None,
            false,
            with(shown, true),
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
        (
            "a password",
            own(&format!("/T (f) /Ff 8192 /Q 2 {DA} /V (Abc) {MK}")),
            None,
            false,
            with(fill, false),
            &["pdf.by_standard"],
        ),
        (
            "a password by the parent, no /MK",
            own(&format!("{DA} /V (Abc)")),
            up("/Ff 8192"),
            false,
            with(none, false),
            &["pdf.by_standard", "pdf.gs_repair"],
        ),
        (
            "the password of the parent",
            format!("/Ff 8192 {MK}"),
            up("/FT /Tx /V <FEFF0041>"),
            false,
            with(fill, false),
            &["pdf.by_standard"],
        ),
        (
            "the bit of a password in a choice",
            format!("/FT /Ch /T (f) /Ff 8192 {DA} /V (Abc)"),
            None,
            false,
            with(shown, false),
            &[],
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

/// `/ToUnicode` is inverted once per font and run, its work and memory from the limits of the run.
/// A map of 50,000 pieces under 100 widgets with 2,000 characters is drawn under the default
/// limits, where a scan per lookup or an inversion per annotation passes them; under 5,000 items
/// one growing range of 496 runs is drawn, and 15 of them, each at its own first two bytes, are a
/// limit though the file holds 15 entries (a map of more than 2^20 codes, 16 such entries, does
/// not load). Catches the map outside the budget or charged by its entries.
#[test]
fn a_tounicode_is_inverted_once_within_the_limits() {
    let page = |entries: &str, values: &[String]| {
        let map = format!(
            "1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange {entries} endcmap"
        );
        let kids: String = (0..values.len())
            .map(|i| format!("{} 0 R ", 10 + i))
            .collect();
        let widgets: Vec<_> = (values.iter().zip(10u32..))
            .map(|(value, number)| {
                let body = format!(
                    "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /DA (/F 12 Tf 0 g) \
                     /V <FEFF{value}> /Rect [40 40 160 160] /F 4 >>"
                );
                (number, body.into_bytes())
            })
            .collect();
        Page::new(b"", b"<< >>")
            .size(200)
            .page_extra(format!(" /Annots [{kids}]").as_bytes())
            .catalog_extra(b" /AcroForm << /Fields [] /DR << /Font << /F 5 0 R >> >> >>")
            .obj(
                5,
                b"<< /Type /Font /Subtype /Type0 /BaseFont /F /Encoding 8 0 R /ToUnicode 7 0 R \
                  /DescendantFonts [6 0 R] >>",
            )
            .obj(
                6,
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /F /CIDSystemInfo \
                  << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>",
            )
            .obj(7, &stream(b"", map.as_bytes()))
            .obj(
                8,
                &stream(
                    b"/Type /CMap /CMapName /C",
                    b"1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange \
                      1 begincidrange <00000000> <0000FFFF> 0 endcidrange endcmap",
                ),
            )
            .objs(&widgets)
            .bytes()
    };
    let run = |pdf: Vec<u8>, items: Option<usize>| {
        let doc = Document::open(Bytes::from(pdf), &Limits::default()).expect("the file opens");
        let mut options = Options::default();
        if let Some(items) = items {
            options.limits.items = items;
        }
        let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
        interpreter.set_viewer_appearances(true);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut sink = Operators::default();
        let outcome = interpreter.run(&page, &mut sink)?;
        assert!(!outcome.features.contains(&Feature::AnnotationSynth));
        let shows = sink.0.iter().filter(|(name, _)| name == b"Tj").count();
        Ok::<usize, ifpdf_model::Error>(shows)
    };
    let chars: String = (0..50_000)
        .map(|i| format!("<{i:08X}> <{:04X}> ", 0x20 + i % 0xD000))
        .collect();
    let values: Vec<String> = (0..100)
        .map(|w| {
            (0..20)
                .map(|i| format!("{:04X}", 0xB000 + 20 * w + i))
                .collect()
        })
        .collect();
    let shown = run(
        page(&format!("50000 beginbfchar {chars} endbfchar"), &values),
        None,
    );
    assert_eq!(shown.expect("the default limits"), 100);

    let range = |count: u32| {
        let entries: String = (0..count)
            .map(|i| format!("<{i:04X}0000> <{i:04X}FFFF> <0080> "))
            .collect();
        page(
            &format!("{count} beginbfrange {entries} endbfrange"),
            &["0041".into()],
        )
    };
    assert_eq!(run(range(1), Some(5_000)).expect("one entry"), 1);
    let error = run(range(15), Some(5_000)).expect_err("7,440 runs");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit);
}

/// The run of page 1 of `pdf` with the viewer appearances on under the limits `set` changes: the
/// `Tj` operators run and the outcome.
fn limited(
    pdf: Vec<u8>,
    set: impl Fn(&mut ifpdf_content::Limits),
) -> Result<(usize, Outcome), ifpdf_model::Error> {
    let doc = Document::open(Bytes::from(pdf), &Limits::default()).expect("the file opens");
    let mut options = Options::default();
    set(&mut options.limits);
    let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    interpreter.set_viewer_appearances(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = Operators::default();
    let outcome = interpreter.run(&page, &mut sink)?;
    let shows = sink.0.iter().filter(|(name, _)| name == b"Tj").count();
    Ok((shows, outcome))
}

/// A page of the annotations `bodies` (objects from 100 on), the catalog keys `catalog` and the
/// objects `more`.
fn annots_page(bodies: &[String], catalog: &str, more: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let kids: String = (0..bodies.len())
        .map(|index| format!("{} 0 R ", 100 + index))
        .collect();
    let annots: Vec<_> = (bodies.iter().zip(100u32..))
        .map(|(body, number)| {
            let body = format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
            (number, body.into_bytes())
        })
        .collect();
    Page::new(b"", b"<< >>")
        .size(200)
        .page_extra(format!(" /Annots [{kids}]").as_bytes())
        .catalog_extra(catalog.as_bytes())
        .objs(more)
        .objs(&annots)
        .bytes()
}

/// The `/Differences` of the font of 50 marked fields, direct in a direct `/DR` or behind a
/// reference, are parsed once per run and their items charged. Catches a font of a direct `/DR`
/// read again for each text (200,000 items), and a parse outside the limits.
///
#[test]
fn the_font_of_a_direct_dr_is_read_once() {
    let names = "/A ".repeat(4_000);
    let widget = "/Subtype /Widget /FT /Tx /T (f) /DA (/F 12 Tf 0 g) /V <FEFF0041>";
    let page = |array: &str| {
        let catalog = format!(
            " /AcroForm << /Fields [] /DR << /Font << /F << /Type /Font /Subtype /Type1 /BaseFont \
             /Helvetica /Encoding << /Differences {array} >> >> >> >> >>"
        );
        let more = (5, format!("[0 {names}]").into_bytes());
        annots_page(&vec![widget.to_string(); 50], &catalog, &[more])
    };
    for array in [format!("[0 {names}]"), "5 0 R".into()] {
        let run = |items: usize| limited(page(&array), |limits| limits.items = items);
        let (shows, outcome) = run(20_000).expect("one parse");
        assert_eq!(shows, 50);
        assert!(!outcome.features.contains(&Feature::AnnotationSynth));
        let error = run(4_000).expect_err("the items of the array");
        assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit);
    }
}

/// The object of a Type 3 font whose "H" and "y" are the stream 6, with the `/FontBBox` `bbox`.
fn type3_font(bbox: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [{bbox}] /FontMatrix [0.001 0 0 0.001 0 0] \
         /CharProcs << /a 6 0 R >> /Encoding << /Differences [72 /a 121 /a] >> /FirstChar 72 \
         /LastChar 72 /Widths [1000] /Resources << >> >>"
    )
}

/// The glyph description that gives the height of a Type 3 font is read once per font, and its
/// bytes, blanks too, are lexed ones, on every way out: at the operator, at the end of the data, at
/// a string that does not end. Catches the description read again for each text (50 fields), and a
/// scan outside the limits.
#[test]
fn the_glyph_of_a_type3_height_is_read_once_within_the_limits() {
    const BLANKS: usize = 50_000;
    let blanks = " ".repeat(BLANKS);
    let page = |tail: &str| {
        let widget = "/Subtype /Widget /FT /Tx /T (f) /DA (/F 12 Tf 0 g) /V (A)";
        let catalog = " /AcroForm << /Fields [] /DR << /Font << /F 7 0 R >> >> >>";
        let more = [
            (6, stream(b"", format!("{blanks}{tail}").as_bytes())),
            (7, type3_font("0 0 750 750").into_bytes()),
        ];
        annots_page(&vec![widget.to_string(); 50], catalog, &more)
    };
    for tail in ["1000 0 0 0 750 750 d1", "", "(open"] {
        let run = |bytes: usize| limited(page(tail), |limits| limits.bytes = bytes as u64);
        let (shows, _) = run(3 * BLANKS).expect("the two glyphs once");
        assert_eq!(shows, 50, "{tail}");
        let error = run(BLANKS).expect_err("the blanks of the second glyph");
        assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit, "{tail}");
    }
}

/// A text of 2,000 lines in a Type 3 font whose height is of 300 digits. Far below 1 each line step
/// has 300 decimals, and the content counts in the limit of memory before it is written. Catches a
/// content of a size no limit knows.
///
#[test]
fn the_content_of_a_type3_text_is_bounded() {
    let zeros = "0".repeat(300);
    let page = |bbox: &str| {
        let lines = "A\\n".repeat(2_000);
        let widget =
            format!("/Subtype /Widget /FT /Tx /Ff 4096 /T (f) /DA (/F 12 Tf 0 g) /V ({lines})");
        let catalog = " /AcroForm << /Fields [] /DR << /Font << /F 7 0 R >> >> >>";
        let more = [(6, stream(b"", b"")), (7, type3_font(bbox).into_bytes())];
        annots_page(&[widget], catalog, &more)
    };
    let run = |bbox: &str, held: usize| limited(page(bbox), |limits| limits.held = held);
    let (shows, outcome) = run("0 0 1 1000000", 1 << 21).expect("a height of 12,000 points");
    assert_eq!(shows, 2_000);
    assert!(!(outcome.warnings.iter()).any(|note| note.code == "pdf.by_standard"));
    // A height that is not finite.
    let (shows, outcome) = run(&format!("0 0 1 1{zeros}"), 1 << 21).expect("no height");
    assert_eq!(shows, 0);
    assert!(outcome.features.contains(&Feature::AnnotationSynth));
    let small = format!("0 0 1 0.{zeros}1");
    let (shows, _) = run(&small, 1 << 21).expect("a content of 700,000 bytes");
    assert_eq!(shows, 2_000);
    let error = run(&small, 1 << 19).expect_err("the content");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit);
}

/// What 50 annotations read again of one array or string of 2,000 items, or of one `/Parent` chain
/// of 60 fields, is charged as it is read, and the numbers written, of 300 digits each, count in
/// the memory. Catches work or memory that grows by the data of the file outside the limits.
///
#[test]
fn what_own_appearances_share_is_charged_each_time() {
    const M: usize = 2_000;
    const N: usize = 50;
    let text = "a".repeat(M);
    let numbers = "1 ".repeat(M);
    let field = "/Subtype /Widget /T (f) /DA (/Helv 12 Tf 0 g)";
    let chain = |number: u32| match number {
        64 => "<< /T (f) /FT /Tx /V (a) >>".to_string(),
        _ => format!("<< /T (f) /Parent {} 0 R >>", number + 1),
    };
    let one = |body: String| vec![(5, body.into_bytes())];
    let rows = [
        (
            "/C",
            "/Subtype /Square /C 5 0 R".into(),
            one(format!("[{numbers}]")),
        ),
        (
            "/D",
            "/Subtype /Square /C [1 0 0] /BS << /S /D /D 5 0 R >>".into(),
            one(format!("[{numbers}]")),
        ),
        (
            "/Vertices",
            "/Subtype /Polygon /C [1 0 0] /Vertices 5 0 R".into(),
            one(format!("[{numbers} /Name]")),
        ),
        (
            "/InkList",
            "/Subtype /Ink /C [1 0 0] /InkList 5 0 R".into(),
            one(format!("[{}]", "[1 1 2 2]".repeat(M))),
        ),
        (
            "/DA",
            "/Subtype /FreeText /Contents (a) /DA 5 0 R".into(),
            one(format!("({} 0 g)", " ".repeat(M))),
        ),
        (
            "/Contents",
            "/Subtype /FreeText /DA (0 g) /Contents 5 0 R".into(),
            one(format!("({text})")),
        ),
        (
            "/V of the parent",
            format!("{field} /Parent 5 0 R"),
            one(format!("<< /T (f) /FT /Tx /V ({text}) >>")),
        ),
        (
            "the chain",
            format!("{field} /FT /Tx /Parent 5 0 R"),
            (5..505)
                .map(|number| (number, chain(number).into_bytes()))
                .collect(),
        ),
    ];
    for (name, keys, more) in rows {
        // The levels are fewer than the items, so the annotations are more.
        let count = if name == "the chain" { 10 * N } else { N };
        let page = annots_page(&vec![keys; count], "", &more);
        let run = |items: usize| limited(page.clone(), |limits| limits.items = items);
        run(2_000_000).expect(name);
        // Its walks for `/V`, `/Q`, `/Ff` and the font of `/DA` are 61 levels each.
        let limit = if name == "the chain" { 100_000 } else { 40_000 };
        let error = run(limit).expect_err(name);
        assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit, "{name}");
    }
    let ink = "/Subtype /Ink /C [1 0 0] /InkList [5 0 R]".to_string();
    let more = [
        (5, format!("[{}]", "6 0 R ".repeat(M)).into_bytes()),
        (6, format!("0.{}1", "0".repeat(300)).into_bytes()),
    ];
    let page = annots_page(&vec![ink; N], "", &more);
    let run = |held: usize| limited(page.clone(), |limits| limits.held = held);
    run(1 << 27).expect("30 MB of numbers, twice");
    let error = run(1 << 24).expect_err("the numbers written");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit);
}

/// The fill colour of each `Tj` and the stroke colour of each `S`: the operator, the family of the
/// space and the components.
#[derive(Default)]
struct Colours(Vec<(&'static str, &'static str, Vec<f64>)>);

impl Sink for Colours {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let (name, color) = match op.name {
            b"Tj" => ("Tj", &op.state.fill),
            b"S" => ("S", &op.state.stroke),
            _ => return Flow::Continue,
        };
        self.0
            .push((name, color.space.family(), color.components.to_vec()));
        Flow::Continue
    }
}

/// A named space of a `/DA` is that of `/ColorSpace` where the font is looked up, the fill of the
/// text and the strokes of the border of a `FreeText`; without `scn` in its initial colour (ISO
/// 32000-2 Table 73). A name not found, a `/Pattern` space and another number of components leave
/// the annotation out with its record. Catches a space looked up in one of the places only, the
/// border left black, and a colour drawn for a space that is not there.
///
#[test]
fn a_named_space_of_a_da_colours_the_text_and_the_lines() {
    const SEP: &str = "[/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                       /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>]";
    let free =
        |da: &str| format!("/Subtype /FreeText /Border [0 0 2] /Contents (H) /DA (/H 20 Tf {da})");
    let widget = |da: &str| format!("/Subtype /Widget /FT /Tx /T (f) /V (H) /DA (/H 20 Tf {da})");
    let spaces = format!("/ColorSpace << /S {SEP} /P /Pattern >> /Pattern << /U 6 0 R >>");
    let uncolored = stream(
        b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /Resources << >>",
        b"0 0 2 4 re f",
    );
    let form = format!(" /AcroForm << /Fields [] /DR << {spaces} >> >>");
    let own = format!(" /DR << {spaces} >>");
    let spot = |value: f64| ("Separation", vec![value]);
    let run = |keys: String, catalog: &str| {
        let mut sink = Colours::default();
        let outcome = viewer_run(
            annots_page(&[keys], catalog, &[(6, uncolored.clone())]),
            Force::default(),
            &mut sink,
        );
        let left = outcome.features.contains(&Feature::AnnotationSynth);
        (
            sink.0,
            outcome.features.contains(&Feature::Separation),
            left,
        )
    };
    for (name, keys, catalog, lines, (family, values)) in [
        ("/DR", free("/S cs 0.5 scn"), form.as_str(), true, spot(0.5)),
        ("own", free("/S cs 0.5 scn") + &own, "", true, spot(0.5)),
        ("initial", free("0 g /S cs"), &form, true, spot(1.0)),
        ("widget", widget("/S cs 1 sc"), &form, false, spot(1.0)),
        (
            "own widget",
            widget("/S cs 1 sc") + &own,
            "",
            false,
            spot(1.0),
        ),
        (
            "a later k",
            free("/S cs 1 scn 0 1 0 0 k"),
            "",
            true,
            ("DeviceCMYK", vec![0.0, 1.0, 0.0, 0.0]),
        ),
    ] {
        let mut want = vec![("Tj", family, values.clone())];
        if lines {
            want.insert(0, ("S", family, values));
        }
        let spot = family == "Separation";
        assert_eq!(run(keys, catalog), (want, spot, false), "{name}");
    }
    for (name, da) in [
        ("no such name", "/Nope cs 1 scn"),
        ("the space /Pattern", "/P cs"),
        ("/Pattern", "/Pattern cs"),
        // An uncoloured pattern without an underlying space (8.7.3.3), its space written both ways.
        ("uncoloured, a named space", "/P cs /U scn"),
        ("uncoloured, /Pattern", "/Pattern cs /U scn"),
        // `ft_da_devicen`: a family is no space by its name alone (ISO 32000-2 Table 73).
        ("/DeviceN", "/DeviceN cs 1 sc"),
        ("two components", "/S cs 1 1 scn"),
    ] {
        for keys in [free(da), widget(da)] {
            assert_eq!(run(keys, &form), (Vec::new(), false, true), "{name}");
        }
    }
}

/// 50 widgets in one colour space of 100,000 bytes and one font of as many, both direct in the
/// direct `/DR`, are drawn from one parse of each. Catches a render that holds a copy of either
/// for each annotation (5 MB).
#[test]
fn a_render_holds_no_copy_of_the_resources_of_a_direct_dr() {
    const LONG: usize = 100_000;
    let long = "a".repeat(LONG);
    let widget = "/Subtype /Widget /FT /Tx /T (f) /DA (/F 12 Tf /S cs 1 sc) /V (A)";
    let catalog = format!(
        " /AcroForm << /Fields [] /DR << /ColorSpace << /S [/Indexed /DeviceRGB 255 ({long})] >> \
         /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Long ({long}) >> >> >> >>"
    );
    let page = annots_page(&vec![widget.to_string(); 50], &catalog, &[]);
    let (shows, outcome) = limited(page, |limits| limits.held = 10 * LONG).expect("drawn");
    assert_eq!(shows, 50);
    assert!(!outcome.features.contains(&Feature::AnnotationSynth));
}

/// A comb field has each character in the middle of its cell. The cells are 120 / 12 = 10 wide, a
/// letter 5, U+0416 7 of the stand-in face; y is that of a line, 97.
#[test]
fn a_comb_field_has_a_character_in_each_cell() {
    const COMB: &str = "/Ff 16777216";
    let field = |keys: &str| {
        let state = if keys.contains("/DA") {
            ""
        } else {
            "/DA (/F 10 Tf 0 g)"
        };
        let keys = format!("/Subtype /Widget /T (f) {state} {keys}");
        pieces(&keys, P2_HELV, b"")
    };
    // But for the one note of every widget without `/AP`.
    let notes = |outcome: &Outcome| -> Vec<(&'static str, String)> {
        (outcome.warnings.iter())
            .filter(|note| note.code != "pdf.gs_reading")
            .map(|note| (note.code, note.text.to_string()))
            .collect()
    };
    let comb = || ("pdf.by_standard", ifpdf_content::ANNOT_OWN_COMB.to_string());
    let starts = |found: &[Piece], wanted: &[f64], name: &str| {
        assert_eq!(found.len(), wanted.len(), "{name}: {found:?}");
        for ((_, codes, at), x) in found.iter().zip(wanted) {
            let near = (at[0] - x).abs() < 1e-3 && (at[1] - 97.0).abs() < 1e-3;
            assert!(
                near && codes.len() == 1,
                "{name}: {found:?} and not {wanted:?}"
            );
        }
    };
    let hyk = format!("/FT /Tx /V (Hyk) {COMB}");
    let inherited = format!("/Parent << /MaxLen 12 /Q 2 >> {hyk}");
    for (name, keys, wanted) in [
        ("left", format!("{hyk} /MaxLen 12"), [42.5, 52.5, 62.5]),
        // (12 - 3) / 2 rounded down.
        (
            "centred",
            format!("{hyk} /MaxLen 12 /Q 1"),
            [82.5, 92.5, 102.5],
        ),
        (
            "right",
            format!("{hyk} /MaxLen 12 /Q 2"),
            [132.5, 142.5, 152.5],
        ),
        ("keys of a parent", inherited, [132.5, 142.5, 152.5]),
        (
            "Tz, Tc and Tw",
            format!("/FT /Tx /V (H k) {COMB} /MaxLen 12 /DA (/F 10 Tf 50 Tz 3 Tc 4 Tw 0 g)"),
            [43.75, 53.75, 63.75],
        ),
    ] {
        let (found, outcome) = field(&keys);
        starts(&found, &wanted, name);
        assert_eq!(notes(&outcome), [comb()], "{name}");
    }
    // T3: the comb is laid out in the turned box, its line from the bottom up at x = 200 - 97; laid out
    // first and turned after, it would stand elsewhere.
    let (found, outcome) = field(&format!("{hyk} /MaxLen 12 /Q 2 /MK << /R 90 >>"));
    assert_eq!(found.len(), 3);
    for ((.., at), y) in found.iter().zip([132.5, 142.5, 152.5]) {
        let near = (at[0] - 103.0).abs() < 1e-3 && (at[1] - y).abs() < 1e-3;
        assert!(near, "turned: {found:?}");
    }
    let turned = ("pdf.by_standard", ifpdf_content::ANNOT_OWN_MK_R.to_string());
    assert_eq!(notes(&outcome), [comb(), turned]);
    let (found, outcome) = field("/FT /Tx /V (Hyk) /MK << /R 45 >>");
    assert_eq!((found.len(), found[0].2), (1, [42.0, 97.0]));
    let wrong = notes(&outcome);
    assert!(wrong.len() == 1 && wrong[0].0 == "pdf.content", "{wrong:?}");
    let (found, outcome) = field(&format!("/FT /Tx /V <FEFF004804160079> {COMB} /MaxLen 12"));
    starts(&found, &[42.5, 51.5, 62.5], "a stand-in face");
    assert!(notes(&outcome).contains(&comb()));
    for text in ["FEFF0048E0000079", "FEFF0048E00000790416"] {
        let (found, outcome) = field(&format!("/FT /Tx /V <{text}> {COMB} /MaxLen 12"));
        let wanted = [42.5, 62.5, 71.5];
        starts(&found, &wanted[..found.len()], "a character no face has");
        assert!(found.len() > 1 && outcome.features.contains(&Feature::AnnotationSynth));
    }

    // A flag the standard does not allow here: the text of the field without it, and why.
    let form = " /AcroForm << /Fields [] /MaxLen 12 >>";
    for (name, catalog, flags, cells, same, why) in [
        ("no cells", "", 1 << 24, "", 0, "/MaxLen above zero"),
        (
            "no cells, a form",
            form,
            1 << 24,
            "",
            0,
            "/MaxLen above zero",
        ),
        (
            "zero cells",
            "",
            1 << 24,
            "/MaxLen 0",
            0,
            "/MaxLen above zero",
        ),
        (
            "a longer text",
            "",
            1 << 24,
            "/MaxLen 2 /Q 2",
            0,
            "more characters",
        ),
        (
            "Multiline",
            "",
            1 << 24 | 1 << 12,
            "/MaxLen 12",
            1 << 12,
            "Multiline",
        ),
        (
            "FileSelect",
            "",
            1 << 24 | 1 << 20,
            "/MaxLen 12",
            0,
            "FileSelect",
        ),
    ] {
        let run = |flags: i64| {
            let keys = format!(
                "/Subtype /Widget /T (f) /FT /Tx /DA (/F 10 Tf 0 g) /V (Hyk) /Ff {flags} {cells}"
            );
            pieces_in(catalog, &keys, P2_HELV, b"")
        };
        let ((found, outcome), (line, plain)) = (run(flags), run(same));
        assert!(!line.is_empty(), "{name}");
        assert_eq!(found, line, "{name}");
        let (mut given, without) = (notes(&outcome), notes(&plain));
        let at = given
            .iter()
            .position(|(code, text)| *code == "pdf.content" && text.contains(why));
        given.remove(at.unwrap_or_else(|| panic!("{name}: {given:?}")));
        assert_eq!(given, without, "{name}");
        assert_eq!(
            given.is_empty(),
            !cells.contains("/Q 2"),
            "{name}: {given:?}"
        );
    }
    // The cell of the character no face has is not a line break there.
    let mixed = "/FT /Tx /V <FEFF0048E00000790416> /MaxLen 2";
    let ((found, _), (line, _)) = (field(&format!("{mixed} {COMB}")), field(mixed));
    assert!(line.len() > 1, "{line:?}");
    assert_eq!(found, line, "a longer text in two faces");
    // The flag has another meaning, or none, in a choice field.
    let (found, outcome) = field(&format!("/FT /Ch /V (Hyk) {COMB} /MaxLen 12"));
    assert_eq!(
        (found.len(), notes(&outcome).len()),
        (1, 0),
        "a choice field"
    );
}

/// A page with a shape of each rule of the part has the five notes, each once, and none in the gs
/// mode, where no stream of a `Link` with `/C []` runs and the hidden annotation does; gs runs no
/// stream of that `Link` after a cut either.
#[test]
fn what_the_standard_adds_to_annotations_is_off_in_the_gs_mode() {
    let run = |gs: bool| {
        let keys = "/F 4 /Rect [40 40 160 160]";
        let text = "/Subtype /Widget /FT /Tx /T (f) /DA (/F 10 Tf 0 g)";
        let view = stream(
            b"/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
            b"0 0 1 1 re f",
        );
        let annots = [
            format!("<< {keys} {text} /V <92> >>"),
            format!("<< {keys} {text} /V (H) /Ff 16777216 /MaxLen 2 >>"),
            format!("<< {keys} {text} /V (H) /MK << /R 90 >> >>"),
            format!("<< {keys} /Subtype /Link /C [] /AP << /N 7 0 R >> >>"),
            "<< /F 5 /Rect [0 0 9 9] /Subtype /Foo /AP << /N 8 0 R >> >>".to_string(),
        ];
        let pdf = Page::new(b"", format!("<< /Font << /F {P2_HELV} >> >>").as_bytes())
            .size(200)
            .page_extra(format!(" /Annots [{}]", annots.join(" ")).as_bytes())
            .objs(&[(7, view.clone()), (8, view)])
            .bytes();
        let doc = open(&pdf);
        let page = doc.page(1).expect("page 1").expect("the page reads");
        let list = page.annotations().expect("the annotations").value;
        assert!(!ifpdf_content::stops_after_cut(&list[3]), "the Link");
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("an interpreter")
            .value;
        interpreter.set_viewer_appearances(true);
        interpreter.set_gs_mode(gs);
        let mut sink = Operators::default();
        let outcome = interpreter.run(&page, &mut sink).expect("a run");
        let ran = [7, 8].map(|id| {
            let form = StreamRef::Object(ObjId::new(id, 0));
            sink.0.iter().any(|(_, stream)| *stream == form)
        });
        let mut notes: Vec<String> = (outcome.warnings.iter())
            .filter(|note| note.code == "pdf.by_standard")
            .map(|note| note.text.to_string())
            .collect();
        notes.sort();
        (ran, notes)
    };
    let mut all = [
        ifpdf_content::ANNOT_OWN_UNMARKED,
        ifpdf_content::ANNOT_OWN_COMB,
        ifpdf_content::ANNOT_OWN_MK_R,
        ifpdf_content::ANNOT_LINK_C_EMPTY,
        ifpdf_content::ANNOT_INVISIBLE_HIDES,
    ]
    .map(str::to_string)
    .to_vec();
    all.sort();
    assert_eq!(run(false), ([true, false], all), "the standard");
    assert_eq!(run(true), ([false, true], Vec::new()), "the gs mode");
}
