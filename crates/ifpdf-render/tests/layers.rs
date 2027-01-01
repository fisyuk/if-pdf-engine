//! A2: layers at print against gs. The hashes — `tests/layers.tsv` (the stand —
//! `tests/r11/harness.rs`).
//!
//! Inputs:
//! - the 'Layers' rows of `crates/ifpdf-model/tests/common/layer_cases.rs`;
//!
//! - the rows of the Z1 measurement;
//! - the family Sl: nesting, OCMD × `/P`, `/OC` of forms and images, layers in annotation
//!   appearances, pattern cells, Type 3 and masks.
//!
//! The 'by the standard' rows — `StandardAs` with a twin, one per R1 row.
//!
//! Catches: optional content printed ≠ gs (OCG states, OCMD × `/P`, `/OC` on forms, images,
//! annotations, pattern cells, Type 3 and masks); axes: `normal`/`draft`; `tiffsep`/`psdcmyk16` at
//! 72 ppi — visibility reads no scale.

mod common;
#[path = "r11/harness.rs"]
mod harness;
#[path = "../../ifpdf-model/tests/common/mod.rs"]
mod model;

use harness::{Case, Expect, case};
use ifpdf_render::{LayerChoice, Options, Rendered};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/layers.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test layers";
const TITLE: &str = "layers";

const L1: &str = "10 0 R";
const L2: &str = "11 0 R";
const PRINT_OFF: &str = "/Usage << /Print << /PrintState /OFF >> >>";
const PRINT_ON: &str = "/Usage << /Print << /PrintState /ON >> >>";
const DIRECT: &str = "<< /Type /OCG /Name (D) >>";

/// The standard clauses of the 'by the standard' rows.
const INTENT: &str = "ISO 32000-1 §8.11.2.3";
const NO_PROPERTIES: &str = "ISO 32000-1 §8.11.4.2";
const USAGE: &str = "ISO 32000-1 §8.11.4.4";
/// An OCMD `/OCGs` that is null is the absent key, `/P` has no effect (gs reads the OCMD by
/// `/BaseState`, `s1103_oc` `ocgs_n`).
const OCGS_ABSENT: &str = "ISO 32000-2 §7.3.7, Table 97";
/// An OCMD `/OCGs` array without a group: the OCMD has no effect (gs reads it by
/// `/BaseState`).
const NO_GROUP: &str = "ISO 32000-2 Table 97";
/// An OCMD is drawn by its visibility expression, which gs does not read.
const EXPRESSION: &str = "ISO 32000-2 §8.11.2.2";
/// The `/P` of an OCMD reads the state that `/AS` sets: gs reads `/Usage` over the `/P` of one
/// group and leaves `/AS` out for an array.
const APPLIED: &str = "ISO 32000-2 §8.11.2.2, §8.11.4.4";
/// Under `/BaseState /OFF` only `/ON` changes a state; gs applies `/OFF` after it.
const BASE_STATE: &str = "ISO 32000-2 §8.11.4.5 b";

/// A PDF from object bodies by number; gaps are free.
fn build(bodies: &[(u32, String)]) -> Vec<u8> {
    model::build("1.7", bodies, "", &[])
}

fn stream(dict: &str, data: &str) -> String {
    model::stream(dict, data)
}

const LAYERED: &str =
    "/OC /L1 BDC 1 0 0 0 k 0 0 100 100 re f EMC /OC /X BDC 0 1 0 0 k 100 0 100 100 re f EMC";

/// As `layered` of Z1 and `layer_cases.rs`: a 200 × 100 page, on the left L1 (cyan), on the right
/// `/X` (magenta). `props` — `/OCProperties`; `l2` — the keys of OCG L2; `extra` — objects.
fn layered(
    props: Option<&str>,
    x: &str,
    l2: &str,
    extra: &[(u32, &str)],
    content: &str,
) -> Vec<u8> {
    let catalog = match props {
        Some(props) => format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {props} >>"),
        None => "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
    };
    let mut bodies = vec![
        (1, catalog),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                 /Properties << /L1 {L1} /X {x} >> >> /Contents 4 0 R >>"
            ),
        ),
        (4, stream("", content)),
        (10, "<< /Type /OCG /Name (L1) >>".to_string()),
        (11, format!("<< /Type /OCG /Name (L2) {l2} >>")),
    ];
    bodies.extend(extra.iter().map(|(n, body)| (*n, body.to_string())));
    build(&bodies)
}

fn props(d: &str) -> String {
    format!("<< /OCGs [{L1} {L2}] /D << {d} >> >>")
}

fn as_print() -> String {
    format!("/AS [<< /Event /Print /OCGs [{L2}] /Category [/Print] >>]")
}

fn ocmd(body: &str) -> String {
    format!("<< /Type /OCMD {body} >>")
}

/// An input with an OCMD `13 0 R` in `/X`.
fn with_ocmd(props: Option<&str>, l2: &str, body: &str) -> Vec<u8> {
    layered(props, "13 0 R", l2, &[(13, &ocmd(body))], LAYERED)
}

// ---------------------------------------------------------------- layer_cases rows

