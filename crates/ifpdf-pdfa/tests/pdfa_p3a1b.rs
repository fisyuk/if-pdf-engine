//!
//! 1) on synthetics of parts 1–3.
//!
//! Relation 1: the violated P3a-1a and P3a-1b rules = the targets of the case (the rules with
//! status `Checked` are compared; the rules outside `DONE` are skipped). Relation 2: the same as
//! for veraPDF 1.30.4 (`PDFE_VERAPDF`), except the pairs of T rows (`exceptions`); 'unchecked' is
//! not compared.
mod common;

use std::collections::BTreeSet;

use common::content::{
    annotated, catalogued, file, form, page, part_number, report, stream, tail_of,
};
use common::verapdf::verapdf_utc;
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Level, Part, Report, Status};
use ifpdf_pdfa::{A1B, A2B, A3B, RULES};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

struct Case {
    name: &'static str,
    file: Vec<u8>,
    /// Tails of the violated rules by parts 1, 2, 3.
    targets: [Vec<&'static str>; 3],
}

/// Targets: part 1 and parts 2/3.
fn t(one: &[&'static str], two: &[&'static str]) -> [Vec<&'static str>; 3] {
    [one.to_vec(), two.to_vec(), two.to_vec()]
}

fn case(name: &'static str, file: Vec<u8>, targets: [Vec<&'static str>; 3]) -> Case {
    Case {
        name,
        file,
        targets,
    }
}

/// A page with `ExtGState` `/G0` (a direct dictionary with addition `state`) and a drawing after
/// `gs`; `extras` are from object 5.
fn gs(state: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
    page(
        &format!("/ExtGState << /G0 << /Type /ExtGState {state} >> >>"),
        b"/G0 gs 0 0 10 10 re f",
        extras,
    )
}

const GROUP: &str = "/Group << /S /Transparency >>";

/// OPI 2.0 (a dictionary, ISO 32000-1, 14.11.7).
const OPI: &str = "/OPI << /2.0 << /Type /OPI /Version 2.0 /F (x.tif) /Inks /full_color >> >>";

/// A soft mask form `/G`: a transparency group with addition `dict`.
fn g_form(dict: &str) -> Vec<u8> {
    form(&format!("{GROUP} {dict}"), b"0 0 1 1 re f")
}

/// A 1×1 DeviceGray image with bits `bits` and addition `dict`.
fn image(bits: u8, dict: &str) -> Vec<u8> {
    let data: &[u8] = if bits == 16 { b"\0\0" } else { b"\0" };
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent {bits} {dict}"
        ),
        data,
    )
}

/// A 1×1 mask with bits `bits`.
fn mask(bits: u8) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true \
             /BitsPerComponent {bits}"
        ),
        b"\0",
    )
}

/// The page draws XObject 5 (`/X0 Do`); `extras` are from object 5.
fn drawn(extras: Vec<Vec<u8>>) -> Vec<u8> {
    page(
        "/XObject << /X0 5 0 R >>",
        b"q 10 0 0 10 0 0 cm /X0 Do Q",
        extras,
    )
}

/// XObject 5 in the page resources without `Do`.
fn unused(extras: Vec<Vec<u8>>) -> Vec<u8> {
    page("/XObject << /X0 5 0 R >>", b"0 0 10 10 re f", extras)
}

/// A page with a 1×1 inline image with dictionary `dict`.
fn inline(dict: &str) -> Vec<u8> {
    let mut content = format!("q 10 0 0 10 0 0 cm BI /W 1 /H 1 {dict} ID ").into_bytes();
    content.extend_from_slice(b"\0\nEI Q");
    page("", &content, vec![])
}

/// A type 1 halftone with addition `extra`.
fn screen(extra: &str) -> String {
    format!(
        "<< /Type /Halftone /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round \
         {extra} >>"
    )
}

/// A type 5 halftone: `/Default` of type 1 and components `parts`.
fn type5(parts: &str) -> String {
    type5_default(false, parts)
}

/// A type 5 halftone: `/Default` of type 1 with or without a transfer function and components
/// `parts`.
fn type5_default(function: bool, parts: &str) -> String {
    format!(
        "<< /Type /Halftone /HalftoneType 5 /Default {} {parts} >>",
        screen(identity(function))
    )
}

/// The transfer function key `/Identity` or nothing.
fn identity(function: bool) -> &'static str {
    if function {
        "/TransferFunction /Identity"
    } else {
        ""
    }
}

/// A type 5 component `colorant` with or without a transfer function; `default` is the function at
/// `/Default`.
fn transfer(default: bool, colorant: &str, function: bool) -> Vec<u8> {
    gs(
        &format!(
            "/HT {}",
            type5_default(
                default,
                &format!("/{colorant} {}", screen(identity(function)))
            )
        ),
        vec![],
    )
}

/// A shading pattern `/P0` (object 5) with `/ExtGState` `state`; `extras` are from object 6.
fn shading_pattern(state: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![
        format!(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray \
             /Coords [0 0 10 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] \
             /N 1 >> >> /ExtGState << /Type /ExtGState {state} >> >>"
        )
        .into_bytes(),
    ];
    objects.extend(extras);
    page(
        "/Pattern << /P0 5 0 R >>",
        b"/Pattern cs /P0 scn 0 0 10 10 re f",
        objects,
    )
}

