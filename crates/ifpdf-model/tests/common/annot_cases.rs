//
use ifpdf_model::Document;

use super::Step as S;
use super::cases::{CLEAN, Case, NONE, UNMEASURED, same};
use super::page_cases::first;
use super::{Expect, MARK, build, objects, stream};

/// The magenta square of an annotation appearance.
pub const MAGENTA: &str = "0 1 0 0 k 0 0 20 20 re f";

/// A catalog with the keys `catalog`, root 2, page 3 with the body `page`, content 4 and the bodies
/// `extra`.
pub fn with_page(catalog: &str, page: &str, extra: &[(u32, &str)], free: &[u32]) -> Vec<u8> {
    let mut list = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
        (3, page.to_string()),
        (4, stream("", MARK)),
    ];
    list.extend(objects(extra));
    build("1.7", &list, "", free)
}

fn page_with(keys: &str) -> String {
    format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> {keys} >>")
}

fn ids(doc: &Document) -> Result<Vec<Option<u32>>, String> {
    Ok(first(doc)?
        .contents()
        .map_err(|error| error.to_string())?
        .value
        .iter()
        .map(|value| value.id().map(|id| id.num))
        .collect())
}

pub fn contents() -> Vec<Case> {
    const T: &str = "/Contents";
    let content = stream("", MARK);
    let one = |keys: &str, extra: &[(u32, &str)], free: &[u32]| {
        with_page("", &page_with(keys), extra, free)
    };
    vec![
        Case::new(
            "contents_ok",
            T,
            one("/Contents 4 0 R", &[], &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("потоки", ids(doc)?, vec![Some(4)])),
        Case::new(
            "contents_none",
            T,
            one("", &[], &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("потоки", ids(doc)?, vec![])),
        Case::new(
            "contents_missing_ref",
            T,
            one("/Contents 500 0 R", &[], &[]),
            Expect::Accept(&[(S::Contents, "pdf.missing_object")]),
            "Page drawing error occurred",
        ),
        Case::new(
            "contents_free_ref",
            T,
            one("/Contents 9 1 R", &[], &[9]),
            Expect::Accept(&[(S::Contents, "pdf.missing_object")]),
            "Page drawing error occurred",
        ),
        Case::new(
            "contents_array_missing",
            T,
            one("/Contents [4 0 R 500 0 R]", &[], &[]),
            Expect::Refuse(
                S::Contents,
                "/Contents item refers to a missing object 500 0",
                Some(3),
            ),
            "invalid object number",
        ),
        Case::new(
            "contents_array_null",
            T,
            one("/Contents [4 0 R null]", &[], &[]),
            Expect::Refuse(S::Contents, "/Contents item is not a stream: null", Some(3)),
            "Page drawing error occurred",
        ),
        Case::new(
            "contents_null",
            T,
            one("/Contents null", &[], &[]),
            Expect::Accept(NONE),
            "Page drawing error occurred",
        ),
        Case::new(
            "contents_ref_null",
            T,
            one("/Contents 5 0 R", &[(5, "null")], &[]),
            Expect::Accept(NONE),
            "Page drawing error occurred",
        ),
        Case::new(
            "contents_empty_array",
            T,
            one("/Contents []", &[], &[]),
            Expect::Accept(&[(S::Contents, "pdf.contents")]),
            CLEAN,
        )
        .check(|doc| same("потоки", ids(doc)?, vec![])),
        Case::new(
            "contents_dict",
            T,
            one("/Contents << /A 1 >>", &[], &[]),
            Expect::Refuse(
                S::Contents,
                "/Contents is neither a stream nor an array: dictionary",
                Some(3),
            ),
            "Page drawing error occurred",
        ),
        Case::new(
            "contents_ref_array",
            T,
            one(
                "/Contents 5 0 R",
                &[(5, "[4 0 R 6 0 R]"), (6, &content)],
                &[],
            ),
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("потоки", ids(doc)?, vec![Some(4), Some(6)])),
        Case::new(
            "contents_inherited",
            "Атрибуты",
            {
                let list = vec![
                    (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
                    (
                        2,
                        "<< /Type /Pages /Count 1 /Kids [3 0 R] /Contents 4 0 R >>".to_string(),
                    ),
                    (3, page_with("")),
                    (4, stream("", MARK)),
                ];
                build("1.7", &list, "", &[])
            },
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| same("потоки", ids(doc)?, vec![])),
        Case::new(
            "annots_inherited",
            "Атрибуты",
            {
                let list = vec![
                    (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
                    (
                        2,
                        "<< /Type /Pages /Count 1 /Kids [3 0 R] /Annots [5 0 R] >>".to_string(),
                    ),
                    (3, page_with("/Contents 4 0 R")),
                    (4, stream("", MARK)),
                    (
                        5,
                        "<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 4 >>".to_string(),
                    ),
                ];
                build("1.7", &list, "", &[])
            },
            Expect::Accept(NONE),
            CLEAN,
        )
        .check(|doc| {
            same(
                "аннотаций",
                first(doc)?
                    .annotations()
                    .map_err(|error| error.to_string())?
                    .value
                    .len(),
                0,
            )
        }),
    ]
}

/// An appearance: a magenta square.
fn ap() -> String {
    stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20]", MAGENTA)
}

/// A page with `/Annots {annots}` and the bodies `extra`; the appearance is object 6.
fn annotated(catalog: &str, annots: &str, extra: &[(u32, &str)], free: &[u32]) -> Vec<u8> {
    let appearance = ap();
    let mut all = vec![(6, appearance.as_str())];
    all.extend_from_slice(extra);
    with_page(
        catalog,
        &page_with(&format!("/Contents 4 0 R /Annots {annots}")),
        &all,
        free,
    )
}

/// Annotation 5 with the keys `keys` and the appearance 6.
fn note(keys: &str) -> String {
    format!("<< /Type /Annot {keys} /Rect [50 40 70 60] /AP << /N 6 0 R >> >>")
}

pub fn annots() -> Vec<Case> {
    const T: &str = "/Annots";
    let square = note("/Subtype /Square /F 4");
    vec![
        Case::new(
            "annots_ok",
            T,
            annotated("", "[5 0 R]", &[(5, &square)], &[]),
            Expect::Accept(NONE),
            CLEAN,
        )
        .ink(true)
        .check(|doc| {
            let list = first(doc)?
                .annotations()
                .map_err(|error| error.to_string())?
                .value;
            let [annotation] = list.as_slice() else {
                return Err(format!("аннотаций {}", list.len()));
            };
            same("id", annotation.id.map(|id| id.num), Some(5))?;
            same(
                "подтип",
                annotation.subtype.as_bytes(),
                b"Square".as_slice(),
            )?;
            same("флаги", annotation.flags, 4)?;
            same(
                "Rect",
                annotation.rect,
                Some(super::page_cases::rect(50.0, 40.0, 70.0, 60.0)),
            )?;
            same(
                "вид",
                annotation
                    .appearance
                    .as_ref()
                    .and_then(|value| value.id())
                    .map(|id| id.num),
                Some(6),
            )?;
            same("печать", annotation.printed(), true)
        }),
        Case::new(
            "annots_missing_ref",
            T,
            annotated("", "[500 0 R]", &[], &[]),
            Expect::Refuse(
                S::Annots,
                "/Annots item refers to a missing object 500 0",
                Some(3),
            ),
            "Annotation is not a dictionary, ignoring",
        ),
        Case::new(
            "annots_free_ref",
            T,
            annotated("", "[9 1 R]", &[], &[9]),
            Expect::Refuse(
                S::Annots,
                "/Annots item refers to a missing object 9 1",
                Some(3),
            ),
            "Annotation is not a dictionary, ignoring",
        ),
        Case::new(
            "annots_ref_missing",
            T,
            annotated("", "500 0 R", &[], &[]),
            Expect::Accept(&[(S::Annots, "pdf.missing_object")]),
            "Page drawing error occurred",
        ),
        Case::new(
            "annots_null_key",
            T,
            annotated("", "null", &[], &[]),
            Expect::Accept(NONE),
            "Page drawing error occurred",
        ),
        Case::new(
            "annots_null",
            T,
            annotated("", "[null]", &[], &[]),
            Expect::Refuse(S::Annots, "/Annots item is not a dictionary: null", Some(3)),
            "Annotation is not a dictionary, ignoring",
        ),
        Case::new(
            "annots_not_dict",
            T,
            annotated("", "[[1 2]]", &[], &[]),
            Expect::Refuse(
                S::Annots,
                "/Annots item is not a dictionary: array",
                Some(3),
            ),
            "Annotation is not a dictionary, ignoring",
        ),
        Case::new(
            "annots_not_array",
            T,
            annotated("", "<< /A 1 >>", &[], &[]),
            Expect::Refuse(S::Annots, "/Annots is not an array: dictionary", Some(3)),
            "Page drawing error occurred",
        ),
        Case::new(
            "annots_direct",
            T,
            annotated("", &format!("[{square}]"), &[], &[]),
            Expect::Accept(&[(S::Annots, "pdf.annots")]),
            CLEAN,
        )
        .ink(true)
        .check(|doc| {
            let list = first(doc)?
                .annotations()
                .map_err(|error| error.to_string())?
                .value;
            same(
                "id",
                list.first().map(|annotation| annotation.id),
                Some(None),
            )?;
            same(
                "печать",
                list.first().map(|annotation| annotation.printed()),
                Some(true),
            )
        }),
        Case::new(
            "annots_no_subtype",
            T,
            annotated("", "[5 0 R]", &[(5, &note("/F 4"))], &[]),
            Expect::Refuse(S::Annots, "annotation has no /Subtype", Some(5)),
            "An object is of the wrong type",
        ),
        Case::new(
            "annots_no_rect",
            T,
            annotated(
                "",
                "[5 0 R]",
                &[(
                    5,
                    "<< /Type /Annot /Subtype /Square /F 4 /AP << /N 6 0 R >> >>",
                )],
                &[],
            ),
            Expect::Accept(&[(S::Annots, "pdf.annots")]),
            CLEAN,
        )
        .check(|doc| {
            let list = first(doc)?
                .annotations()
                .map_err(|error| error.to_string())?
                .value;
            same(
                "Rect",
                list.first().map(|annotation| annotation.rect),
                Some(None),
            )
        }),
    ]
}

//
//
fn shown(
    name: &'static str,
    keys: &str,
    printed: bool,
    ink: bool,
    codes: &'static [(S, &'static str)],
) -> Case {
    shown_with(name, "", keys, &[], printed, ink, codes, CLEAN)
}

#[allow(clippy::too_many_arguments)]
fn shown_with(
    name: &'static str,
    catalog: &str,
    keys: &str,
    extra: &[(u32, &str)],
    printed: bool,
    ink: bool,
    codes: &'static [(S, &'static str)],
    gs: &'static str,
) -> Case {
    let body = note(keys);
    let mut all = vec![(5, body.as_str())];
    all.extend_from_slice(extra);
    Case::new(
        name,
        "Показ",
        annotated(catalog, "[5 0 R]", &all, &[]),
        Expect::Accept(codes),
        gs,
    )
    .ink(ink)
    .check(move |doc| {
        let list = first(doc)?
            .annotations()
            .map_err(|error| error.to_string())?
            .value;
        same(
            "печать",
            list.first().map(|annotation| annotation.printed()),
            Some(printed),
        )
    })
}