/// The model's 'Layers' rows: the accepted ones — 'matched' (except 'by the standard' — their twins
/// are below), the refusals — a model error. The gs complaint — by the row column.
/// `oc_prop_missing`: its property name refers to a missing object (§7.3.10), the content class of
/// an undefined name; at `BDC /OC` with `/Properties` present that class is drawn as gs draws it,
/// so the row is 'matched' too.
fn model_rows() -> Vec<Case> {
    let base_off = props(&format!("/BaseState /OFF /ON [{L1}]"));
    let l2_off = props(&format!("/OFF [{L2}]"));
    let l2_base_on = props(&format!("/BaseState /OFF /ON [{L2}]"));
    let both_base_on = props(&format!("/BaseState /OFF /ON [{L1} {L2}]"));
    let standard: [(&str, &str, Vec<u8>); 13] = [
        (
            "oc_intent_design",
            INTENT,
            layered(Some(&props("")), L2, "/Intent /Design", &[], LAYERED),
        ),
        (
            "oc_d_intent_view_ocg_design",
            INTENT,
            layered(
                Some(&props("/Intent /View")),
                L2,
                "/Intent /Design",
                &[],
                LAYERED,
            ),
        ),
        (
            "oc_no_ocproperties_ocg_off",
            NO_PROPERTIES,
            layered(
                None,
                "13 0 R",
                "",
                &[],
                &LAYERED.replace("/OC /X BDC", "/Tag BMC"),
            ),
        ),
        (
            "ocmd_dict_usage_no_as",
            USAGE,
            with_ocmd(Some(&props("")), "", &format!("/OCGs {L2}")),
        ),
        (
            "ocmd_null_base_off",
            OCGS_ABSENT,
            with_ocmd(Some(&base_off), "", ""),
        ),
        (
            "ocmd_dict_as_alloff",
            APPLIED,
            with_ocmd(Some(&l2_off), "", &format!("/OCGs {L2} /P /AllOff")),
        ),
        (
            "ocmd_array_as_print",
            APPLIED,
            with_ocmd(Some(&props("")), "", &format!("/OCGs [{L2}]")),
        ),
        (
            "oc_base_on_on_off",
            BASE_STATE,
            layered(Some(&l2_base_on), L2, "", &[], LAYERED),
        ),
        (
            "base_off_on_off",
            BASE_STATE,
            layered(Some(&both_base_on), L2, "", &[], LAYERED),
        ),
        (
            "off_on_base_off_order",
            BASE_STATE,
            layered(Some(&l2_base_on), L2, "", &[], LAYERED),
        ),
        (
            "ocmd_ve_and",
            EXPRESSION,
            with_ocmd(Some(&l2_off), "", &format!("/OCGs [{L2}]")),
        ),
        (
            "ocmd_ve_nested",
            EXPRESSION,
            with_ocmd(Some(&l2_off), "", &format!("/OCGs [{L2}]")),
        ),
        (
            "ocmd_ve_over_p",
            EXPRESSION,
            with_ocmd(Some(&l2_off), "", &format!("/OCGs [{L1}]")),
        ),
    ];
    let mut cases = Vec::new();
    for row in model::layer_cases::layers() {
        let name = format!("модель-{}", row.name);
        // The gs complaint — by the row column, as in `tests/annots.rs`.
        let complained = ![model::cases::CLEAN, model::cases::UNMEASURED].contains(&row.gs);
        let mut c = case(name, row.bytes);
        if complained {
            c = c.complaint();
        }
        if let Some((_, clause, twin)) = standard.iter().find(|(n, _, _)| *n == row.name) {
            c = c.standard_as(clause, twin.clone());
        } else if matches!(
            row.expect,
            model::Expect::Refuse(..) | model::Expect::Limit(..)
        ) {
            c = c.expect(Expect::Error);
        }
        cases.push(c);
    }
    cases
}

//

/// 40 × 30 pt, OCG — objects 5–7, RGB squares.
fn preview_source(catalog: &str) -> Vec<u8> {
    let paint = "0 0 0 rg 2 16 36 10 re f\n\
                 /OC /L1 BDC 0 0 1 rg 2 2 10 10 re f EMC\n\
                 /OC /L2 BDC 1 0 0 rg 14 2 10 10 re f EMC\n\
                 /OC /L3 BDC 0 1 0 rg 26 2 10 10 re f EMC\n";
    build(&[
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 40 30] >>".into(),
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Properties << \
             /L1 5 0 R /L2 6 0 R /L3 7 0 R >> >> >>"
                .into(),
        ),
        (4, stream("", paint)),
        (5, "<< /Type /OCG /Name (L1) >>".into()),
        (6, "<< /Type /OCG /Name (L2) >>".into()),
        (7, "<< /Type /OCG /Name (L3) >>".into()),
    ])
}

fn preview_rows() -> Vec<Case> {
    let all = "[5 0 R 6 0 R 7 0 R]";
    [
        format!("<< /OCGs {all} /D << /OFF [6 0 R] >> >>"),
        format!("<< /OCGs {all} /D << /BaseState /OFF /ON [5 0 R 7 0 R] >> >>"),
        format!("<< /OCGs {all} /D << /BaseState /Unchanged /OFF [6 0 R] >> >>"),
        format!("<< /OCGs {all} /D << /OFF [6 0 R] >> /Configs [] >>"),
        format!("<< /OCGs {all} /D << /BaseState /OFF /ON [5 0 R] >> >>"),
        format!("<< /OCGs {all} /D << /OFF [6 0 R] /Locked [6 0 R] >> >>"),
    ]
    .iter()
    .enumerate()
    .map(|(k, properties)| {
        case(
            format!("S1-7-{k}"),
            preview_source(&format!("/OCProperties {properties}")),
        )
    })
    .collect()
}

// ---------------------------------------------------------------- Z1