/// Layer 5 is off; resources 9: `ExtGState` `/T` with `/TR`, image `/Im` (7) with `/Interpolate
/// true`, form `/F2` (8) with `/OPI`, hidden form `/H` (6); `content` is the page's, `page` is an
/// addition to its dictionary, `extras` are from object 10.
fn hidden(content: &[u8], page: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /OCG /Name (L) >>".to_vec(),
        form("/OC 5 0 R /Resources 9 0 R", b"/T gs /Im Do /F2 Do foo"),
        image(8, "/Interpolate true"),
        form(OPI, b"0 0 1 1 re f"),
        b"<< /ExtGState << /T << /Type /ExtGState /TR /Identity >> >> \
          /XObject << /H 6 0 R /Im 7 0 R /F2 8 0 R >> /Properties << /L 5 0 R >> >>"
            .to_vec(),
    ];
    objects.extend(extras);
    catalogued(
        "/OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>",
        "",
        &format!("/Resources 9 0 R {page}"),
        content,
        objects,
    )
}

/// Targets of the hidden: `/TR`, `/Interpolate`, `/OPI` of the form, an unknown operator.
fn hidden_targets() -> [Vec<&'static str>; 3] {
    t(
        &["6.2.8-1", "6.2.4-3", "6.2.4-2", "6.2.10-1"],
        &["6.2.5-1", "6.2.8-3", "6.2.9-1", "6.2.2-1"],
    )
}