const ANNOTS: &[(S, &str)] = &[(S::Annots, "pdf.annots")];
const READING: &[(S, &str)] = &[(S::Annots, "pdf.gs_reading")];
const BY_STANDARD: &[(S, &str)] = &[(S::Annots, "pdf.by_standard")];
const ANNOTS_LIMIT: &[(S, &str)] = &[(S::Annots, "pdf.annots"), (S::Annots, "pdf.gs_limit")];
// A printable annotation with the NoZoom bit — also `pdf.gs_reading`.
const ANNOTS_ZOOM: &[(S, &str)] = &[(S::Annots, "pdf.annots"), (S::Annots, "pdf.gs_reading")];
const ANNOTS_LIMIT_ZOOM: &[(S, &str)] = &[
    (S::Annots, "pdf.annots"),
    (S::Annots, "pdf.gs_limit"),
    (S::Annots, "pdf.gs_reading"),
];

/// The subtypes of Table 169, except Square, Popup, Widget and 3D, — with their own rows.
const SUBTYPES: [&str; 22] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Circle",
    "Polygon",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Caret",
    "Ink",
    "FileAttachment",
    "Sound",
    "Movie",
    "Screen",
    "PrinterMark",
    "TrapNet",
    "Watermark",
    "Redact",
];

pub fn printing() -> Vec<Case> {
    let mut cases = vec![
        shown("sq_f0", "/Subtype /Square /F 0", false, false, NONE),
        shown("sq_hidden", "/Subtype /Square /F 2", false, false, NONE),
        shown(
            "sq_print_hidden",
            "/Subtype /Square /F 6",
            false,
            false,
            NONE,
        ),
        shown("sq_noview", "/Subtype /Square /F 32", false, false, NONE),
        shown("sq_print", "/Subtype /Square /F 4", true, true, NONE),
        shown(
            "sq_print_noview",
            "/Subtype /Square /F 36",
            true,
            true,
            NONE,
        ),
        shown(
            "sq_print_locked",
            "/Subtype /Square /F 132",
            true,
            true,
            NONE,
        ),
        shown(
            "sq_print_readonly",
            "/Subtype /Square /F 68",
            true,
            true,
            NONE,
        ),
        shown(
            "sq_print_togglenoview",
            "/Subtype /Square /F 260",
            true,
            true,
            NONE,
        ),
        shown("popup_0", "/Subtype /Popup /F 0", false, false, NONE),
        shown("popup_print", "/Subtype /Popup /F 4", false, false, NONE),
        // 3D without Print is not printed (Table 165); gs prints.
        shown("3D_0", "/Subtype /3D /F 0", false, true, BY_STANDARD),
        shown("3D_4", "/Subtype /3D /F 4", true, true, NONE),
        shown("3d_32", "/Subtype /3D /F 32", false, true, BY_STANDARD),
        shown("3d_2", "/Subtype /3D /F 2", false, false, NONE),
        shown("foo_0", "/Subtype /Foo /F 0", false, false, NONE),
        shown("foo_print", "/Subtype /Foo /F 4", true, true, NONE),
        shown("foo_invisible", "/Subtype /Foo /F 1", false, false, NONE),
        shown(
            "foo_print_invisible",
            "/Subtype /Foo /F 5",
            false,
            false,
            NONE,
        ),
        // The flag means nothing for a type of Table 171.
        shown(
            "projection_print_invisible",
            "/Subtype /Projection /F 5",
            true,
            true,
            NONE,
        ),
    ];
    let names: &'static [&'static str] = &SUBTYPES;
    for subtype in names {
        let zero: &'static str =
            Box::leak(format!("{}_0", subtype.to_lowercase()).into_boxed_str());
        let print: &'static str =
            Box::leak(format!("{}_print", subtype.to_lowercase()).into_boxed_str());
        cases.push(shown(
            zero,
            &format!("/Subtype /{subtype} /F 0"),
            false,
            false,
            NONE,
        ));
        // A `Link` with an appearance and no `/Border` is drawn by the standard, the
        // appearance only (ISO 32000-2 §12.5.5); gs strokes the border first.
        cases.push(shown(
            print,
            &format!("/Subtype /{subtype} /F 4"),
            true,
            true,
            if *subtype == "Link" {
                BY_STANDARD
            } else {
                NONE
            },
        ));
    }
    let acro = "/AcroForm << /Fields [5 0 R] >>";
    let field = "/Subtype /Widget /FT /Tx /T (f)";
    cases.extend([
        shown_with(
            "w_0_acro",
            acro,
            &format!("{field} /F 0"),
            &[],
            false,
            false,
            NONE,
            CLEAN,
        ),
        shown_with(
            "w_p_acro",
            acro,
            &format!("{field} /F 4"),
            &[],
            true,
            true,
            NONE,
            CLEAN,
        ),
        shown_with(
            "w_h_acro",
            acro,
            &format!("{field} /F 6"),
            &[],
            false,
            false,
            NONE,
            CLEAN,
        ),
        shown_with(
            "w_nv_acro",
            acro,
            &format!("{field} /F 36"),
            &[],
            true,
            true,
            NONE,
            CLEAN,
        ),
        shown_with(
            "w_p_noacro",
            "",
            &format!("{field} /F 4"),
            &[],
            true,
            true,
            NONE,
            CLEAN,
        ),
        shown_with(
            "w_parent_ft",
            "/AcroForm << /Fields [7 0 R] >>",
            "/Subtype /Widget /Parent 7 0 R /F 4",
            &[(7, "<< /FT /Tx /T (f) /Kids [5 0 R] >>")],
            true,
            true,
            NONE,
            CLEAN,
        ),
        shown_with(
            "w_ft_own_t_parent",
            "/AcroForm << /Fields [7 0 R] >>",
            "/Subtype /Widget /FT /Tx /Parent 7 0 R /F 4",
            &[(7, "<< /T (f) /Kids [5 0 R] >>")],
            true,
            true,
            NONE,
            CLEAN,
        ),
        shown("Widget_0", "/Subtype /Widget /F 0", false, false, NONE),
        shown("widget_f6", "/Subtype /Widget /F 6", false, false, NONE),
        shown("sq_neg", "/Subtype /Square /F -1", false, false, ANNOTS),
        shown("f_neg", "/Subtype /Square /F -4", true, true, ANNOTS_ZOOM),
        shown(
            "f_2p31_4",
            "/Subtype /Square /F 2147483652",
            true,
            true,
            ANNOTS,
        ),
        shown(
            "f_2p32",
            "/Subtype /Square /F 4294967296",
            false,
            false,
            ANNOTS,
        ),
        shown(
            "f_2p32_1",
            "/Subtype /Square /F 4294967297",
            false,
            false,
            ANNOTS,
        ),
        shown(
            "f_2p32_2",
            "/Subtype /Square /F 4294967298",
            false,
            false,
            ANNOTS,
        ),
        shown(
            "f_2p32_3",
            "/Subtype /Square /F 4294967299",
            false,
            false,
            ANNOTS,
        ),
        shown(
            "f_neg2p31_1",
            "/Subtype /Square /F -2147483649",
            false,
            false,
            ANNOTS,
        ),
        // Outside the Ghostscript working range: gs does not print (integer overflowed), the model
        // reads the low 32 bits — `Print`.
        shown_with(
            "f_2p32_4",
            "",
            "/Subtype /Square /F 4294967300",
            &[],
            true,
            false,
            ANNOTS_LIMIT,
            "integer overflowed",
        ),
        shown_with(
            "f_neg2p31_4",
            "",
            "/Subtype /Square /F -2147483652",
            &[],
            true,
            false,
            ANNOTS_LIMIT_ZOOM,
            "integer overflowed",
        ),
    ]);
    for (name, keys, gs) in [
        (
            "w_bare",
            "/Subtype /Widget /F 4",
            "A Widget annotation dictionary lacks either the FT or T key",
        ),
        (
            "w_ft",
            "/Subtype /Widget /FT /Tx /F 4",
            "A Widget annotation dictionary lacks either the FT or T key",
        ),
        (
            "w_t",
            "/Subtype /Widget /T (f) /F 4",
            "A Widget annotation dictionary lacks either the FT or T key",
        ),
        (
            "Widget_4",
            "/Subtype /Widget /F 36",
            "A Widget annotation dictionary lacks either the FT or T key",
        ),
    ] {
        cases.push(
            Case::new(
                name,
                "Показ",
                annotated("", "[5 0 R]", &[(5, &note(keys))], &[]),
                Expect::Refuse(
                    S::Annots,
                    "widget has no /FT or /T along the /Parent chain: not drawn",
                    Some(5),
                ),
                gs,
            )
            .ink(false),
        );
    }
    cases.push(
        Case::new(
            "w_ft_tx",
            "Показ",
            annotated(
                "",
                "[5 0 R]",
                &[
                    (5, &note("/Subtype /Widget /FT /Tx /Parent 7 0 R /F 4")),
                    (7, "<< /FT /Tx /Kids [5 0 R] >>"),
                ],
                &[],
            ),
            Expect::Refuse(
                S::Annots,
                "widget has no /FT or /T along the /Parent chain: not drawn",
                Some(5),
            ),
            "A Widget annotation dictionary lacks either the FT or T key",
        )
        .ink(false),
    );
    cases.extend(selection());
    cases.push(Case::new(
        "sq_f_4.0",
        "Показ",
        annotated("", "[5 0 R]", &[(5, &note("/Subtype /Square /F 4.0"))], &[]),
        Expect::Refuse(S::Annots, "annotation /F is not an integer: real", Some(5)),
        "found real number when expecting int",
    ));
    cases
}