fn z1_rows() -> Vec<Case> {
    let off = |d: &str| props(&format!("/OFF [{L2}] {d}"));
    let base_off = props(&format!("/BaseState /OFF /ON [{L1}]"));
    let mut v = vec![
        case(
            "З1-as_print_off",
            layered(Some(&props(&as_print())), L2, PRINT_OFF, &[], LAYERED),
        ),
        case(
            "З1-ocmd_dict_usage_off_noas",
            with_ocmd(Some(&props("")), PRINT_OFF, &format!("/OCGs {L2}")),
        )
        .standard_as(
            USAGE,
            with_ocmd(Some(&props("")), "", &format!("/OCGs {L2}")),
        ),
        case(
            "З1-ocmd_dict_usage_off_alloff",
            with_ocmd(Some(&off("")), PRINT_OFF, &format!("/OCGs {L2} /P /AllOff")),
        )
        .standard_as(
            USAGE,
            with_ocmd(Some(&off("")), "", &format!("/OCGs {L2} /P /AllOff")),
        ),
        case(
            "З1-ocmd_dict_usage_on_off",
            with_ocmd(Some(&off("")), PRINT_ON, &format!("/OCGs {L2}")),
        )
        .standard_as(USAGE, with_ocmd(Some(&off("")), "", &format!("/OCGs {L2}"))),
        // `/P` reads the state `/AS` sets; the twins write that state in `/D`.
        case(
            "З1-ocmd_dict_as_alloff",
            with_ocmd(
                Some(&props(&as_print())),
                PRINT_OFF,
                &format!("/OCGs {L2} /P /AllOff"),
            ),
        )
        .standard_as(
            APPLIED,
            with_ocmd(Some(&off("")), "", &format!("/OCGs {L2} /P /AllOff")),
        ),
        case(
            "З1-ocmd_dict_as_anyon",
            with_ocmd(Some(&props(&as_print())), PRINT_OFF, &format!("/OCGs {L2}")),
        ),
        case(
            "З1-ocmd_array_as_on",
            with_ocmd(Some(&off(&as_print())), PRINT_ON, &format!("/OCGs [{L2}]")),
        )
        .standard_as(
            APPLIED,
            with_ocmd(Some(&props("")), "", &format!("/OCGs [{L2}]")),
        ),
        case(
            "З1-ocmd_array_as_off",
            with_ocmd(
                Some(&props(&as_print())),
                PRINT_OFF,
                &format!("/OCGs [{L2}]"),
            ),
        )
        .standard_as(
            APPLIED,
            with_ocmd(Some(&off("")), "", &format!("/OCGs [{L2}]")),
        ),
        case(
            "З1-intent_design_off",
            layered(Some(&off("")), L2, "/Intent /Design", &[], LAYERED),
        )
        .standard_as(
            INTENT,
            layered(Some(&props("")), L2, "/Intent /Design", &[], LAYERED),
        ),
        case(
            "З1-intent_array_design_off",
            layered(Some(&off("")), L2, "/Intent [/Design]", &[], LAYERED),
        )
        .standard_as(
            INTENT,
            layered(Some(&props("")), L2, "/Intent [/Design]", &[], LAYERED),
        ),
        case(
            "З1-intent_view_design_off",
            layered(Some(&off("")), L2, "/Intent [/View /Design]", &[], LAYERED),
        ),
        case(
            "З1-intent_ocmd_mixed",
            with_ocmd(
                Some(&off("")),
                "/Intent /Design",
                &format!("/OCGs [{L2} {L1}] /P /AllOn"),
            ),
        )
        .standard_as(
            INTENT,
            with_ocmd(
                Some(&off("")),
                "/Intent /Design",
                &format!("/OCGs [{L1}] /P /AllOn"),
            ),
        ),
        case(
            "З1-intent_ocmd_only",
            with_ocmd(Some(&off("")), "/Intent /Design", &format!("/OCGs [{L2}]")),
        )
        .standard_as(INTENT, with_ocmd(Some(&off("")), "", "")),
        case(
            "З1-intent_ocmd_dict",
            with_ocmd(Some(&off("")), "/Intent /Design", &format!("/OCGs {L2}")),
        )
        .standard_as(INTENT, with_ocmd(Some(&off("")), "", "")),
        case(
            "З1-noprops_ocmd_alloff",
            with_ocmd(None, "", &format!("/OCGs [{L2}] /P /AllOff")),
        )
        .standard_as(
            NO_PROPERTIES,
            with_ocmd(None, "", &format!("/OCGs [{L2}] /P /AllOn")),
        ),
        case(
            "З1-noprops_ocmd_anyoff",
            with_ocmd(None, "", &format!("/OCGs [{L2}] /P /AnyOff")),
        )
        .standard_as(
            NO_PROPERTIES,
            with_ocmd(None, "", &format!("/OCGs [{L2}] /P /AnyOn")),
        ),
        case(
            "З1-noprops_ocmd_dict_usage_off",
            with_ocmd(None, PRINT_OFF, &format!("/OCGs {L2}")),
        )
        .standard_as(NO_PROPERTIES, with_ocmd(None, "", &format!("/OCGs {L2}"))),
        case(
            "З1-noprops_ocmd_allon",
            with_ocmd(None, "", &format!("/OCGs [{L2}] /P /AllOn")),
        ),
        case("З1-noprops_ocg", layered(None, L2, PRINT_OFF, &[], LAYERED)),
        case(
            "З1-ocgs_null_base_off",
            with_ocmd(Some(&base_off), "", "/OCGs null"),
        )
        .standard_as(OCGS_ABSENT, with_ocmd(Some(&base_off), "", "")),
        case(
            "З1-ocgs_empty_base_off",
            with_ocmd(Some(&base_off), "", "/OCGs []"),
        )
        .standard_as(NO_GROUP, with_ocmd(Some(&base_off), "", "")),
        case(
            "З1-ocgs_nullelem_base_off",
            with_ocmd(Some(&base_off), "", "/OCGs [null]"),
        )
        .standard_as(NO_GROUP, with_ocmd(Some(&base_off), "", "")),
        case(
            "З1-ocgs_absent_base_off",
            with_ocmd(Some(&base_off), "", ""),
        ),
        case(
            "З1-ocgs_null_base_on",
            with_ocmd(Some(&props("")), "", "/OCGs null"),
        ),
        case(
            "З1-ocgs_empty_base_on",
            with_ocmd(Some(&props("")), "", "/OCGs []"),
        ),
        case(
            "З1-bdc_inline_dict",
            layered(
                Some(&off("")),
                L2,
                "",
                &[],
                &format!(
                    "/OC /L1 BDC 1 0 0 0 k 0 0 100 100 re f EMC /OC << /Type /OCMD /OCGs \
                     [{L2}] >> BDC 0 1 0 0 k 100 0 100 100 re f EMC"
                ),
            ),
        )
        .warns("pdf.content"),
        case(
            "З1-p_not_name_int",
            with_ocmd(Some(&off("")), "", &format!("/OCGs [{L1} {L2}] /P 5")),
        ),
        case(
            "З1-p_not_name_int_l2",
            with_ocmd(Some(&off("")), "", &format!("/OCGs [{L2}] /P 5")),
        ),
        case(
            "З1-p_string",
            with_ocmd(Some(&off("")), "", &format!("/OCGs [{L2}] /P (AllOff)")),
        ),
        case(
            "З1-dict_p_int_usage_off",
            with_ocmd(Some(&props("")), PRINT_OFF, &format!("/OCGs {L2} /P 5")),
        ),
        case(
            "З1-p_ref_name_alloff",
            layered(
                Some(&off("")),
                "13 0 R",
                "",
                &[
                    (13, &ocmd(&format!("/OCGs [{L2}] /P 14 0 R"))),
                    (14, "/AllOff"),
                ],
                LAYERED,
            ),
        ),
        case(
            "З1-off_direct_dict",
            layered(
                Some(&props(&format!("/OFF [{DIRECT}]"))),
                L2,
                "",
                &[],
                LAYERED,
            ),
        ),
        case(
            "З1-off_direct_matches_direct",
            with_ocmd(
                Some(&props(&format!("/OFF [{DIRECT}]"))),
                "",
                &format!("/OCGs {DIRECT}"),
            ),
        ),
        case(
            "З1-off_direct_vs_direct_noff",
            with_ocmd(Some(&props("")), "", &format!("/OCGs {DIRECT}")),
        ),
        case(
            "З1-on_direct_base_off",
            with_ocmd(
                Some(&props(&format!("/BaseState /OFF /ON [{L1} {DIRECT}]"))),
                "",
                &format!("/OCGs [{DIRECT}]"),
            ),
        ),
        case(
            "З1-x_direct_ocg_off_direct",
            layered(
                Some(&props(&format!("/OFF [{DIRECT}]"))),
                DIRECT,
                "",
                &[],
                LAYERED,
            ),
        ),
        case(
            "З1-x_direct_ocg_noff",
            layered(Some(&props("")), DIRECT, "", &[], LAYERED),
        ),
        case(
            "З1-x_direct_ocg_base_off",
            layered(Some(&base_off), DIRECT, "", &[], LAYERED),
        ),
        case(
            "З1-x_direct_ocg_base_off_on",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [{L1} {DIRECT}]"))),
                DIRECT,
                "",
                &[],
                LAYERED,
            ),
        ),
        case(
            "З1-bdc_prop_int",
            layered(Some(&off("")), "5", "", &[], LAYERED),
        )
        .warns("pdf.content"),
        case(
            "З1-bdc_prop_name",
            layered(Some(&off("")), "/Foo", "", &[], LAYERED),
        )
        .warns("pdf.content"),
        case(
            "З1-bdc_prop_ref_int",
            layered(Some(&off("")), "13 0 R", "", &[(13, "5")], LAYERED),
        )
        .warns("pdf.content"),
    ];
    // Nesting (§5 item 7): magenta — in the hidden level `at` of `depth`, yellow — after all `EMC`.
    // Deeper than 100 — a gs complaint, for us `pdf.gs_limit`; 250/250 — gs crashes.
    let nested = |depth: usize, at: usize, tag: &str| {
        let mut s = String::from("/OC /L1 BDC 1 0 0 0 k 0 0 100 100 re f EMC ");
        for level in 1..=depth {
            s.push_str(if level == at { "/OC /X BDC " } else { tag });
        }
        s.push_str("0 1 0 0 k 100 50 100 50 re f ");
        s.push_str(&"EMC ".repeat(depth));
        s.push_str("0 0 1 0 k 100 0 100 50 re f");
        layered(Some(&off("")), L2, "", &[], &s)
    };
    for (depth, at, complaint) in [
        (150, 150, false),
        (150, 1, true),
        (99, 99, false),
        (100, 100, false),
        (101, 101, false),
        (250, 120, true),
    ] {
        let mut c = case(
            format!("З1-nest_{depth}_hidden_at_{at}"),
            nested(depth, at, "/Tag BMC "),
        );
        if complaint {
            c = c.complaint().warns("pdf.gs_limit");
        }
        v.push(c);
    }
    v.push(case("З1-nest_250_hidden_at_250", nested(250, 250, "/Tag BMC ")).expect(Expect::Own));
    v.push(
        case("З1-bmc150", nested(150, 0, "/Tag BMC "))
            .complaint()
            .warns("pdf.gs_limit"),
    );
    v.push(
        case("З1-bdc_vis150", nested(150, 0, "/OC /L1 BDC "))
            .complaint()
            .warns("pdf.gs_limit"),
    );
    // `Do` with `/OC` not a dictionary — a gs repair (R1), in the 'draft' — as gs.
    let form = |oc: &str| {
        build(&[
            (
                1,
                format!(
                    "<< /Type /Catalog /Pages 2 0 R /OCProperties {} >>",
                    off("")
                ),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                 /XObject << /Fm 5 0 R >> >> /Contents 4 0 R >>"
                    .into(),
            ),
            (4, stream("", "1 0 0 0 k 0 0 100 100 re f /Fm Do")),
            (
                5,
                stream(
                    &format!("/Type /XObject /Subtype /Form /BBox [0 0 200 100] /OC {oc}"),
                    "0 1 0 0 k 100 0 100 100 re f",
                ),
            ),
            (10, "<< /Type /OCG /Name (L1) >>".into()),
            (11, "<< /Type /OCG /Name (L2) >>".into()),
        ])
    };
    v.push(case("З1-do_oc_int", form("5")).draft_too().complaint());
    v.push(case("З1-do_oc_name", form("/Foo")).draft_too().complaint());
    v.push(case("З1-do_oc_l2", form(L2)));
    v.push(case(
        "З1-do_oc_direct_ocmd",
        form(&format!("<< /Type /OCMD /OCGs [{L2}] >>")),
    ));
    v.push(case("З1-do_oc_direct_ocg", form(DIRECT)));
    v
}

