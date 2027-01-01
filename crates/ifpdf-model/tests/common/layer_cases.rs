//! The left half of the page is OCG L1 (cyan), the right is the `/OC` under test (magenta),
//! the entry `/Properties /X`.
use ifpdf_model::{Category, Document, ObjId};

use super::Step as S;
use super::cases::{Case, NONE, UNMEASURED, same};
use super::page_cases::first;
use super::{Expect, build, objects, oc_of, stream};

const L1: &str = "10 0 R";
const L2: &str = "11 0 R";
const L3: &str = "12 0 R";

/// A layers file: `/OCProperties {properties}` (none — without the key), `/Properties /X {x}`, the
/// keys of OCG L2 `l2`, the bodies `extra`, free numbers `free`.
pub fn layered(
    properties: Option<&str>,
    x: &str,
    l2: &str,
    extra: &[(u32, &str)],
    free: &[u32],
) -> Vec<u8> {
    let catalog = match properties {
        Some(properties) => format!("<< /Type /Catalog /Pages 2 0 R /OCProperties {properties} >>"),
        None => "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
    };
    let mut list = vec![
        (1, catalog),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Properties << /L1 {L1} /X {x} >> >> /Contents 4 0 R >>"
            ),
        ),
        (
            4,
            stream(
                "",
                "/OC /L1 BDC 1 0 0 0 k 0 0 100 100 re f EMC /OC /X BDC 0 1 0 0 k 100 0 100 100 re f EMC",
            ),
        ),
        (10, "<< /Type /OCG /Name (L1) >>".to_string()),
        (11, format!("<< /Type /OCG /Name (L2) {l2} >>")),
    ];
    list.extend(objects(extra));
    build("1.7", &list, "", free)
}

/// `/OCProperties` with `/OCGs [L1 L2]` and `/D << {d} >>`.
fn props(d: &str) -> String {
    format!("<< /OCGs [{L1} {L2}] /D << {d} >> >>")
}

/// The visibility of the `/X` entry in print.
fn x_visible(doc: &Document) -> Result<bool, String> {
    let page = first(doc)?;
    let fail = |error: ifpdf_model::Error| error.to_string();
    let x = page
        .resources()
        .lookup(Category::Properties, b"X")
        .map_err(fail)?
        .value
        .ok_or("нет /X")?;
    let layers = doc.layers().map_err(fail)?;
    Ok(layers.visible(&oc_of(&x)).map_err(fail)?.value)
}

fn l2_default(doc: &Document) -> Result<bool, String> {
    Ok(doc
        .layers()
        .map_err(|error| error.to_string())?
        .is_on_default(ObjId::new(11, 0)))
}

/// A 'Sloi' row: `visible` is the expectation of the model and Ghostscript (print), `default` —
/// `is_on_default(L2)`, if the row checks it.
#[allow(clippy::too_many_arguments)]
fn row(
    name: &'static str,
    bytes: Vec<u8>,
    visible: bool,
    default: Option<bool>,
    codes: &'static [(S, &'static str)],
    gs: &'static str,
) -> Case {
    Case::new(name, "Слои", bytes, Expect::Accept(codes), gs)
        .ink(visible)
        .check(move |doc| {
            same("X is visible", x_visible(doc)?, visible)?;
            if let Some(default) = default {
                same("is_on_default(L2)", l2_default(doc)?, default)?;
            }
            Ok(())
        })
}

/// A 'by the standard' row: the model sees `visible`, gs in print — the opposite (`ink`); the twin
/// and the pixel comparison — `ifpdf-render/tests/layers.rs`.
fn standard(
    name: &'static str,
    bytes: Vec<u8>,
    visible: bool,
    codes: &'static [(S, &'static str)],
) -> Case {
    Case::new(name, "Слои", bytes, Expect::Accept(codes), CLEAN)
        .ink(!visible)
        .check(move |doc| same("X is visible", x_visible(doc)?, visible))
}

fn refused(
    name: &'static str,
    bytes: Vec<u8>,
    step: S,
    text: &'static str,
    gs: &'static str,
) -> Case {
    Case::new(name, "Слои", bytes, Expect::Refuse(step, text, None), gs)
}