fn cases() -> Vec<Case> {
    let none = || t(&[], &[]);
    let tr = || t(&["6.2.8-1"], &["6.2.5-1"]);
    let intent = || t(&["6.2.9-1"], &["6.2.6-1"]);
    let tf = || t(&[], &["6.2.5-6"]);
    let opi_form = || t(&["6.2.4-2"], &["6.2.9-1"]);
    let smask_g = |dict: &str| gs("/SMask << /S /Luminosity /G 5 0 R >>", vec![g_form(dict)]);
    vec![
        // `ExtGState`.
        case("tr_identity", gs("/TR /Identity", vec![]), tr()),
        case("tr2_default", gs("/TR2 /Default", vec![]), none()),
        case(
            "tr2_identity",
            gs("/TR2 /Identity", vec![]),
            t(&["6.2.8-2"], &["6.2.5-2"]),
        ),
        case("htp", gs("/HTP [0 0]", vec![]), t(&[], &["6.2.5-3"])),
        case("tr_null", gs("/TR null", vec![]), none()),
        case(
            "tr_unused",
            page(
                "/ExtGState << /G0 << /Type /ExtGState /TR /Identity >> >>",
                b"0 0 10 10 re f",
                vec![],
            ),
            none(),
        ),
        case(
            "tr_in_g_form",
            gs(
                "/SMask << /S /Luminosity /G 5 0 R >>",
                vec![form(
                    &format!(
                        "{GROUP} /Resources << /ExtGState << /T << /Type /ExtGState \
                         /TR /Identity >> >> >>"
                    ),
                    b"/T gs 0 0 1 1 re f",
                )],
            ),
            t(&["6.2.8-1", "6.4-1", "6.4-3"], &["6.2.5-1"]),
        ),
        case(
            "tr_in_annotation",
            annotated(
                "/Subtype /Square /F 4",
                "6 0 R",
                vec![form(
                    "/Resources << /ExtGState << /T << /Type /ExtGState /TR /Identity >> >> >>",
                    b"/T gs 0 0 1 1 re f",
                )],
            ),
            tr(),
        ),
        case(
            "tr_in_shading_pattern",
            shading_pattern("/TR /Identity", vec![]),
            tr(),
        ),
        case(
            "smask_tr",
            gs(
                "/SMask << /S /Luminosity /G 5 0 R /TR /Identity >>",
                vec![g_form("")],
            ),
            t(&["6.4-1", "6.4-3"], &[]),
        ),
        // Halftones.
        case(
            "ht_type1",
            gs(&format!("/HT {}", screen("")), vec![]),
            none(),
        ),
        case(
            "ht_type6",
            gs(
                "/HT 5 0 R",
                vec![stream(
                    "/Type /Halftone /HalftoneType 6 /Width 1 /Height 1",
                    b"\0",
                )],
            ),
            t(&[], &["6.2.5-4"]),
        ),
        case(
            "ht_type5_type6",
            gs(
                &format!("/HT {}", type5("/Cyan 5 0 R")),
                vec![stream(
                    "/Type /Halftone /HalftoneType 6 /Width 1 /Height 1",
                    b"\0",
                )],
            ),
            t(&[], &["6.2.5-4"]),
        ),
        case(
            "ht_name_type1",
            gs(&format!("/HT {}", screen("/HalftoneName (x)")), vec![]),
            t(&[], &["6.2.5-5"]),
        ),
        case(
            "ht_name_component",
            gs(
                &format!(
                    "/HT {}",
                    type5(&format!("/Cyan {}", screen("/HalftoneName (x)")))
                ),
                vec![],
            ),
            t(&[], &["6.2.5-5"]),
        ),
        case(
            "ht_tf_top",
            gs(
                &format!("/HT {}", screen("/TransferFunction /Identity")),
                vec![],
            ),
            tf(),
        ),
        case(
            "ht_tf_type5_top",
            gs(
                &format!(
                    "/HT << /Type /Halftone /HalftoneType 5 /TransferFunction /Identity \
                     /Default {} >>",
                    screen("")
                ),
                vec![],
            ),
            tf(),
        ),
        // Uses of `TransferFunction` (T44): forbidden on a primary one, required on a non-primary
        // one, on `/Default` required only with a non-primary component.
        case("ht_tf_cyan", transfer(false, "Cyan", true), tf()),
        case("ht_tf_cyan_none", transfer(false, "Cyan", false), none()),
        case("ht_tf_gray", transfer(false, "Gray", true), tf()),
        case("ht_tf_red", transfer(false, "Red", true), tf()),
        case("ht_tf_green", transfer(false, "Green", true), tf()),
        case("ht_tf_blue", transfer(false, "Blue", true), tf()),
        case("ht_tf_red_none", transfer(false, "Red", false), none()),
        case("ht_tf_spot", transfer(true, "Spot1", true), none()),
        case("ht_tf_spot_none", transfer(true, "Spot1", false), tf()),
        case(
            "ht_tf_spot_default_none",
            transfer(false, "Spot1", true),
            tf(),
        ),
        // One component with a function (object 5) under a non-primary and a primary name — a
        // measurement of the P3a-1b corpus (T44).
        case(
            "ht_tf_shared",
            gs(
                &format!("/HT {}", type5("/Spot1 5 0 R /Black 5 0 R")),
                vec![screen("/TransferFunction /Identity").into_bytes()],
            ),
            tf(),
        ),
        case(
            "ht_tf_shared_default",
            gs(
                "/HT << /Type /Halftone /HalftoneType 5 /Default 5 0 R /Black 5 0 R >>",
                vec![screen("/TransferFunction /Identity").into_bytes()],
            ),
            tf(),
        ),
        case(
            "ht_tf_shared_primary_first",
            gs(
                &format!("/HT {}", type5("/Black 5 0 R /Spot1 5 0 R")),
                vec![screen("/TransferFunction /Identity").into_bytes()],
            ),
            tf(),
        ),
        case(
            "ht_tf_default",
            gs(&format!("/HT {}", type5_default(true, "")), vec![]),
            tf(),
        ),
        case(
            "ht_tf_default_none",
            gs(&format!("/HT {}", type5("")), vec![]),
            none(),
        ),
        // Intents.
        case("ri_foo", gs("/RI /Foo", vec![]), intent()),
        case(
            "image_intent_foo",
            drawn(vec![image(8, "/Intent /Foo")]),
            intent(),
        ),
        case(
            "ri_operator_foo",
            page("", b"/Foo ri 0 0 10 10 re f", vec![]),
            intent(),
        ),
        case(
            "inline_intent_foo",
            inline("/CS /G /BPC 8 /Intent /Foo"),
            intent(),
        ),
        case(
            "ri_operator_perceptual",
            page("", b"/Perceptual ri 0 0 10 10 re f", vec![]),
            none(),
        ),
        case(
            "ocg_intent_view",
            catalogued(
                "/OCProperties << /OCGs [5 0 R] /D << /Order [5 0 R] >> >>",
                "",
                "/Resources << >>",
                b"0 0 10 10 re f",
                vec![b"<< /Type /OCG /Name (L) /Intent /View >>".to_vec()],
            ),
            none(),
        ),
        // Images.
        case(
            "image_alternates",
            drawn(vec![
                image(8, "/Alternates [<< /Image 6 0 R >>]"),
                image(8, ""),
            ]),
            t(&["6.2.4-1"], &["6.2.8-1"]),
        ),
        case(
            "image_opi",
            drawn(vec![image(8, OPI)]),
            t(&["6.2.4-2"], &["6.2.8-2"]),
        ),
        case(
            "image_interpolate_true",
            drawn(vec![image(8, "/Interpolate true")]),
            t(&["6.2.4-3"], &["6.2.8-3"]),
        ),
        case(
            "image_interpolate_false",
            drawn(vec![image(8, "/Interpolate false")]),
            none(),
        ),
        case(
            "inline_interpolate_true",
            inline("/CS /G /BPC 8 /I true"),
            t(&["6.2.4-3"], &["6.2.8-3"]),
        ),
        case(
            "image_bpc16",
            drawn(vec![image(16, "")]),
            t(&["6.2.4-4"], &[]),
        ),
        case(
            "image_bpc3",
            drawn(vec![image(3, "")]),
            t(&["6.2.4-4"], &["6.2.8-4"]),
        ),
        case(
            "mask_bpc2",
            drawn(vec![mask(2)]),
            t(&["6.2.4-5"], &["6.2.8-5"]),
        ),
        case(
            "inline_mask_bpc2",
            inline("/IM true /BPC 2"),
            t(&["6.2.4-5"], &["6.2.8-5"]),
        ),
        // Inline image lexis: the bits are not a mask, JPX.
        case(
            "inline_bpc3",
            inline("/CS /G /BPC 3"),
            t(&["6.2.4-4"], &["6.2.8-4"]),
        ),
        case(
            "inline_jpx",
            inline("/CS /G /BPC 8 /F /JPXDecode"),
            t(&["5.1-1"], &[]),
        ),
        case(
            "smask_interpolate",
            drawn(vec![
                image(8, "/SMask 6 0 R"),
                image(8, "/Interpolate true"),
            ]),
            t(&["6.4-2", "6.2.4-3"], &["6.2.8-3"]),
        ),
        case(
            "mask_stream_bpc2",
            drawn(vec![image(8, "/Mask 6 0 R"), mask(2)]),
            t(&["6.2.4-5"], &["6.2.8-5"]),
        ),
        case(
            "thumb_interpolate",
            file(
                "",
                "/Resources << >> /Thumb 5 0 R",
                b"0 0 10 10 re f",
                vec![image(8, "/Interpolate true")],
            ),
            none(),
        ),
        case("unused_image_opi", unused(vec![image(8, OPI)]), none()),
        // Forms, `/Ref`, PostScript XObjects.
        case(
            "form_opi",
            drawn(vec![form(OPI, b"0 0 1 1 re f")]),
            opi_form(),
        ),
        case(
            "form_ps",
            drawn(vec![
                form("/PS 6 0 R", b"0 0 1 1 re f"),
                stream("", b"0 0 moveto"),
            ]),
            t(&["6.2.5-1"], &["6.2.9-1"]),
        ),
        case(
            "form_subtype2_ps",
            drawn(vec![form("/Subtype2 /PS", b"0 0 1 1 re f")]),
            t(&["6.2.5-1"], &["6.2.9-1"]),
        ),
        case(
            "form_ref",
            drawn(vec![form(
                "/Ref << /F (other.pdf) /Page 0 >>",
                b"0 0 1 1 re f",
            )]),
            t(&["6.2.6-1"], &["6.2.9-2"]),
        ),
        case(
            "ps_xobject",
            drawn(vec![stream("/Type /XObject /Subtype /PS", b"0 0 moveto")]),
            t(&["6.2.7-1"], &["6.2.9-3"]),
        ),
        // Unused PostScript XObjects and `/Ref` — measurement T50.
        case(
            "unused_ps_xobject",
            unused(vec![stream("/Type /XObject /Subtype /PS", b"0 0 moveto")]),
            none(),
        ),
        case(
            "unused_form_ref",
            unused(vec![form(
                "/Ref << /F (other.pdf) /Page 0 >>",
                b"0 0 1 1 re f",
            )]),
            none(),
        ),
        case(
            "annotation_form_opi",
            annotated(
                "/Subtype /Square /F 4",
                "6 0 R",
                vec![form(OPI, b"0 0 1 1 re f")],
            ),
            opi_form(),
        ),
        case(
            "g_form_opi",
            smask_g(OPI),
            t(&["6.2.4-2", "6.4-1", "6.4-3"], &["6.2.9-1"]),
        ),
        case(
            "shading_pattern_g_opi",
            shading_pattern("/SMask << /S /Luminosity /G 6 0 R >>", vec![g_form(OPI)]),
            t(&["6.2.4-2", "6.4-1", "6.4-3"], &["6.2.9-1"]),
        ),
        // Transparency.
        case(
            "bm_foo",
            gs("/BM /Foo", vec![]),
            t(&["6.4-4"], &["6.2.10-1"]),
        ),
        case(
            "bm_array_foo_multiply",
            gs("/BM [/Foo /Multiply]", vec![]),
            t(&["6.4-4"], &["6.2.10-1"]),
        ),
        case(
            "bm_array_multiply",
            gs("/BM [/Multiply]", vec![]),
            t(&["6.4-4"], &[]),
        ),
        case(
            "bm_multiply",
            gs("/BM /Multiply", vec![]),
            t(&["6.4-4"], &[]),
        ),
        case("bm_compatible", gs("/BM /Compatible", vec![]), none()),
        case("bm_empty_array", gs("/BM []", vec![]), none()),
        case("ca_stroke_half", gs("/CA 0.5", vec![]), t(&["6.4-5"], &[])),
        case("ca_fill_half", gs("/ca 0.5", vec![]), t(&["6.4-6"], &[])),
        case("ca_one", gs("/CA 1 /ca 1.0", vec![]), none()),
        case(
            "ca_almost_one",
            gs("/CA 0.9999999", vec![]),
            t(&["6.4-5"], &[]),
        ),
        case("smask_dict", smask_g(""), t(&["6.4-1", "6.4-3"], &[])),
        case("smask_none", gs("/SMask /None", vec![]), none()),
        case(
            "image_smask",
            drawn(vec![image(8, "/SMask 6 0 R"), image(8, "")]),
            t(&["6.4-2"], &[]),
        ),
        case(
            "form_group",
            drawn(vec![form(GROUP, b"0 0 1 1 re f")]),
            t(&["6.4-3"], &[]),
        ),
        case(
            "page_group",
            file(
                "",
                "/Resources << >> /Group << /S /Transparency /CS /DeviceRGB >>",
                b"0 0 10 10 re f",
                vec![],
            ),
            t(&["6.4-3"], &[]),
        ),
        case(
            "annotation_group",
            annotated(
                "/Subtype /Square /F 4",
                "6 0 R",
                vec![form(GROUP, b"0 0 1 1 re f")],
            ),
            t(&["6.4-3"], &[]),
        ),
        // JPXDecode (part 1).
        case(
            "jpx_image",
            drawn(vec![image(8, "/Filter /JPXDecode")]),
            t(&["5.1-1"], &[]),
        ),
        case(
            "jpx_filter_array",
            drawn(vec![image(8, "/Filter [/FlateDecode /JPXDecode]")]),
            t(&["5.1-1"], &[]),
        ),
        case(
            "jpx_unused",
            unused(vec![image(8, "/Filter /JPXDecode")]),
            none(),
        ),
        // Hidden (T53).
        case(
            "hidden_form",
            hidden(b"/H Do", "", vec![]),
            hidden_targets(),
        ),
        case(
            "hidden_bdc",
            hidden(b"/OC /L BDC /T gs /Im Do /F2 Do foo EMC", "", vec![]),
            hidden_targets(),
        ),
        case(
            "hidden_annotation",
            hidden(
                b"0 0 10 10 re f",
                "/Annots [10 0 R]",
                vec![
                    b"<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 4 /OC 5 0 R \
                      /AP << /N 11 0 R >> >>"
                        .to_vec(),
                    form("/Resources 9 0 R", b"/T gs /Im Do /F2 Do foo"),
                ],
            ),
            none(),
        ),
        // T25: a non-printed annotation.
        case(
            "nonprinting_annotation_opi",
            annotated(
                "/Subtype /Square /F 0",
                "6 0 R",
                vec![form(OPI, b"0 0 1 1 re f")],
            ),
            none(),
        ),
    ]
}