/// A leak of an unclosed hidden `BDC` from a pattern cell and a Type 3 glyph (§2.6; Z1 item 14):
/// the cell from the cache and the `d1` glyph from the cache are not executed again. `close`
/// ends the cell's or the glyph's stream (the twin: the sequence closed in its stream).
fn leak_rows() -> Vec<Case> {
    let off = props(&format!("/OFF [{L2}]"));
    let pattern = |close: &str| {
        build(&[
            (
                1,
                format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {off} >>"),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                 /Pattern << /P 5 0 R >> /Properties << /X {L2} >> >> /Contents 4 0 R >>"
                ),
            ),
            (
                4,
                stream(
                    "",
                    "/Pattern cs /P scn 0 0 40 40 re f 0 0 0 1 k 50 0 20 20 re f EMC \
                 0 0 0 1 k 50 40 20 20 re f /Pattern cs /P scn 80 0 40 40 re f \
                 0 0 0 1 k 130 0 20 20 re f EMC 0 0 0 1 k 130 40 20 20 re f",
                ),
            ),
            (
                5,
                stream(
                    &format!(
                        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
                     /XStep 10 /YStep 10 /Resources << /Properties << /X {L2} >> >>"
                    ),
                    &format!("0 0 1 0 k 0 0 5 10 re f /OC /X BDC 0 1 0 0 k 5 0 5 10 re f{close}"),
                ),
            ),
            (10, "<< /Type /OCG /Name (L1) >>".into()),
            (11, "<< /Type /OCG /Name (L2) >>".into()),
        ])
    };
    let type3 = |op: &str, close: &str| {
        build(&[
            (
                1,
                format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {off} >>"),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                     /Font << /F 5 0 R >> /Properties << /X {L2} >> >> /Contents 4 0 R >>"
                ),
            ),
            (
                4,
                stream(
                    "",
                    "BT /F 40 Tf 0 0 Td (A) Tj ET 0 0 0 1 k 50 0 20 20 re f EMC \
                     0 0 0 1 k 50 40 20 20 re f BT /F 40 Tf 80 0 Td (A) Tj ET \
                     0 0 0 1 k 130 0 20 20 re f EMC 0 0 0 1 k 130 40 20 20 re f",
                ),
            ),
            (
                5,
                format!(
                    "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                     /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> \
                     /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 \
                     /LastChar 65 /Widths [1000] /Resources << /Properties << /X {L2} >> >> >>"
                ),
            ),
            (
                6,
                stream(
                    "",
                    &format!(
                        "{op} 0 0 1 0 k 0 0 500 1000 re f /OC /X BDC 0 1 0 0 k 500 0 500 1000 re f{close}"
                    ),
                ),
            ),
            (10, "<< /Type /OCG /Name (L1) >>".into()),
            (11, "<< /Type /OCG /Name (L2) >>".into()),
        ])
    };
    // `BDC` without `EMC` in a soft mask group. gs executes the mask at `gs`; the sequence ends
    // with the group (§14.6.1).
    let mask = build(&[
        (
            1,
            format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {off} >>"),
        ),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                 /ExtGState << /M << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >> \
                 /Properties << /X {L2} >> >> /Contents 4 0 R >>"
            ),
        ),
        (
            4,
            stream(
                "",
                "/M gs 0 0 0 1 k 50 0 20 20 re f EMC 0 0 0 1 k 50 40 20 20 re f",
            ),
        ),
        (
            5,
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S \
                     /Transparency /CS /DeviceGray >> /Resources << /Properties << /X {L2} >> >>"
                ),
                "1 g 0 0 200 100 re f /OC /X BDC 0 g 0 0 10 10 re f",
            ),
        ),
        (10, "<< /Type /OCG /Name (L1) >>".into()),
        (11, "<< /Type /OCG /Name (L2) >>".into()),
    ]);
    // A sequence a pattern cell, a soft mask group or a `d1` glyph opens ends with that stream
    // (ISO 32000-2 §14.6.1). gs keeps the cell's and the glyph's sequence in effect after
    // their first run (the square at 50 0 hidden, 400 px of Black): by the standard, the twin
    // closes it in its stream.
    let leak = "ISO 32000-2 §14.6.1";
    let d1 = "1000 0 0 0 1000 1000 d1";
    vec![
        case("З1-pattern_leak", pattern("")).standard_as(leak, pattern(" EMC")),
        case("С21-mask_leak", mask).match_counted(leak),
        case("З1-type3_leak_d0", type3("1000 0 d0", "")).warns("pdf.content"),
        case("З1-type3_leak_d1", type3(d1, ""))
            .standard_as(leak, type3(d1, " EMC"))
            .complaint(),
    ]
}