const OC: &[(S, &str)] = &[(S::Layers, "pdf.oc")];
const LAYERS_READING: &[(S, &str)] = &[(S::Layers, "pdf.gs_reading")];
const VISIBLE_OC: &[(S, &str)] = &[(S::Visible, "pdf.oc")];
const VISIBLE_READING: &[(S, &str)] = &[(S::Visible, "pdf.gs_reading")];
const VISIBLE_STANDARD: &[(S, &str)] = &[(S::Visible, "pdf.by_standard")];
const CLEAN: &str = "чисто";

pub fn layers() -> Vec<Case> {
    let print_off = "/Usage << /Print << /PrintState /OFF >> >>";
    let print_on = "/Usage << /Print << /PrintState /ON >> >>";
    let as_print =
        |extra: &str| format!("/AS [<< /Event /Print /OCGs [{L2}] /Category [/Print] {extra} >>]");
    let mut cases = vec![
        row(
            "oc_l2_off",
            layered(Some(&props(&format!("/OFF [{L2}]"))), L2, "", &[], &[]),
            false,
            Some(false),
            NONE,
            CLEAN,
        ),
        row(
            "oc_on_and_off",
            layered(
                Some(&props(&format!("/ON [{L2}] /OFF [{L2}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            false,
            Some(false),
            NONE,
            CLEAN,
        ),
        row(
            "oc_base_off",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [{L1}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            false,
            Some(false),
            OC,
            CLEAN,
        ),
        row(
            "oc_base_off_unlisted",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [{L1}]"))),
                L3,
                "",
                &[(12, "<< /Type /OCG /Name (L3) >>")],
                &[],
            ),
            false,
            None,
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.oc")],
            CLEAN,
        ),
        standard(
            "oc_base_on_on_off",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [{L2}] /OFF [{L2}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.by_standard")],
        )
        .check(|doc| {
            same("X is visible", x_visible(doc)?, true)?;
            same("is_on_default(L2)", l2_default(doc)?, true)
        }),
        standard(
            "base_off_on_off",
            layered(
                Some(&props(&format!(
                    "/BaseState /OFF /ON [{L1} {L2}] /OFF [{L2}]"
                ))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.by_standard")],
        )
        .check(|doc| {
            same("X is visible", x_visible(doc)?, true)?;
            same("is_on_default(L2)", l2_default(doc)?, true)
        }),
        row(
            "base_off_only_off",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [{L1} {L2}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(true),
            OC,
            CLEAN,
        ),
        standard(
            "off_on_base_off_order",
            layered(
                Some(&props(&format!("/OFF [{L2}] /ON [{L2}] /BaseState /OFF"))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.by_standard")],
        )
        .check(|doc| {
            same("X is visible", x_visible(doc)?, true)?;
            same("is_on_default(L2)", l2_default(doc)?, true)
        }),
        row(
            "base_unchanged_off",
            layered(
                Some(&props(&format!("/BaseState /Unchanged /OFF [{L2}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            false,
            Some(false),
            OC,
            CLEAN,
        ),
        row(
            "base_bad_name",
            layered(
                Some(&props(&format!("/BaseState /Foo /ON [{L1}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(true),
            OC,
            CLEAN,
        ),
        row(
            "oc_d_missing",
            layered(Some(&format!("<< /OCGs [{L1} {L2}] >>")), L2, "", &[], &[]),
            true,
            Some(true),
            OC,
            CLEAN,
        ),
        row(
            "oc_d_not_dict",
            layered(
                Some(&format!("<< /OCGs [{L1} {L2}] /D [1] >>")),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(true),
            OC,
            CLEAN,
        ),
        row(
            "oc_off_not_array",
            layered(Some(&props(&format!("/OFF {L2}"))), L2, "", &[], &[]),
            true,
            Some(true),
            OC,
            CLEAN,
        ),
        row(
            "oc_ocgs_missing",
            layered(
                Some(&format!("<< /D << /OFF [{L2}] >> >>")),
                L2,
                "",
                &[],
                &[],
            ),
            false,
            Some(false),
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.oc")],
            CLEAN,
        ),
        row(
            "oc_ocgs_missing_ref",
            layered(
                Some(&format!(
                    "<< /OCGs [{L1} {L2} 500 0 R] /D << /OFF [{L2}] >> >>"
                )),
                L2,
                "",
                &[],
                &[],
            ),
            false,
            Some(false),
            NONE,
            CLEAN,
        ),
        Case::new(
            "oc_off_missing_ref",
            "Слои",
            layered(
                Some(&props(&format!("/OFF [{L2} 9 1 R]"))),
                L2,
                "",
                &[],
                &[9],
            ),
            Expect::Accept(&[(S::Layers, "pdf.missing_object")]),
            "Attempt to dereference a free object",
        ),
        Case::new(
            "on_elem_beyond",
            "Слои",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [500 0 R {L1}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            Expect::Accept(&[(S::Layers, "pdf.missing_object"), (S::Layers, "pdf.oc")]),
            "invalid object number",
        ),
        Case::new(
            "on_elem_free",
            "Слои",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [9 1 R {L1}]"))),
                L2,
                "",
                &[],
                &[9],
            ),
            Expect::Accept(&[(S::Layers, "pdf.missing_object"), (S::Layers, "pdf.oc")]),
            "Attempt to dereference a free object",
        ),
        row(
            "on_elem_beyond_baseon",
            layered(
                Some(&props(&format!("/ON [500 0 R {L1}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "on_free_baseon",
            layered(
                Some(&props(&format!("/ON [9 1 R {L1}]"))),
                L2,
                "",
                &[],
                &[9],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "on_free_baseunch",
            layered(
                Some(&props(&format!("/BaseState /Unchanged /ON [9 1 R {L1}]"))),
                L2,
                "",
                &[],
                &[9],
            ),
            true,
            Some(true),
            OC,
            CLEAN,
        ),
        row(
            "on_notarray_baseon",
            layered(Some(&props("/ON 5")), L2, "", &[], &[]),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "oc_not_in_ocgs",
            layered(
                Some(&props(&format!("/OFF [{L3}]"))),
                L3,
                "",
                &[(12, "<< /Type /OCG /Name (L3) >>")],
                &[],
            ),
            false,
            Some(true),
            VISIBLE_OC,
            CLEAN,
        ),
        // An intent without View — by the standard (§8.11.2.3), gs hides.
        standard(
            "oc_intent_design",
            layered(
                Some(&props(&format!("/OFF [{L2}]"))),
                L2,
                "/Intent /Design",
                &[],
                &[],
            ),
            true,
            VISIBLE_STANDARD,
        ),
        row(
            "oc_d_intent_design",
            layered(
                Some(&props(&format!("/Intent /Design /OFF [{L2}]"))),
                L2,
                "",
                &[],
                &[],
            ),
            false,
            Some(false),
            OC,
            CLEAN,
        ),
        // `/D /Intent` not `/View` — a violation (Table 99), the OCG intents are not taken into
        // account, as in gs.
        row(
            "oc_d_intent_design_ocg_design",
            layered(
                Some(&props(&format!("/Intent /Design /OFF [{L2}]"))),
                L2,
                "/Intent /Design",
                &[],
                &[],
            ),
            false,
            Some(false),
            OC,
            CLEAN,
        ),
        row(
            "oc_d_intent_array_view_ocg_design",
            layered(
                Some(&props(&format!("/Intent [/View] /OFF [{L2}]"))),
                L2,
                "/Intent /Design",
                &[],
                &[],
            ),
            false,
            Some(false),
            OC,
            CLEAN,
        ),
        // `/D /Intent /View` — the same as no key: §8.11.2.3 applies.
        standard(
            "oc_d_intent_view_ocg_design",
            layered(
                Some(&props(&format!("/Intent /View /OFF [{L2}]"))),
                L2,
                "/Intent /Design",
                &[],
                &[],
            ),
            true,
            VISIBLE_STANDARD,
        ),
        row(
            "oc_rbgroups_both_on",
            layered(
                Some(&props(&format!("/RBGroups [[{L1} {L2}]]"))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "as_in_configs_only",
            layered(
                Some(&format!(
                    "<< /OCGs [{L1} {L2}] /D << >> /Configs [<< /OFF [{L2}] >>] >>"
                )),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "oc_as_print",
            layered(Some(&props(&as_print(""))), L2, print_off, &[], &[]),
            false,
            Some(true),
            LAYERS_READING,
            CLEAN,
        ),
        row(
            "oc_as_view",
            layered(
                Some(&props(&format!(
                    "/AS [<< /Event /View /OCGs [{L2}] /Category [/View] >>]"
                ))),
                L2,
                "/Usage << /View << /ViewState /OFF >> >>",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "oc_as_print_on_over_off",
            layered(
                Some(&props(&format!("/OFF [{L2}] {}", as_print("")))),
                L2,
                print_on,
                &[],
                &[],
            ),
            true,
            Some(false),
            LAYERS_READING,
            CLEAN,
        ),
        row(
            "oc_as_print_no_usage",
            layered(
                Some(&props(&format!("/OFF [{L2}] {}", as_print("")))),
                L2,
                "",
                &[],
                &[],
            ),
            true,
            Some(false),
            LAYERS_READING,
            CLEAN,
        ),
        row(
            "as_print_subtype_only_doff",
            layered(
                Some(&props(&format!("/OFF [{L2}] {}", as_print("")))),
                L2,
                "/Usage << /Print << /Subtype /Trapping >> >>",
                &[],
                &[],
            ),
            true,
            Some(false),
            LAYERS_READING,
            CLEAN,
        ),
        row(
            "as_print_cat_view",
            layered(
                Some(&props(&format!(
                    "/AS [<< /Event /Print /OCGs [{L2}] /Category [/View] >>]"
                ))),
                L2,
                "/Usage << /Print << /PrintState /ON >> /View << /ViewState /OFF >> >>",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "as_view_cat_print",
            layered(
                Some(&props(&format!(
                    "/AS [<< /Event /View /OCGs [{L2}] /Category [/Print] >>]"
                ))),
                L2,
                print_off,
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "as_view_zoom",
            layered(
                Some(&props(&format!(
                    "/AS [<< /Event /View /OCGs [{L2}] /Category [/Zoom] >>]"
                ))),
                L2,
                "/Usage << /Zoom << /min 0 /max 1 >> >>",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "oc_as_export",
            layered(
                Some(&props(&format!(
                    "/AS [<< /Event /Export /OCGs [{L2}] /Category [/Export] >>]"
                ))),
                L2,
                "/Usage << /Export << /ExportState /OFF >> >>",
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "as_print_no_ocgs",
            layered(
                Some(&props("/AS [<< /Event /Print /Category [/Print] >>]")),
                L2,
                print_off,
                &[],
                &[],
            ),
            true,
            Some(true),
            NONE,
            CLEAN,
        ),
        row(
            "as_twice",
            layered(
                Some(&props(&format!(
                    "/AS [<< /Event /Print /OCGs [{L2}] /Category [/Print] >> << /Event /Print /OCGs [{L2}] /Category [/Print] >>]"
                ))),
                L2,
                print_off,
                &[],
                &[],
            ),
            false,
            Some(true),
            LAYERS_READING,
            CLEAN,
        ),
        Case::new(
            "as_elem_beyond",
            "Слои",
            layered(
                Some(&props(
                    "/AS [<< /Event /Print /OCGs [500 0 R] /Category [/Print] >>]",
                )),
                L2,
                "",
                &[],
                &[],
            ),
            Expect::Accept(&[(S::Layers, "pdf.missing_object")]),
            "invalid object number",
        ),
    ];
    let ocmd = |p: &str| format!("<< /Type /OCMD /OCGs [{L1} {L2}] {p} >>");
    for (name, p, visible) in [
        ("ocmd_default", "", true),
        ("ocmd_allon", "/P /AllOn", false),
        ("ocmd_anyoff", "/P /AnyOff", true),
        ("ocmd_alloff", "/P /AllOff", false),
    ] {
        let body = ocmd(p);
        cases.push(row(
            name,
            layered(
                Some(&props(&format!("/OFF [{L2}]"))),
                "13 0 R",
                "",
                &[(13, &body)],
                &[],
            ),
            visible,
            None,
            NONE,
            CLEAN,
        ));
    }
    // `/P` and `/Type` of an OCG inside an OCMD — by reference: dereferenced, as everywhere.
    //
    cases.extend([
        row(
            "ocmd_p_ref",
            layered(
                Some(&props(&format!("/OFF [{L2}]"))),
                "13 0 R",
                "",
                &[(13, &ocmd("/P 9 0 R")), (9, "/AllOff")],
                &[],
            ),
            false,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_type_ref",
            layered(
                Some(&format!(
                    "<< /OCGs [{L1} {L2} {L3}] /D << /OFF [{L3}] >> >>"
                )),
                "13 0 R",
                "",
                &[
                    (12, "<< /Type 14 0 R /Name (L3) >>"),
                    (13, &format!("<< /Type /OCMD /OCGs [{L3}] >>")),
                    (14, "/OCG"),
                ],
                &[],
            ),
            false,
            None,
            NONE,
            CLEAN,
        ),
    ]);
    let d_off = props(&format!("/OFF [{L2}]"));
    let with_x = |x: &str| layered(Some(&d_off), "13 0 R", "", &[(13, x)], &[]);
    cases.extend([
        row(
            "ocmd_single_dict",
            with_x(&format!("<< /Type /OCMD /OCGs {L2} >>")),
            false,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_empty",
            with_x("<< /Type /OCMD /OCGs [] >>"),
            true,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_null_only",
            with_x("<< /Type /OCMD /OCGs [null] >>"),
            true,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_no_ocgs",
            with_x("<< /Type /OCMD >>"),
            true,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_bad_p",
            with_x(&format!("<< /Type /OCMD /OCGs [{L2}] /P /Foo >>")),
            false,
            None,
            VISIBLE_OC,
            CLEAN,
        ),
        Case::new(
            "ocmd_missing_ref",
            "Слои",
            layered(
                Some(&d_off),
                "13 0 R",
                "",
                &[(13, "<< /Type /OCMD /OCGs [9 1 R] >>")],
                &[9],
            ),
            Expect::Accept(&[(S::Visible, "pdf.missing_object")]),
            "Attempt to dereference a free object",
        ),
        Case::new(
            "ocmd_missing_ref_and_off",
            "Слои",
            layered(
                Some(&d_off),
                "13 0 R",
                "",
                &[(13, &format!("<< /Type /OCMD /OCGs [9 1 R {L2}] >>"))],
                &[9],
            ),
            Expect::Accept(&[(S::Visible, "pdf.missing_object")]),
            "Attempt to dereference a free object",
        ),
        standard(
            "ocmd_ve_and",
            with_x(&format!("<< /Type /OCMD /VE [/And {L1} {L2}] >>")),
            false,
            VISIBLE_STANDARD,
        ),
        standard(
            "ocmd_ve_nested",
            with_x(&format!("<< /Type /OCMD /VE [/Or [/Not {L1}] {L2}] >>")),
            false,
            VISIBLE_STANDARD,
        ),
        standard(
            "ocmd_ve_over_p",
            with_x(&format!(
                "<< /Type /OCMD /OCGs [{L1} {L2}] /P /AllOn /VE [/Or {L1} {L2}] >>"
            )),
            true,
            VISIBLE_STANDARD,
        ),
        row(
            "ocmd_ve_not_l2",
            with_x(&format!("<< /Type /OCMD /VE [/Not {L2}] >>")),
            true,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_ve_or",
            with_x(&format!("<< /Type /OCMD /VE [/Or {L1} {L2}] >>")),
            true,
            None,
            NONE,
            CLEAN,
        ),
        row(
            "ocmd_ve_bad_op",
            with_x(&format!("<< /Type /OCMD /VE [/Xor {L1} {L2}] >>")),
            true,
            None,
            VISIBLE_OC,
            CLEAN,
        ),
        row(
            "ocmd_no_type",
            with_x(&format!("<< /OCGs [{L2}] /P /AllOn >>")),
            true,
            None,
            VISIBLE_OC,
            CLEAN,
        ),
        row(
            "oc_wrong_type",
            with_x(&format!("<< /Type /Foo /OCGs [{L2}] >>")),
            true,
            None,
            VISIBLE_OC,
            CLEAN,
        ),
        row(
            "oc_ocg_no_type",
            layered(
                Some(&format!(
                    "<< /OCGs [{L1} {L2}] /D << /OFF [{L2} 13 0 R] >> >>"
                )),
                "13 0 R",
                "",
                &[(13, "<< /Name (L4) >>")],
                &[],
            ),
            true,
            None,
            VISIBLE_OC,
            CLEAN,
        ),
        // Without /OCProperties — by the standard (§8.11.4.2), gs hides.
        standard(
            "oc_no_ocproperties_ocg_off",
            layered(
                None,
                "13 0 R",
                "",
                &[(13, &format!("<< /Type /OCMD /OCGs [{L2}] /P /AllOff >>"))],
                &[],
            ),
            true,
            &[(S::Visible, "pdf.oc"), (S::Visible, "pdf.by_standard")],
        ),
        // An OCMD as a dictionary with /Usage /Print without /AS (S1) — by the standard.
        //
        standard(
            "ocmd_dict_usage_no_as",
            layered(
                Some(&props("")),
                "13 0 R",
                "/Usage << /Print << /PrintState /OFF >> >>",
                &[(13, &format!("<< /Type /OCMD /OCGs {L2} >>"))],
                &[],
            ),
            true,
            VISIBLE_STANDARD,
        ),
        // An OCG from /AS without /PrintState — the state does not change (§8.11.4.4), an OCMD as
        // a dictionary is hidden, as in gs.
        row(
            "ocmd_dict_as_no_print_state",
            layered(
                Some(&props(&format!("/OFF [{L2}] {}", as_print("")))),
                "13 0 R",
                "",
                &[(13, &format!("<< /Type /OCMD /OCGs {L2} >>"))],
                &[],
            ),
            false,
            Some(false),
            LAYERS_READING,
            CLEAN,
        ),
        // An OCG from /AS of an OCMD as a dictionary: /P /AllOff reads the state OFF that /AS sets,
        // so the OCMD is visible (§8.11.2.2); gs reads /Usage over /P.
        standard(
            "ocmd_dict_as_alloff",
            layered(
                Some(&props(&as_print(""))),
                "13 0 R",
                print_off,
                &[(13, &format!("<< /Type /OCMD /OCGs {L2} /P /AllOff >>"))],
                &[],
            ),
            true,
            &[
                (S::Layers, "pdf.gs_reading"),
                (S::Visible, "pdf.by_standard"),
            ],
        )
        .check(|doc| {
            same("X is visible", x_visible(doc)?, true)?;
            same("is_on_default(L2)", l2_default(doc)?, true)
        }),
        // An OCMD as an array reads the state ON that /AS sets; gs leaves /AS out.
        standard(
            "ocmd_array_as_print",
            layered(
                Some(&props(&format!("/OFF [{L2}] {}", as_print("")))),
                "13 0 R",
                "/Usage << /Print << /PrintState /ON >> >>",
                &[(13, &format!("<< /Type /OCMD /OCGs [{L2}] >>"))],
                &[],
            ),
            true,
            &[
                (S::Layers, "pdf.gs_reading"),
                (S::Visible, "pdf.by_standard"),
            ],
        )
        .check(|doc| {
            same("X is visible", x_visible(doc)?, true)?;
            same("is_on_default(L2)", l2_default(doc)?, false)
        }),
        // /OCGs null with /BaseState /OFF — the absent key, /P has no effect, the OCMD is visible
        // (ISO 32000-2 §7.3.7, Table 97); gs reads it by /BaseState and hides it (`s1103_oc`
        // `ocgs_n`).
        standard(
            "ocmd_null_base_off",
            layered(
                Some(&props(&format!("/BaseState /OFF /ON [{L1}]"))),
                "13 0 R",
                "",
                &[(13, "<< /Type /OCMD /OCGs null >>")],
                &[],
            ),
            true,
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.by_standard")],
        )
        .check(|doc| {
            same("X is visible", x_visible(doc)?, true)?;
            same("is_on_default(L2)", l2_default(doc)?, false)
        }),
        // Z1 `p_not_name_int_l2`: /P not a name — the OCMD is visible, as in gs.
        row(
            "ocmd_p_not_name",
            with_x(&format!("<< /Type /OCMD /OCGs [{L2}] /P 5 >>")),
            true,
            None,
            VISIBLE_OC,
            CLEAN,
        ),
        // Z1 `off_direct_matches_direct`: a direct OCG is object 0, as in gs.
        row(
            "ocmd_direct_ocg_off_direct",
            layered(
                Some(&props("/OFF [<< /Type /OCG /Name (D) >>]")),
                "13 0 R",
                "",
                &[(13, "<< /Type /OCMD /OCGs << /Type /OCG /Name (D) >> >>")],
                &[],
            ),
            false,
            Some(true),
            &[(S::Layers, "pdf.oc"), (S::Visible, "pdf.oc")],
            CLEAN,
        ),
        Case::new(
            "oc_prop_missing",
            "Слои",
            layered(Some(&d_off), "9 1 R", "", &[], &[9]),
            Expect::Accept(&[(S::Lookup, "pdf.missing_object")]),
            "Attempt to dereference a free object",
        ),
        Case::new(
            "oc_properties_absent",
            "Слои",
            layered(None, L2, "", &[], &[]),
            Expect::Accept(VISIBLE_OC),
            UNMEASURED,
        )
        .check(|doc| {
            let layers = doc.layers().map_err(|error| error.to_string())?;
            same("declared", layers.declared(), false)?;
            same("групп", layers.groups().len(), 0)?;
            same("L2", layers.is_on(ObjId::new(11, 0)), true)?;
            same("X is visible", x_visible(doc)?, true)
        }),
    ]);
    cases
}