/// The compared rules of the part: P3a-1a and P3a-1b with status `Checked` (tails).
fn compared(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| matches!(entry.landing, "P3a-1a" | "P3a-1b"))
        .filter(|entry| entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect()
}

/// Our violated compared rules (tails), without 'unchecked'.
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = compared(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect()
}

fn expected(case: &Case, index: usize) -> BTreeSet<String> {
    let rules = compared(PARTS[index]);
    case.targets[index]
        .iter()
        .filter(|rule| rules.contains(rule))
        .map(|rule| (*rule).to_owned())
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.file, part);
            let mine = ours(&report, part);
            let want = expected(&case, index);
            let unchecked: Vec<&str> = report
                .unchecked
                .iter()
                .map(|item| tail_of(item.rule))
                .filter(|rule| compared(part).contains(rule))
                .collect();
            if mine != want || !unchecked.is_empty() {
                wrong.push(format!(
                    "{} {}: ours {mine:?}, target {want:?}, unchecked {unchecked:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Pairs 'case, part, rule' where veraPDF diverges by a T row.
fn exceptions() -> Vec<(&'static str, u8, &'static str, &'static str)> {
    let mut out = Vec::new();
    let mut add = |name: &'static str, one: &[&'static str], two: &[&'static str], line| {
        for rule in one {
            out.push((name, 1, *rule, line));
        }
        for part in [2, 3] {
            for rule in two {
                out.push((name, part, *rule, line));
            }
        }
    };
    // T54: veraPDF 1.30.4 does not judge the soft mask form `/G` (dictionary and content).
    add("tr_in_g_form", &["6.2.8-1", "6.4-3"], &["6.2.5-1"], "Т54");
    add("smask_tr", &["6.4-3"], &[], "Т54");
    add("smask_dict", &["6.4-3"], &[], "Т54");
    add("g_form_opi", &["6.2.4-2", "6.4-3"], &["6.2.9-1"], "Т54");
    // T55: veraPDF 1.30.4 does not judge the `/ExtGState` of a shading pattern.
    add("tr_in_shading_pattern", &["6.2.8-1"], &["6.2.5-1"], "Т55");
    add(
        "shading_pattern_g_opi",
        &["6.2.4-2", "6.4-1", "6.4-3"],
        &["6.2.9-1"],
        "Т55",
    );
    // T56: a mask for veraPDF 1.30.4 is only the `/Mask` stream.
    add("mask_bpc2", &["6.2.4-5"], &["6.2.8-5"], "Т56");
    add("inline_mask_bpc2", &["6.2.4-5"], &["6.2.8-5"], "Т56");
    // T44: the primary colourants are also Gray, Red, Green, Blue; `/Default` is judged by the
    // components.
    for name in [
        "ht_tf_gray",
        "ht_tf_red",
        "ht_tf_green",
        "ht_tf_blue",
        "ht_tf_red_none",
        "ht_tf_spot_default_none",
        "ht_tf_default",
    ] {
        add(name, &[], &["6.2.5-6"], "Т44");
    }
    // T58: the component is the same object as `/Default`: veraPDF 1.30.4 judges it as `/Default`.
    add("ht_tf_shared_default", &[], &["6.2.5-6"], "Т58");
    // T57: `/CA`, `/ca` of part 1 — exactly 1; veraPDF 1.30.4 allows |CA − 1| < 10⁻⁶.
    add("ca_almost_one", &["6.4-5"], &[], "Т57");
    // T51: an empty `/BM []` names no mode; veraPDF 1.30.4 gives 6.4-4 in part 1.
    add("bm_empty_array", &["6.4-4"], &[], "Т51");
    // T59: JPXDecode of an inline image is a violation of ISO 32000-1 outside 6.1.10; veraPDF
    // 1.30.4 gives 6.1.10-1.
    add("inline_jpx", &[], &["6.1.10-1"], "Т59");
    // T53: the appearance of a hidden annotation is not executed by the census.
    add(
        "hidden_annotation",
        &["6.2.10-1", "6.2.8-1", "6.2.4-3", "6.2.4-2"],
        &["6.2.2-1", "6.2.5-1", "6.2.8-3", "6.2.9-1"],
        "Т53",
    );
    // T25: appearances of non-printed annotations.
    add(
        "nonprinting_annotation_opi",
        &["6.2.4-2"],
        &["6.2.9-1"],
        "Т25",
    );
    out
}

/// Our own rule (`own`): veraPDF has no pair (T6, T52).
fn own(part: &'static Part, tail: &str) -> bool {
    RULES.iter().any(|entry| {
        entry.own && entry.rule.clause(part).is_some() && tail_of(entry.rule.id) == tail
    })
}

//
const MEASURED: [&str; 9] = [
    "6.2.2", "6.2.4", "6.2.5", "6.2.6", "6.2.7", "6.2.8", "6.2.9", "6.2.10", "6.4",
];

#[test]
fn verapdf_agrees_on_p3a1b_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p3a1b-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let exceptions = exceptions();
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (flavour, part) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ] {
        let n = part_number(part);
        let dir = root.join(format!("part{n}"));
        std::fs::create_dir_all(&dir).expect("folder");
        for (number, case) in cases.iter().enumerate() {
            std::fs::write(dir.join(format!("{number}.pdf")), &case.file).expect("file");
        }
        let run = vera.validate(&dir, flavour);
        for (number, case) in cases.iter().enumerate() {
            let outcome = run
                .files
                .get(&format!("{number}.pdf"))
                .expect("outcome of the file");
            let measured: Vec<String> = match outcome {
                Outcome::Validated { rules, .. } => rules
                    .iter()
                    .filter(|rule| rule.status == "failed" && MEASURED.contains(&&*rule.clause))
                    .map(|rule| format!("{}-{}", rule.clause, rule.test))
                    .collect(),
                other => vec![format!("{other:?}")],
            };
            println!(
                "veraPDF {} {}: {}",
                part.name,
                case.name,
                measured.join(" ")
            );
            let report = report(&case.file, part);
            let mine_all = ours(&report, part);
            for rule in compared(part) {
                if own(part, rule)
                    || report
                        .unchecked
                        .iter()
                        .any(|item| tail_of(item.rule) == rule)
                {
                    continue;
                }
                let (clause, test) = rule.rsplit_once('-').expect("clause and number");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(rule);
                pairs += 1;
                let excused = exceptions
                    .iter()
                    .any(|(name, part, r, _)| *name == case.name && *part == n && *r == rule);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {rule}: ours {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {rule}: the exception is not needed",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "P3a-1b: 'file, rule' pairs {pairs}, divergences {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "divergences from veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Violated P3a-1b rules of part 2 (tails) and 'unchecked'.
fn graphics_findings(bytes: &[u8]) -> (BTreeSet<String>, usize) {
    let report = report(bytes, &A2B);
    let rules = compared(&A2B);
    let found = report
        .findings
        .iter()
        .filter(|finding| rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect();
    let unchecked = report
        .unchecked
        .iter()
        .filter(|item| rules.contains(&tail_of(item.rule)))
        .count();
    (found, unchecked)
}

/// The `graphics` selection (step 3v; check 6): `/SMask` and the `/Mask` stream of an image are
/// judged one level deep. A violation on the first level is a finding; on the second and in a chain
/// of 10⁴ `/SMask` it is not.
#[test]
fn image_masks_are_judged_one_level() {
    let first = drawn(vec![
        image(8, "/SMask 6 0 R"),
        image(8, "/Interpolate true"),
    ]);
    assert_eq!(
        graphics_findings(&first).0,
        BTreeSet::from(["6.2.8-3".to_owned()])
    );
    let second = drawn(vec![
        image(8, "/SMask 6 0 R"),
        image(8, "/SMask 7 0 R"),
        image(8, "/Interpolate true"),
    ]);
    assert_eq!(graphics_findings(&second), (BTreeSet::new(), 0));
    let mask = drawn(vec![
        image(8, "/Mask 6 0 R"),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true \
             /BitsPerComponent 1 /Mask 7 0 R",
            b"\0",
        ),
        mask(2),
    ]);
    assert_eq!(graphics_findings(&mask), (BTreeSet::new(), 0));
    // Image 6 is drawn and serves as `/SMask` of image 5 with a smaller number: its `/Mask` is
    // judged as for a drawn image alone.
    let alone = page(
        "/XObject << /X1 6 0 R >>",
        b"q 10 0 0 10 0 0 cm /X1 Do Q",
        vec![
            image(8, "/SMask 6 0 R"),
            image(8, "/Mask 7 0 R"),
            crate::mask(2),
        ],
    );
    let both = page(
        "/XObject << /X0 5 0 R /X1 6 0 R >>",
        b"q 10 0 0 10 0 0 cm /X0 Do /X1 Do Q",
        vec![
            image(8, "/SMask 6 0 R"),
            image(8, "/Mask 7 0 R"),
            crate::mask(2),
        ],
    );
    let expected = (BTreeSet::from(["6.2.8-5".to_owned()]), 0);
    assert_eq!(graphics_findings(&alone), expected);
    assert_eq!(graphics_findings(&both), expected);
    // A chain of 10⁴ `/SMask`: the last link with `/Interpolate true`.
    let count = 10_000;
    let mut extras: Vec<Vec<u8>> = (0..count - 1)
        .map(|index| image(8, &format!("/SMask {} 0 R", index + 6)))
        .collect();
    extras.push(image(8, "/Interpolate true"));
    let start = std::time::Instant::now();
    assert_eq!(graphics_findings(&drawn(extras)), (BTreeSet::new(), 0));
    println!("chain /SMask 10⁴: {:.3} s", start.elapsed().as_secs_f64());
}

/// The `graphics` selection (step 3g): the soft mask form `/G` is judged for a used `ExtGState`,
/// not for an unused one (T50).
#[test]
fn soft_mask_form_is_judged_when_used() {
    let used = gs("/SMask << /S /Luminosity /G 5 0 R >>", vec![g_form(OPI)]);
    assert_eq!(
        graphics_findings(&used).0,
        BTreeSet::from(["6.2.9-1".to_owned()])
    );
    let unused = page(
        "/ExtGState << /G0 << /Type /ExtGState /SMask << /S /Luminosity /G 5 0 R >> >> >>",
        b"0 0 10 10 re f",
        vec![g_form(OPI)],
    );
    assert_eq!(graphics_findings(&unused), (BTreeSet::new(), 0));
}

/// Findings and 'unchecked' of the P3a-1b rules of part `part` (tails; for 'unchecked', the kind).
fn graphics_outcome(
    report: &Report,
    part: &'static Part,
) -> (BTreeSet<String>, Vec<(String, ifpdf_conform::Cause)>) {
    let rules: Vec<&str> = RULES
        .iter()
        .filter(|entry| entry.landing == "P3a-1b" && entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect();
    let found = report
        .findings
        .iter()
        .filter(|finding| rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect();
    let unchecked = report
        .unchecked
        .iter()
        .filter(|item| rules.contains(&tail_of(item.rule)))
        .map(|item| (tail_of(item.rule).to_owned(), item.cause))
        .collect();
    (found, unchecked)
}

/// Check 2: findings of the P3a-1b rules on `full.pdf` — part 1 {6.2.4-3, 6.4-6}, parts 2/3
/// {6.2.8-3}; 'unchecked' — 0.
#[test]
fn full_pdf_p3a1b_findings() {
    for (part, want) in [
        (&A1B, vec!["6.2.4-3", "6.4-6"]),
        (&A2B, vec!["6.2.8-3"]),
        (&A3B, vec!["6.2.8-3"]),
    ] {
        let (found, unchecked) = graphics_outcome(&report(&common::full(), part), part);
        let want: BTreeSet<String> = want.into_iter().map(str::to_owned).collect();
        assert_eq!(found, want, "{}", part.name);
        assert!(unchecked.is_empty(), "{}: {unchecked:?}", part.name);
    }
}

/// Check 6: `/BM` as an array (`ExtGState` is object 5). A violation first or last — a finding or
/// 'unchecked' (`Engine`/`File`); without a violation — no finding, 'unchecked' only `Engine`; the
/// other rules are decided or `Engine`; no panic. 10⁶ names — beyond the `ifpdf-cos` limit of value
/// elements (10⁶): the object is not read, the page census refuses (`Engine`); 10⁵ — an array
/// traversal.
#[test]
fn blend_array_bombs_are_bounded() {
    use ifpdf_conform::Cause;
    for n in [1_000_000, 100_000] {
        for (name, array, bad) in [
            (
                "foo_first",
                format!("/Foo {}", "/Multiply ".repeat(n - 2)),
                true,
            ),
            (
                "foo_last",
                format!("{}/Foo", "/Multiply ".repeat(n - 2)),
                true,
            ),
            ("normal", "/Normal ".repeat(n - 1), false),
        ] {
            let bytes = page(
                "/ExtGState << /G0 5 0 R >>",
                b"/G0 gs 0 0 10 10 re f",
                vec![format!("<< /Type /ExtGState /BM [{array}] >>").into_bytes()],
            );
            let start = std::time::Instant::now();
            let (found, unchecked) = graphics_outcome(&report(&bytes, &A2B), &A2B);
            println!(
                "/BM {n} {name}: {:.3} s, findings {found:?}, unchecked {} ({:?})",
                start.elapsed().as_secs_f64(),
                unchecked.len(),
                unchecked.first()
            );
            let bm_unchecked: Vec<Cause> = unchecked
                .iter()
                .filter(|(rule, _)| rule == "6.2.10-1")
                .map(|(_, cause)| *cause)
                .collect();
            if bad {
                assert!(
                    found.contains("6.2.10-1") || !bm_unchecked.is_empty(),
                    "{n} {name}: {found:?} {unchecked:?}"
                );
            } else {
                assert!(!found.contains("6.2.10-1"), "{n} {name}");
                assert!(
                    bm_unchecked.iter().all(|cause| *cause == Cause::Engine),
                    "{n} {name}"
                );
            }
            assert!(
                unchecked.iter().all(|(rule, cause)| *cause == Cause::Engine
                    || (bad && rule == "6.2.10-1" && *cause == Cause::File)),
                "{n} {name}: {unchecked:?}"
            );
            if n == 100_000 {
                assert!(unchecked.is_empty(), "{n} {name}: {unchecked:?}");
            }
        }
    }
}

/// Check 6: a type 5 halftone with 10⁵ components; a component is this very type 5 (a cycle).
#[test]
fn halftone_bombs_are_bounded() {
    use ifpdf_conform::Cause;
    let parts: String = (0..100_000)
        .map(|index| format!("/C{index} {} ", screen("/HalftoneName (x)")))
        .collect();
    let wide = gs(&format!("/HT {}", type5(&parts)), vec![]);
    let start = std::time::Instant::now();
    let (found, unchecked) = graphics_outcome(&report(&wide, &A2B), &A2B);
    println!(
        "type 5 × 10⁵: {:.3} s, findings {found:?}, unchecked {unchecked:?}",
        start.elapsed().as_secs_f64()
    );
    assert!(found.contains("6.2.5-5") || !unchecked.is_empty());
    assert!(unchecked.iter().all(|(_, cause)| *cause == Cause::Engine));
    let cycle = gs(
        "/HT 5 0 R",
        vec![
            format!(
                "<< /Type /Halftone /HalftoneType 5 /Default {} /Cyan 5 0 R >>",
                screen("")
            )
            .into_bytes(),
        ],
    );
    let (found, unchecked) = graphics_outcome(&report(&cycle, &A2B), &A2B);
    assert!(
        found.is_empty() && unchecked.is_empty(),
        "{found:?} {unchecked:?}"
    );
}

/// Check 6: 10⁴ pages with one `ExtGState` with `/TR` — one finding.
#[test]
fn one_state_on_many_pages_gives_one_finding() {
    let pages = 10_000usize;
    let kids: String = (0..pages)
        .map(|index| format!("{} 0 R ", index + 6))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>").into_bytes(),
        b"<< /ExtGState << /G0 5 0 R >> >>".to_vec(),
        stream("", b"/G0 gs 0 0 1 1 re f"),
        b"<< /Type /ExtGState /TR /Identity >>".to_vec(),
    ];
    for _ in 0..pages {
        objects.push(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources 3 0 R \
              /Contents 4 0 R >>"
                .to_vec(),
        );
    }
    let report = report(&common::pdf(&objects, common::ID), &A2B);
    let count = report
        .findings
        .iter()
        .filter(|finding| tail_of(finding.rule) == "6.2.5-1")
        .count();
    assert_eq!(count, 1);
}

/// Check 6: the budget ran out — the P3a-1b rules are 'unchecked' (`Engine`), the findings are no
/// more than the steps spent.
#[test]
fn exhausted_budget_is_engine() {
    use ifpdf_conform::{Cause, Options};
    let bytes = gs(
        "/TR /Identity /TR2 /Foo /HTP [0 0] /RI /Foo /BM /Foo",
        vec![],
    );
    for items in [1u64, 5, 20] {
        let mut limits = ifpdf_conform::Limits::default();
        limits.ceiling.items = items;
        let options = Options {
            part: Some(&A2B),
            limits,
        };
        let report = ifpdf_pdfa::check_bytes(ifpdf_model::Bytes::from(bytes.clone()), &options)
            .expect("check");
        let (found, unchecked) = graphics_outcome(&report, &A2B);
        assert!(
            unchecked.iter().all(|(_, cause)| *cause == Cause::Engine),
            "{items}: {unchecked:?}"
        );
        assert!(
            u64::try_from(found.len()).unwrap() <= items,
            "{items}: {found:?}"
        );
        if found.len() < 5 {
            assert!(!unchecked.is_empty(), "{items}: {found:?}");
        }
    }
}

/// Check 7: the check does not change the document; the reports are the same in the process and in
/// two child processes.
#[test]
fn check_does_not_change_the_document() {
    use ifpdf_conform::Options;
    use ifpdf_model::{Bytes, Document, Limits};
    let fingerprint = |doc: &Document| {
        let store = doc.store();
        (
            store.changed().count(),
            store.next_id(),
            doc.catalog().clone(),
        )
    };
    for case in cases() {
        let doc =
            Document::open(Bytes::from(case.file.clone()), &Limits::default()).expect("opens");
        let before = fingerprint(&doc);
        for part in PARTS {
            let options = Options {
                part: Some(part),
                ..Options::default()
            };
            ifpdf_pdfa::check(&doc, &options).expect("check");
            assert_eq!(fingerprint(&doc), before, "{} {}", case.name, part.name);
        }
    }
}

#[test]
fn reports_are_deterministic() {
    const CHILD: &str = "PDFE_PDFA_P3A1B_CHILD";
    const REPORT: &str = "отчёт: ";
    let reports = || -> Vec<String> {
        let mut out = Vec::new();
        for case in cases() {
            for part in PARTS {
                out.push(format!(
                    "{REPORT}{} {} {:?}",
                    case.name,
                    part.name,
                    report(&case.file, part)
                ));
            }
        }
        out
    };
    if std::env::var_os(CHILD).is_some() {
        for line in reports() {
            println!("{line}");
        }
        return;
    }
    let here = reports();
    assert_eq!(here, reports());
    let exe = std::env::current_exe().expect("test");
    let run = || {
        let output = std::process::Command::new(&exe)
            .args(["--exact", "reports_are_deterministic", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("child process");
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        stdout
            .lines()
            .filter(|line| line.starts_with(REPORT))
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    let first = run();
    assert_eq!(first.len(), here.len());
    assert_eq!(first, run());
    assert_eq!(first, here);
}