// ---------------------------------------------------------------- family Sl

/// A 200 × 100 page with layers A (`10 0 R`, visible) and B (`11 0 R`, in `/OFF`); resources
/// `/Properties << /A /B >>` and own ones; objects `extra`.
fn sl(content: &str, resources: &str, extra: &[(u32, String)]) -> Vec<u8> {
    let mut bodies = vec![
        (
            1,
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{L1} {L2}] /D << /OFF \
                 [{L2}] >> >> >>"
            ),
        ),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                 /Properties << /A {L1} /B {L2} >> {resources} >> /Contents 4 0 R >>"
            ),
        ),
        (4, stream("", content)),
        (10, "<< /Type /OCG /Name (A) >>".to_string()),
        (11, "<< /Type /OCG /Name (B) >>".to_string()),
    ];
    bodies.extend(extra.iter().cloned());
    build(&bodies)
}

fn sl_rows() -> Vec<Case> {
    const C: &str = "1 0 0 0 k";
    const M: &str = "0 1 0 0 k";
    const Y: &str = "0 0 1 0 k";
    let mut v = Vec::new();
    // Nesting.
    for (name, content) in [
        (
            "вложено-AB",
            format!(
                "/OC /A BDC {C} 0 0 50 50 re f /OC /B BDC {M} 50 0 50 50 re f EMC {Y} 100 0 50 50 re f EMC"
            ),
        ),
        (
            "вложено-BA",
            format!(
                "/OC /B BDC {C} 0 0 50 50 re f /OC /A BDC {M} 50 0 50 50 re f EMC {Y} 100 0 50 50 re f EMC"
            ),
        ),
        (
            "вложено-BMC-B",
            format!(
                "/T BMC {C} 0 0 50 50 re f /OC /B BDC {M} 50 0 50 50 re f EMC {Y} 100 0 50 50 re f EMC"
            ),
        ),
        (
            "лишний-EMC",
            format!("/OC /B BDC {C} 0 0 50 50 re f EMC EMC {M} 50 0 50 50 re f"),
        ),
        (
            "незакрыт-B",
            format!("{C} 0 0 50 50 re f /OC /B BDC {M} 50 0 50 50 re f"),
        ),
        (
            "скрытый-W-n",
            format!("/OC /B BDC 0 0 50 50 re W n EMC {C} 0 0 200 100 re f"),
        ),
        (
            "скрытый-cs",
            "/OC /B BDC /DeviceCMYK cs 0 1 0 0 sc EMC 0 0 100 100 re f".to_string(),
        ),
    ] {
        v.push(case(format!("Сл-{name}"), sl(&content, "", &[])));
    }
    // OCMD × `/P` × state: A visible, B hidden.
    for (p, groups) in [
        ("AnyOn", "[10 0 R 11 0 R]"),
        ("AllOn", "[10 0 R 11 0 R]"),
        ("AnyOff", "[10 0 R 11 0 R]"),
        ("AllOff", "[10 0 R 11 0 R]"),
        ("AnyOn", "[11 0 R]"),
        ("AllOff", "[11 0 R]"),
        ("AllOn", "[10 0 R]"),
        ("AnyOff", "[10 0 R]"),
    ] {
        let pdf = with_ocmd(
            Some(&props(&format!("/OFF [{L2}]"))),
            "",
            &format!("/OCGs {groups} /P /{p}"),
        );
        v.push(case(
            format!("Сл-OCMD-{p}-{}", groups.matches("R").count()),
            pdf,
        ));
    }
    // `/OC` of a form and an image; an image in a hidden `BDC`.
    let fm = |oc: &str| {
        (
            5,
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 200 100] /OC {oc}"),
                &format!("{M} 50 0 100 100 re f"),
            ),
        )
    };
    let image = |oc: &str| {
        (
            6,
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                     /BitsPerComponent 8 /Filter /ASCIIHexDecode {oc}"
                ),
                "00408000>",
            ),
        )
    };
    let xo = "/XObject << /Fm 5 0 R /Im 6 0 R >>";
    for (name, content, oc_form, oc_image) in [
        ("форма-B", "/Fm Do", "11 0 R", ""),
        ("форма-A", "/Fm Do", "10 0 R", ""),
        ("форма-в-B", "/OC /B BDC /Fm Do EMC", "10 0 R", ""),
        (
            "изображение-B",
            "q 100 0 0 100 0 0 cm /Im Do Q",
            "10 0 R",
            "/OC 11 0 R",
        ),
        (
            "изображение-A",
            "q 100 0 0 100 0 0 cm /Im Do Q",
            "10 0 R",
            "/OC 10 0 R",
        ),
        (
            "изображение-в-B",
            "/OC /B BDC q 100 0 0 100 0 0 cm /Im Do Q EMC",
            "10 0 R",
            "",
        ),
        (
            "встроенное-в-B",
            "/OC /B BDC q 100 0 0 100 0 0 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /AHx ID 00408000> EI Q EMC",
            "10 0 R",
            "",
        ),
        (
            "EMC-формы",
            "/OC /B BDC /Fm Do 1 0 0 0 k 0 0 40 40 re f",
            "10 0 R",
            "",
        ),
    ] {
        let mut form = fm(oc_form);
        if name == "EMC-формы" {
            form.1 = stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100]",
                &format!("EMC {M} 50 0 100 100 re f"),
            );
        }
        v.push(case(
            format!("Сл-{name}"),
            sl(content, xo, &[form, image(oc_image)]),
        ));
    }
    // Layers in an annotation appearance.
    let annotated = |ap: &str| {
        build(&[
            (
                1,
                format!(
                    "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{L1} {L2}] /D << \
                     /OFF [{L2}] >> >> >>"
                ),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                     /Properties << /A {L1} /B {L2} >> >> /Contents 4 0 R /Annots [<< /Type \
                     /Annot /Subtype /Square /F 4 /Rect [20 20 80 80] /AP << /N 5 0 R >> >>] >>"
                ),
            ),
            (4, stream("", &format!("{C} 0 0 10 10 re f"))),
            (
                5,
                stream("/Type /XObject /Subtype /Form /BBox [0 0 60 60]", ap),
            ),
            (10, "<< /Type /OCG /Name (A) >>".into()),
            (11, "<< /Type /OCG /Name (B) >>".into()),
        ])
    };
    v.push(case(
        "Сл-вид-BDC-B",
        annotated(&format!(
            "{C} 0 0 30 60 re f /OC /B BDC {M} 30 0 30 60 re f EMC"
        )),
    ));
    // An unclosed hidden `BDC` of the page hides the annotation's appearance: it is not drawn —
    // ready.
    v.push(
        case(
            "Сл-вид-незакрыт-страница",
            build(&[
                (
                    1,
                    format!(
                        "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{L1} {L2}] /D << \
                         /OFF [{L2}] >> >> >>"
                    ),
                ),
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
                (
                    3,
                    format!(
                        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                         /Properties << /B {L2} >> >> /Contents 4 0 R /Annots [<< /Type /Annot \
                         /Subtype /Square /F 4 /Rect [20 20 80 80] /AP << /N 5 0 R >> >>] >>"
                    ),
                ),
                (4, stream("", &format!("{C} 0 0 10 10 re f /OC /B BDC"))),
                (
                    5,
                    stream(
                        "/Type /XObject /Subtype /Form /BBox [0 0 60 60]",
                        &format!("{M} 0 0 60 60 re f"),
                    ),
                ),
                (10, "<< /Type /OCG /Name (A) >>".into()),
                (11, "<< /Type /OCG /Name (B) >>".into()),
            ]),
        )
        .warns("pdf.content"),
    );
    v.push(
        case(
            "Сл-вид-OC-B",
            build(&[
                (
                    1,
                    format!(
                        "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{L1} {L2}] /D << \
                         /OFF [{L2}] >> >> >>"
                    ),
                ),
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
                (
                    3,
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
                     /Annots [<< /Type /Annot /Subtype /Square /F 4 /Rect [20 20 80 80] /AP << \
                     /N 5 0 R >> >>] >>"
                        .into(),
                ),
                (4, stream("", &format!("{C} 0 0 10 10 re f"))),
                (
                    5,
                    stream(
                        &format!("/Type /XObject /Subtype /Form /BBox [0 0 60 60] /OC {L2}"),
                        &format!("{M} 0 0 60 60 re f"),
                    ),
                ),
                (10, "<< /Type /OCG /Name (A) >>".into()),
                (11, "<< /Type /OCG /Name (B) >>".into()),
            ]),
        )
        .expect(Expect::Match),
    );
    // A pattern cell, Type 3, a mask.
    //
    let pattern_cell = format!("{C} 0 0 5 10 re f /OC /B BDC {M} 5 0 5 10 re f EMC");
    v.push(
        case(
            "Сл-ячейка-B",
            sl(
                "/Pattern cs /P scn 0 0 100 100 re f",
                "/Pattern << /P 5 0 R >>",
                &[(
                    5,
                    stream(
                        &format!(
                            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 \
                             10 10] /XStep 10 /YStep 10 /Resources << /Properties << /B {L2} >> >>"
                        ),
                        &pattern_cell,
                    ),
                )],
            ),
        )
        .expect(Expect::Match),
    );
    let type3_font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
         0.001 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [65 \
         /a] >> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources << /Properties << /B \
         {L2} >> >> >>"
    );
    for (name, proc) in [
        (
            "Type3-d0-B",
            format!("1000 0 d0 {C} 0 0 500 1000 re f /OC /B BDC {M} 500 0 500 1000 re f EMC"),
        ),
        (
            "Type3-d1-B",
            "1000 0 0 0 1000 1000 d1 0 0 500 1000 re f /OC /B BDC 500 0 500 1000 re f EMC"
                .to_string(),
        ),
    ] {
        v.push(case(
            format!("Сл-{name}"),
            sl(
                "BT /F 60 Tf 10 10 Td (AA) Tj ET",
                "/Font << /F 5 0 R >>",
                &[(5, type3_font.clone()), (6, stream("", &proc))],
            ),
        ));
    }
    v.push(case(
        "Сл-Type3-в-B",
        sl(
            "/OC /B BDC BT /F 60 Tf 10 10 Td (A) Tj ET EMC BT /F 60 Tf 100 10 Td (A) Tj ET",
            "/Font << /F 5 0 R >>",
            &[
                (5, type3_font.clone()),
                (6, stream("", &format!("1000 0 d0 {C} 0 0 1000 1000 re f"))),
            ],
        ),
    ));
    v.push(case(
        "Сл-маска-B",
        sl(
            &format!("/M gs {C} 0 0 200 100 re f"),
            "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
            &[(
                5,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S \
                             /Transparency /CS /DeviceGray >> /Resources << /Properties << /B {L2} \
                             >> >>"
                    ),
                    "1 g 0 0 100 100 re f /OC /B BDC 100 0 100 100 re f EMC",
                ),
            )],
        ),
    ));
    v
}