/// The expected appearance of a 'Otbor' row.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Stream,
    Own,
    Empty,
}

/// A 'Otbor' row: annotation 5 with the body `body` on the page `page`; besides print —
/// the appearance, the gs repair and the not-ready 'R11+'.
#[allow(clippy::too_many_arguments)]
fn selected(
    name: &'static str,
    bytes: Vec<u8>,
    printed: bool,
    ink: bool,
    codes: &'static [(S, &'static str)],
    gs: &'static str,
    view: Shown,
    repair: bool,
    pending: ifpdf_model::Pending,
) -> Case {
    selected_link(
        name, bytes, printed, ink, codes, gs, view, repair, pending, None, false,
    )
}

/// [`selected`] with the `/Border` mark of a `Link` with an appearance stream and, for a marked
/// row, the flattening answer: [`Place::Refuse`] for (d), [`Place::Synth`] for (e); with the
/// column `no_stream` ([`Annotation::gs_runs_no_stream`]) and, where it is set, the answer
/// [`Place::Stamp`] of the flattening on the page.
///
///
/// [`Annotation::gs_runs_no_stream`]: ifpdf_model::Annotation::gs_runs_no_stream
/// [`Place::Stamp`]: ifpdf_model::Place::Stamp
/// [`Place::Refuse`]: ifpdf_model::Place::Refuse
/// [`Place::Synth`]: ifpdf_model::Place::Synth
#[allow(clippy::too_many_arguments)]
fn selected_link(
    name: &'static str,
    bytes: Vec<u8>,
    printed: bool,
    ink: bool,
    codes: &'static [(S, &'static str)],
    gs: &'static str,
    view: Shown,
    repair: bool,
    pending: ifpdf_model::Pending,
    mark: Option<ifpdf_model::LinkApBorder>,
    no_stream: bool,
) -> Case {
    Case::new(name, "Отбор", bytes, Expect::Accept(codes), gs)
        .ink(ink)
        .check(move |doc| {
            let list = first(doc)?
                .annotations()
                .map_err(|error| error.to_string())?
                .value;
            let [annotation] = list.as_slice() else {
                return Err(format!("аннотаций {}", list.len()));
            };
            same("печать", annotation.printed(), printed)?;
            let shown = match annotation.appearance() {
                ifpdf_model::Appearance::Stream(_) => Shown::Stream,
                ifpdf_model::Appearance::Own => Shown::Own,
                ifpdf_model::Appearance::Empty => Shown::Empty,
            };
            same("вид", shown, view)?;
            same("gs repair", annotation.repair().is_some(), repair)?;
            same("R11+", annotation.pending(), pending)?;
            same("/Border mark", annotation.link_ap_border(), mark)?;
            same("no stream", annotation.gs_runs_no_stream(), no_stream)?;
            let placed = annotation
                .placement(doc)
                .map_err(|error| error.to_string())?;
            match mark {
                Some(ifpdf_model::LinkApBorder::Stop) => {
                    same("placement", placed, ifpdf_model::Place::Synth)
                }
                Some(ifpdf_model::LinkApBorder::Short) => same(
                    "placement",
                    placed,
                    ifpdf_model::Place::Refuse(ifpdf_model::ANNOT_LINK_AP_BORDER_SHORT),
                ),
                // The row's appearance has no `/Resources`: stamped on its own page only.
                None if no_stream => same(
                    "placement on page",
                    matches!(
                        annotation
                            .placement_on_page(doc)
                            .map_err(|error| error.to_string())?,
                        ifpdf_model::Place::Stamp { .. }
                    ),
                    true,
                ),
                None => Ok(()),
            }
        })
}