fn all() -> Vec<Case> {
    let mut cases = model_rows();
    cases.extend(preview_rows());
    cases.extend(z1_rows());
    cases.extend(leak_rows());
    cases.extend(sl_rows());
    cases
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
}

/// Family Sl — at least 20 cases.
#[test]
fn family_is_complete() {
    let cases = all();
    let sl = cases.iter().filter(|c| c.name.starts_with("Сл-")).count();
    assert!(sl >= 20, "Sl: {sl}");
}

// ---------------------------------------------------------------- caller's layer states

/// OCGs A 10, B 11, G 12 (`/Intent /Design`), E 13, F 14 and X 15 (outside `/OCGs`).
const GROUPS: &str = "/OCGs [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R]";

/// The input of R1–R3: a 280 × 20 page with seven black squares, each at its own place: `/OC` A,
/// an OCMD `/OCGs` A, `/OC` B, an OCMD `/OCGs [B]`, `/OC` G, an OCMD `/P /AllOff` over E, `/OC`
/// F. A and F have `/PrintState /OFF`; `props` is the catalog's `/OCProperties`.
fn states_file(props: Option<&str>) -> Vec<u8> {
    let catalog = match props {
        Some(props) => format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {props} >>"),
        None => "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
    };
    let names = ["A", "MA", "B", "MB", "G", "ME", "F"];
    let content = names
        .iter()
        .enumerate()
        .map(|(index, name)| format!("/OC /{name} BDC 0 0 0 1 k {} 0 20 20 re f EMC", index * 40))
        .collect::<Vec<_>>()
        .join(" ");
    let group = |name: &str, keys: &str| format!("<< /Type /OCG /Name ({name}) {keys} >>");
    build(&[
        (1, catalog),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 280 20] /Resources << /Properties << \
             /A 10 0 R /MA 20 0 R /B 11 0 R /MB 21 0 R /G 12 0 R /ME 22 0 R /F 14 0 R >> >> \
             /Contents 4 0 R >>"
                .to_string(),
        ),
        (4, stream("", &content)),
        (10, group("A", PRINT_OFF)),
        (11, group("B", "")),
        (12, group("G", "/Intent /Design")),
        (13, group("E", "")),
        (14, group("F", PRINT_OFF)),
        (15, group("X", "")),
        (20, ocmd("/OCGs 10 0 R")),
        (21, ocmd("/OCGs [11 0 R]")),
        (22, ocmd("/OCGs [13 0 R] /P /AllOff")),
    ])
}