/// A print `Link` without `/AP` with `/C [1 0 0]`, `/Border [0 0 2]` and `/RD`, and its answer
/// by the render's reading: [`Annotation::link_view`] with the stop text, or, with `own`, the
/// own reading after it.
///
/// [`Annotation::link_view`]: ifpdf_model::Annotation::link_view
fn link_rd(
    name: &'static str,
    rd: &str,
    gs: &'static str,
    own: bool,
    expect: (ifpdf_model::LinkView, &'static str),
) -> Case {
    let body = format!(
        "<< /Type /Annot /Subtype /Link /F 4 /C [1 0 0] /Border [0 0 2] /RD {rd} /Rect [50 40 70 60] >>"
    );
    let bytes = annotated("", "[5 0 R]", &[(5, &body)], &[]);
    Case::new(name, "Отбор", bytes, Expect::Accept(NONE), gs)
        .ink(false)
        .check(move |doc| {
            let list = first(doc)?
                .annotations()
                .map_err(|error| error.to_string())?
                .value;
            let [annotation] = list.as_slice() else {
                return Err(format!("аннотаций {}", list.len()));
            };
            same(
                "вид",
                matches!(annotation.appearance(), ifpdf_model::Appearance::Own),
                true,
            )?;
            let view = annotation
                .link_view_text(&mut &*doc, own)
                .map_err(|error| error.to_string())?;
            same("link view", view, expect.clone())
        })
}

//
fn selection() -> Vec<Case> {
    use ifpdf_model::Pending;
    let none = Pending::default();
    let synth = Pending {
        synth: true,
        ..Pending::default()
    };
    let with_ap = |keys: &str| annotated("", "[5 0 R]", &[(5, &note(keys))], &[]);
    let raw = |keys: &str| {
        let body = format!("<< /Type /Annot {keys} /Rect [50 40 70 60] >>");
        annotated("", "[5 0 R]", &[(5, &body)], &[])
    };
    let rotated = |keys: &str, rotate: u16| {
        let body = note(keys);
        let appearance = ap();
        with_page(
            "",
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Rotate {rotate} \
                 /Resources << >> /Contents 4 0 R /Annots [5 0 R] >>"
            ),
            &[(5, &body), (6, &appearance)],
            &[],
        )
    };
    const ANNOTS_ONLY: &[(S, &str)] = &[(S::Annots, "pdf.annots")];
    const ERROR: &str = "There was an error in an annotation";
    const WARNING: &str = "error in annotation";
    const APPEARANCE: &str = "error in annotation Appearance";
    // The errors of `k_b_null`, `k_b_num` and of `k_b_dneg`.
    const TYPECHECK: &str = "/typecheck";
    const RANGECHECK: &str = "/rangecheck";
    vec![
        selected(
            "popup_open",
            with_ap("/Subtype /Popup /F 4 /Open true"),
            true,
            true,
            ANNOTS_ONLY,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "popup_open_f0",
            with_ap("/Subtype /Popup /F 0 /Open true"),
            false,
            false,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "popup_open_false",
            with_ap("/Subtype /Popup /F 4 /Open false"),
            false,
            false,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "popup_open_no_ap",
            raw("/Subtype /Popup /F 4 /Open true"),
            true,
            false,
            NONE,
            UNMEASURED,
            Shown::Own,
            false,
            // The own appearance builder answers, no pending mark.
            none,
        ),
        selected(
            "link_bs",
            with_ap("/Subtype /Link /F 4 /BS << /W 2 >>"),
            true,
            true,
            BY_STANDARD,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "link_bs_w0",
            with_ap("/Subtype /Link /F 4 /BS << /W 0 >>"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        // By the standard the appearance only (ISO 32000-2 §12.5.5).
        selected(
            "link_frame",
            with_ap("/Subtype /Link /F 4"),
            true,
            true,
            BY_STANDARD,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "link_border_0",
            with_ap("/Subtype /Link /F 4 /Border [0 0 0]"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "link_border_2",
            with_ap("/Subtype /Link /F 4 /Border [0 0 2]"),
            true,
            true,
            BY_STANDARD,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        // A width below 0, the appearance only, silent (`k_b_wneg`).
        selected(
            "link_border_neg",
            with_ap("/Subtype /Link /F 4 /Border [0 0 -2]"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        // D1 (c): null is absent (ISO 32000-2 §7.3.9); gs draws nothing (`k_b_null`) and runs no
        // appearance stream.
        selected_link(
            "link_border_null",
            with_ap("/Subtype /Link /F 4 /Border null"),
            true,
            true,
            BY_STANDARD,
            TYPECHECK,
            Shown::Stream,
            false,
            none,
            None,
            true,
        ),
        // D1 (e): gs draws nothing, not the appearance (`k_b_num`, `k_b_dneg`).
        selected_link(
            "link_border_num",
            with_ap("/Subtype /Link /F 4 /Border 4"),
            true,
            true,
            NONE,
            TYPECHECK,
            Shown::Stream,
            false,
            none,
            Some(ifpdf_model::LinkApBorder::Stop),
            false,
        ),
        selected_link(
            "link_border_dash_neg",
            with_ap("/Subtype /Link /F 4 /Border [0 0 4 [-1 2]]"),
            true,
            true,
            NONE,
            RANGECHECK,
            Shown::Stream,
            false,
            none,
            Some(ifpdf_model::LinkApBorder::Stop),
            false,
        ),
        // D1 (f) and the `/BS` and `/C` shapes D1 does not read: gs's own drawing, as before.
        selected(
            "link_border_corner_name",
            with_ap("/Subtype /Link /F 4 /Border [/a 0 2]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            synth,
        ),
        // A non-number corner is (f) also with a name or a negative width; a width of exactly 0
        // stays drawn, as before D1.
        selected(
            "link_border_corner_name_wname",
            with_ap("/Subtype /Link /F 4 /Border [/a 0 /x]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            synth,
        ),
        selected(
            "link_border_corner_name_wneg",
            with_ap("/Subtype /Link /F 4 /Border [/a 0 -2]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            synth,
        ),
        selected(
            "link_border_corner_name_w0",
            with_ap("/Subtype /Link /F 4 /Border [/a 0 0]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "link_bs_num",
            with_ap("/Subtype /Link /F 4 /BS 5 /Border [0 0 2]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            synth,
        ),
        selected(
            "link_c_name",
            with_ap("/Subtype /Link /F 4 /C /Red /Border [0 0 2]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            synth,
        ),
        // `/C` null with a D1 (a) `/Border` is absent (§7.3.9), the appearance only, one
        // note; gs draws nothing and runs no appearance stream (`k_cnull_*`, `cut_k_cnull`).
        // With a D1 (b) `/Border` as before (not measured).
        selected_link(
            "link_c_null",
            with_ap("/Subtype /Link /F 4 /C null /Border [0 0 2]"),
            true,
            true,
            BY_STANDARD,
            ERROR,
            Shown::Stream,
            false,
            none,
            None,
            true,
        ),
        selected(
            "link_c_null_b_neg",
            with_ap("/Subtype /Link /F 4 /C null /Border [0 0 -2]"),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            synth,
        ),
        // An `/RD` not of four numbers stops in the render's reading; `lk_rd_neg_t`: a
        // negative side is the own reading's, drawn.
        link_rd(
            "link_rd_two",
            "[10 10]",
            ERROR,
            false,
            (ifpdf_model::LinkView::Stop, ifpdf_model::ANNOT_LINK_RD_FORM),
        ),
        link_rd(
            "link_rd_null",
            "null",
            ERROR,
            false,
            (ifpdf_model::LinkView::Stop, ifpdf_model::ANNOT_LINK_RD_FORM),
        ),
        link_rd(
            "link_rd_neg",
            "[-5 10 10 10]",
            CLEAN,
            true,
            (
                ifpdf_model::LinkView::Border(
                    ifpdf_model::LinkBorder {
                        color: vec![1.0, 0.0, 0.0],
                        width: 2.0,
                        dash: Vec::new(),
                        // `/Rect [50 40 70 60]` reduced to [45 50 60 50], then by the half width.
                        rect: [46.0, 51.0, 13.0, -2.0],
                    },
                    Some(ifpdf_model::BorderNote {
                        code: "pdf.gs_reading",
                        text: ifpdf_model::ANNOT_LINK_RD,
                    }),
                ),
                ifpdf_model::ANNOT_LINK_NO_STYLE,
            ),
        ),
        // A transparent border, the appearance; the run gives the note.
        selected_link(
            "link_c_empty",
            with_ap("/Subtype /Link /F 4 /C []"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
            None,
            true,
        ),
        selected(
            "link_c_2",
            with_ap("/Subtype /Link /F 4 /C [1 0]"),
            true,
            false,
            NONE,
            ERROR,
            Shown::Empty,
            true,
            none,
        ),
        selected(
            "link_c_5",
            with_ap("/Subtype /Link /F 4 /C [1 0 0 0 0]"),
            true,
            false,
            NONE,
            ERROR,
            Shown::Empty,
            true,
            none,
        ),
        // The appearance with a drawn note of the run, no refusing repair.
        selected_link(
            "link_border_short",
            with_ap("/Subtype /Link /F 4 /Border [0 0]"),
            true,
            true,
            NONE,
            WARNING,
            Shown::Stream,
            false,
            none,
            Some(ifpdf_model::LinkApBorder::Short),
            false,
        ),
        selected(
            "square_c_2",
            with_ap("/Subtype /Square /F 4 /C [1 0]"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "ap_d_only",
            raw("/Subtype /Square /F 4 /AP << /D 6 0 R >>"),
            true,
            true,
            NONE,
            APPEARANCE,
            Shown::Stream,
            true,
            none,
        ),
        selected(
            "ap_r_only",
            raw("/Subtype /Square /F 4 /AP << /R 6 0 R >>"),
            true,
            true,
            NONE,
            APPEARANCE,
            Shown::Stream,
            true,
            none,
        ),
        selected(
            "ap_empty",
            raw("/Subtype /Square /F 4 /AP << >>"),
            true,
            false,
            NONE,
            APPEARANCE,
            Shown::Own,
            true,
            none,
        ),
        selected(
            "ap_states_no_as",
            raw("/Subtype /Square /F 4 /AP << /N << /On 6 0 R >> >>"),
            true,
            false,
            NONE,
            APPEARANCE,
            Shown::Own,
            true,
            none,
        ),
        selected(
            "ap_as_missing",
            raw("/Subtype /Square /F 4 /AS /Off /AP << /N << /On 6 0 R >> >>"),
            true,
            false,
            ANNOTS_ONLY,
            CLEAN,
            Shown::Empty,
            false,
            none,
        ),
        selected(
            "ap_as_on",
            raw("/Subtype /Square /F 4 /AS /On /AP << /N << /On 6 0 R >> >>"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "no_zoom",
            with_ap("/Subtype /Square /F 12"),
            true,
            true,
            READING,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "no_rotate_90",
            rotated("/Subtype /Square /F 20", 90),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            Pending {
                no_rotate: true,
                ..Pending::default()
            },
        ),
        selected(
            "no_rotate_0",
            rotated("/Subtype /Square /F 20", 0),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "fixed_print",
            with_ap("/Subtype /Watermark /F 4 /FixedPrint << /Matrix [1 0 0 1 30 0] >>"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            Pending {
                fixed_print: true,
                ..Pending::default()
            },
        ),
        selected(
            "ca_1_7",
            with_ap("/Subtype /Square /F 4 /CA 0.5"),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            none,
        ),
        selected(
            "ca_2_0",
            annotated(
                "/Version /2.0",
                "[5 0 R]",
                &[(5, &note("/Subtype /Square /F 4 /CA 0.5"))],
                &[],
            ),
            true,
            true,
            NONE,
            CLEAN,
            Shown::Stream,
            false,
            // Not used with the stream, `/BM` apart from it.
            Pending {
                opacity: true,
                ..Pending::default()
            },
        ),
        selected(
            "bm_normal_2_0",
            annotated(
                "/Version /2.0",
                "[5 0 R]",
                &[(5, &note("/Subtype /Square /F 4 /BM /Normal /CA 1"))],
                &[],
            ),
            true,
            true,
            NONE,
            UNMEASURED,
            Shown::Stream,
            false,
            none,
        ),
    ]
}