/// The original: B and E in `/D /OFF`; A and F in an `/AS` entry with `/Event /Print`.
fn states_original() -> Vec<u8> {
    states_file(Some(&format!(
        "<< {GROUPS} /D << /OFF [11 0 R 13 0 R] /AS [<< /Event /Print /OCGs [10 0 R 14 0 R] \
         /Category [/Print] >>] >> >>"
    )))
}

fn render_with(pdf: &[u8], layers: LayerChoice) -> Result<Rendered, ifpdf_render::Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    options.layers = layers;
    ifpdf_render::render(&doc, &page, &options)
}

fn planes(pdf: &[u8], layers: LayerChoice) -> Vec<ifpdf_render::Plane> {
    render_with(pdf, layers).expect("render").plates.planes
}

/// A state set draws as a copy whose `/D` sets those states and that has no `/AS`. Catches
/// `/PrintState` kept in the one-group OCMD branch, `/AS` over the state, a state read by `is_on`
/// but not by `base`, a state set on a group that does not count, an unlisted group reset to
/// `/BaseState` and the whole `/AS` dropped.
#[test]
fn layer_states_draw_as_d() {
    let states = LayerChoice::States([([10, 0], true), ([11, 0], true), ([12, 0], false)].into());
    let copy = states_file(Some(&format!(
        "<< {GROUPS} /D << /OFF [12 0 R 13 0 R 14 0 R] >> >>"
    )));
    let drawn = planes(&states_original(), states);
    assert!(
        drawn == planes(&copy, LayerChoice::Document),
        "the states draw unlike the copy"
    );
    assert!(
        drawn != planes(&states_original(), LayerChoice::Document),
        "the states draw as the file"
    );
}

/// `Absent` draws as a copy without `/OCProperties`, without the notes about the missing key,
/// also where the key is refused. Catches `Absent` read as every group on, built from
/// `layers_absent`, keeping the gs side of the absent reading, and reading `/OCProperties`.
#[test]
fn layers_absent_draws_as_no_properties() {
    let copy = planes(&states_file(None), LayerChoice::Document);
    let rendered = render_with(&states_original(), LayerChoice::Absent).expect("render");
    assert!(
        rendered.plates.planes == copy,
        "Absent draws unlike the copy"
    );
    assert!(
        copy != planes(&states_original(), LayerChoice::Document),
        "the copy draws as the file"
    );
    let notes: Vec<_> = rendered
        .warnings
        .iter()
        .filter(|warning| ["pdf.oc", "pdf.by_standard"].contains(&warning.code))
        .collect();
    assert!(notes.is_empty(), "{notes:?}");
    let refused = states_file(Some("<< /OCGs 5 >>"));
    assert!(common::open(&refused).layers().is_err());
    assert!(planes(&refused, LayerChoice::Absent) == copy);
}

/// An id that is not an OCG of the catalog `/OCGs` is `render.options`. Catches a missing check
/// and a `gen` truncated to a listed id.
#[test]
fn layer_states_unknown_id() {
    let original = states_original();
    let no_properties = states_file(None);
    for (pdf, id) in [
        (&original, [15, 0]),
        (&no_properties, [10, 0]),
        (&original, [10, 65_536]),
    ] {
        let error =
            render_with(pdf, LayerChoice::States([(id, true)].into())).expect_err("a refusal");
        assert_eq!(error.code(), "render.options", "{id:?}: {error}");
    }
}
