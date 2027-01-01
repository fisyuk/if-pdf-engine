//! A3: annotations at printing against gs. The hashes — `tests/annots.tsv` (the stand —
//! `tests/r11/harness.rs`).
//!
//! Inputs:
//! - the 'Show' and `/Annots` rows of `crates/ifpdf-model/tests/common/annot_cases.rs`;
//! - the rows of measurement Z2 and Z3 (`z3_synth.py`);
//!
//!
//! - the AM family: `/Rect`, `/BBox`, `/Matrix` × `/Rotate`;
//! - the appearance group and turning the compositor on, appearance spot colourants without
//!   annotations (§1.11).
//!
//! Catches: a printed annotation raster ≠ gs (appearance choice, `/Rect`–`/BBox`–`/Matrix` fit,
//! `/Rotate`, flags, appearance groups); axes: `normal`/`draft` — the draft path;
//! `tiffsep`/`psdcmyk16` — 8- and 16-bit samples; 72 ppi, a case's own ppi only where a rule is not
//! seen at 72 (`Case::at_ppi`).

mod common;
#[path = "r11/harness.rs"]
mod harness;
#[path = "../../ifpdf-model/tests/common/mod.rs"]
mod model;

use harness::{Case, Expect, case};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/annots.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test annots";
const TITLE: &str = "annotations";

const R11_PLUS: &str = "R11+";
/// The own `Stamp` `/Draft` on `psdcmyk16` against gs: |Δ| ≤ 2 per plate, the file holds its own
/// hash (`over=252 max=2` on `psdcmyk16`, equal on `tiffsep`).
const STAMP_CMYK_16: u16 = 2;
/// The compositor in 16 bits is in the neighbour.
///
///
const STROKE_SA: &str = "table 51 and 10.7.5";

/// The standard clauses of the 'by the standard' rows.
const PRINT_FLAG: &str = "ISO 32000-1 Table 165";
const OC: &str = "ISO 32000-1 §8.11.3.3";
const LINK_C: &str = "ISO 32000-2 Table 166, C";
const INVISIBLE_FLAG: &str = "ISO 32000-2 Table 167, bit 1";
const LINK_BS: &str = "ISO 32000-2 §12.5.5";
const NO_ROTATE: &str = "ISO 32000-2 12.5.3";

const VIEW: &str = "0 1 0 0 k 0 0 100 100 re f";
/// For a `Link` the appearance is an inner square: the gs border at the edge is not covered by it
/// (Z2).
const LINK_VIEW: &str = "0 1 0 0 k 10 10 80 80 re f";
const R: &str = "/Rect [100 0 200 100]";
const AP: &str = "/AP << /N 5 0 R >>";
const OCP: &str = "/OCProperties << /OCGs [10 0 R 11 0 R] /D << /OFF [11 0 R] >> >>";
const BBOX: &str = "/BBox [0 0 100 100]";
const CONTENT: &str = "1 0 0 0 k 0 0 100 100 re f";

/// Like `annotated` of Z2: a 200 × 100 page, light blue content on the left, the annotation `<<
/// /Type /Annot {annot} >>` on the right; the appearance is object 5 (`/BBox [0 0 100 100]`,
/// magenta).
#[derive(Default)]
struct Page<'a> {
    annot: &'a str,
    version: &'a str,
    catalog: &'a str,
    page: &'a str,
    view: &'a str,
    view_dict: &'a str,
    /// The `/BBox` of the appearance; `None` — `[0 0 100 100]`, an empty string — no `/BBox`.
    bbox: Option<&'a str>,
    /// The `/MediaBox`; empty — `[0 0 200 100]`.
    media: &'a str,
    /// The page content; `None` — a light blue square on the left.
    content: Option<&'a str>,
    /// The body of the page `/Resources`; empty — no key.
    resources: &'a str,
    /// Extra: objects 6…9, 12… .
    objects: Vec<(u32, String)>,
}

impl Page<'_> {
    fn pdf(&self) -> Vec<u8> {
        let version = if self.version.is_empty() {
            "1.7"
        } else {
            self.version
        };
        let media = if self.media.is_empty() {
            "0 0 200 100"
        } else {
            self.media
        };
        let resources = if self.resources.is_empty() {
            String::new()
        } else {
            format!(" /Resources << {} >>", self.resources)
        };
        let mut objects = vec![
            (
                1,
                format!("<< /Type /Catalog /Pages 2 0 R {} >>", self.catalog),
            ),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
            (
                3,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] {}{resources} /Contents \
                     4 0 R /Annots [<< /Type /Annot {} >>] >>",
                    self.page, self.annot
                ),
            ),
            (4, model::stream("", self.content.unwrap_or(CONTENT))),
            (
                5,
                model::stream(
                    &format!(
                        "/Type /XObject /Subtype /Form {} {}",
                        self.bbox.unwrap_or(BBOX),
                        self.view_dict
                    ),
                    if self.view.is_empty() {
                        VIEW
                    } else {
                        self.view
                    },
                ),
            ),
            (10, "<< /Type /OCG /Name (L1) >>".into()),
            (11, "<< /Type /OCG /Name (L2) >>".into()),
        ];
        objects.extend(self.objects.iter().cloned());
        model::build(version, &objects, "", &[])
    }
}

/// An annotation appearance with a chain of `n` forms inside (objects 100…99 + n): the appearance
/// is `/X Do`, each form of the chain is the `/X Do` of the next, the last is magenta
/// (`z2_forms.py`).
fn nested_view(n: u32) -> Vec<u8> {
    let objects = (0..n)
        .map(|k| {
            let body = if k + 1 < n {
                model::stream(
                    &format!("/Type /XObject /Subtype /Form {BBOX} /Resources << /XObject << /X {} 0 R >> >>", 101 + k),
                    "/X Do",
                )
            } else {
                model::stream(&format!("/Type /XObject /Subtype /Form {BBOX}"), VIEW)
            };
            (100 + k, body)
        })
        .collect();
    Page {
        annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
        view: "/X Do",
        view_dict: "/Resources << /XObject << /X 100 0 R >> >>",
        objects,
        ..Page::default()
    }
    .pdf()
}

fn annotated(annot: &str) -> Vec<u8> {
    Page {
        annot,
        ..Page::default()
    }
    .pdf()
}

/// The objects of [`fixed_print_rot`]: the page with `page` keys and `content`, the appearance 5 (a
/// 40 × 40 magenta square).
fn fixed_objects(page: &str, content: &str) -> Vec<(u32, String)> {
    vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R {page} /Resources << >> /Contents 4 0 R >>"),
        ),
        (4, model::stream("", content)),
        (
            5,
            model::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                "0 1 0 0 k 0 0 40 40 re f",
            ),
        ),
    ]
}

/// The page keys of [`fixed_print_rot`].
const FIXED_ROT_PAGE: &str = "/MediaBox [0 0 100 50] /UserUnit 2 /Rotate 90 /Annots [<< /Type \
                              /Annot /Subtype /Watermark /F 4 /Rect [40 40 80 80] /AP << /N 5 0 \
                              R >> /FixedPrint << /Type /FixedPrint /Matrix [1 0 0 1 -30 0] /H \
                              0.5 /V 0.5 >> >>]";

/// A `Media::Fixed` canvas is known target media. The page of [`fixed_print_rot`] on a 160 × 240
/// pt canvas places R′ = [−30 0 10 40] moved by (0.5·160, 0.5·240) on [50 120 90 160], inside the
/// page region [0 0 100 200] at the canvas's lower left (its page-box clip stays). The twin draws
/// the appearance there by content on an upright 160 × 240 page. It catches the page box taken
/// instead of the canvas ([20 100 60 140]).
#[test]
fn fixed_print_on_fixed_canvas() {
    let render = |pdf: &[u8], media: ifpdf_render::Media| {
        let doc = common::open(pdf);
        let page = doc.page(1).expect("page").expect("the page is readable");
        let mut options = ifpdf_render::Options::new(72);
        options.media = media;
        ifpdf_render::render(&doc, &page, &options).expect("render")
    };
    let pdf = model::build(
        "1.7",
        &fixed_objects(FIXED_ROT_PAGE, "0.2 0 0 0 k 0 0 200 200 re f"),
        "",
        &[],
    );
    let own = render(
        &pdf,
        ifpdf_render::Media::Fixed {
            width: 160.0,
            height: 240.0,
        },
    );
    let twin = model::build(
        "1.7",
        &fixed_objects(
            "/MediaBox [0 0 160 240]",
            "0.2 0 0 0 k 0 0 100 200 re f 0 1 0 0 k 50 120 40 40 re f",
        ),
        "",
        &[],
    );
    let twin = render(&twin, ifpdf_render::Media::Page);
    assert_eq!(
        common::plates_hash(&common::to_gsref(&own.plates)),
        common::plates_hash(&common::to_gsref(&twin.plates)),
        "≠ the twin"
    );
    assert!(
        own.warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard" && w.text.contains("§12.5.6.22")),
        "{:?}",
        own.warnings
    );
    assert!(own.omitted.list.is_empty(), "{:?}", own.omitted.list);
}

/// A page-space render has no target media, so the `Watermark` is placed on the page's `MediaBox`;
/// the `Media::Page` render places it on the page box, the same box here. The page of
/// [`fixed_print_rot`] without `/Rotate` (page space ignores it) on `MediaBox` [40 30 140 80] with
/// `/UserUnit 2`: both renders equal byte for byte, both with the note. It catches the box shift or
/// `/UserUnit` of the fallback applied twice or not at all.
#[test]
fn fixed_print_in_page_space_on_media_box() {
    let render = |pdf: &[u8], page_space: bool| {
        let doc = common::open(pdf);
        let page = doc.page(1).expect("page").expect("the page is readable");
        let mut options = ifpdf_render::Options::new(72);
        options.page_space = page_space;
        ifpdf_render::render(&doc, &page, &options).expect("render")
    };
    let page = FIXED_ROT_PAGE
        .replace("/MediaBox [0 0 100 50]", "/MediaBox [40 30 140 80]")
        .replace(" /Rotate 90", "");
    let pdf = model::build(
        "1.7",
        &fixed_objects(&page, "0.2 0 0 0 k 0 0 200 200 re f"),
        "",
        &[],
    );
    let (own, on_page) = (render(&pdf, true), render(&pdf, false));
    assert_eq!(
        common::plates_hash(&common::to_gsref(&own.plates)),
        common::plates_hash(&common::to_gsref(&on_page.plates)),
        "page space ≠ the page box"
    );
    for rendered in [&own, &on_page] {
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.code == "pdf.by_standard" && w.text.contains("§12.5.6.22")),
            "{:?}",
            rendered.warnings
        );
        assert!(
            rendered.omitted.list.is_empty(),
            "{:?}",
            rendered.omitted.list
        );
    }
}

/// A printed `Watermark` with a valid `/FixedPrint` on a page with `/UserUnit 2` and `/Rotate 90`
/// (MediaBox [0 0 100 50], the target media 100 × 200 pt) is placed by ISO 32000-2 §12.5.6.22: R′ =
/// [−30 0 10 40] moved by (0.5·100, 0.5·200) lands on [20 100 60 140] of the media, unscaled. The
/// twin draws the appearance there by content on an upright 100 × 200 page. gs ignores the key. One
/// `tiffsep` job: the placement adds no 16-bit code.
fn fixed_print_rot() -> Case {
    let objects = fixed_objects;
    let fill = "0.2 0 0 0 k 0 0 200 200 re f";
    let pdf = model::build("1.7", &objects(FIXED_ROT_PAGE, fill), "", &[]);
    let twin = model::build(
        "1.7",
        &objects(
            "/MediaBox [0 0 100 200]",
            &format!("{fill} 0 1 0 0 k 20 100 40 40 re f"),
        ),
        "",
        &[],
    );
    let mut c = case("З2-fixedprint_rot", pdf).standard_as("ISO 32000-2 §12.5.6.22", twin);
    c.psd_job = false;
    c
}

/// The Z2 rows (R2).
fn z2_rows() -> Vec<Case> {
    let a = |keys: &str| annotated(&format!("{keys} {R} {AP}"));
    let link = |keys: &str| {
        Page {
            annot: &format!("/Subtype /Link {keys} {R} {AP}"),
            view: LINK_VIEW,
            ..Page::default()
        }
        .pdf()
    };
    let with = |page: Page<'_>| page.pdf();
    vec![
        case("З2-square_print", a("/Subtype /Square /F 4")),
        case("З2-square_noprint", a("/Subtype /Square /F 0")),
        case("З2-square_hidden", a("/Subtype /Square /F 6")),
        case("З2-square_noview", a("/Subtype /Square /F 36")),
        case("З2-square_invisible", a("/Subtype /Square /F 5")),
        case("З2-3d_noprint", a("/Subtype /3D /F 0"))
            .standard_as(PRINT_FLAG, a("/Subtype /3D /F 2")),
        case("З2-3d_print", a("/Subtype /3D /F 4")),
        case(
            "З2-oc_hidden",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /OC 11 0 R {R} {AP}"),
                catalog: OCP,
                ..Page::default()
            }),
        )
        .standard_as(
            OC,
            with(Page {
                annot: &format!("/Subtype /Square /F 0 /OC 11 0 R {R} {AP}"),
                catalog: OCP,
                ..Page::default()
            }),
        ),
        // An empty appearance is not drawn by gs either: `pdf.by_standard` is not needed.
        //
        case(
            "З2-oc_hidden_c_empty",
            with(Page {
                annot: &format!("/Subtype /Link /F 4 /C [] /OC 11 0 R {R} {AP}"),
                view: LINK_VIEW,
                catalog: OCP,
                ..Page::default()
            }),
        ),
        // An own appearance without `/AP` is empty by the data (R3: a `Link` of width 0): for an
        // annotation hidden by a layer `pdf.by_standard` is not needed.
        case(
            "З2-oc_hidden_own_empty",
            with(Page {
                annot: &format!("/Subtype /Link /F 4 /BS << /W 0 >> /OC 11 0 R {R}"),
                catalog: OCP,
                ..Page::default()
            }),
        ),
        case(
            "З2-oc_visible",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /OC 10 0 R {R} {AP}"),
                catalog: OCP,
                ..Page::default()
            }),
        ),
        case(
            "З2-ap_oc_hidden",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
                catalog: OCP,
                view_dict: "/OC 11 0 R",
                ..Page::default()
            }),
        ),
        case("З2-link_ap_bs", link("/F 4 /BS << /W 2 >>"))
            .standard_as(LINK_BS, link("/F 4 /BS << /W 0 >>")),
        case("З2-link_ap_bs_w0", link("/F 4 /BS << /W 0 >>")),
        // The appearance only, by the standard.
        case("З2-link_ap_default", link("/F 4")).standard_as(LINK_BS, link("/F 4 /Border [0 0 0]")),
        case("З2-link_ap_border0", link("/F 4 /Border [0 0 0]")),
        case("З2-link_ap_border2", link("/F 4 /Border [0 0 2]"))
            .standard_as(LINK_BS, link("/F 4 /Border [0 0 0]")),
        // The border is transparent; gs draws nothing.
        case("З2-link_ap_c_empty", link("/F 4 /C []"))
            .standard_as(LINK_C, link("/F 4 /Border [0 0 0]")),
        case("З2-link_ap_c_empty_bs", link("/F 4 /C [] /BS << /W 2 >>"))
            .standard_as(LINK_C, link("/F 4 /Border [0 0 0]")),
        // The appearance, as gs draws it, with its warning; the drawn `pdf.gs_repair` note is in
        // `repairs`, which the harness does not read.
        //
        case("З2-link_ap_border_short", link("/F 4 /Border [0 0]")).complaint(),
        // Nothing of the Link drawn, the page is.
        case("З2-link_ap_c2", link("/F 4 /C [1 0]")).complaint(),
        case("З2-link_ap_c5", link("/F 4 /C [1 0 0 0 0]")).complaint(),
        case("З2-link_noprint", link("/F 0")),
        case("З2-popup_open_ap", a("/Subtype /Popup /F 4 /Open true")).warns("pdf.annots"),
        case("З2-popup_ap", a("/Subtype /Popup /F 4")),
        case(
            "З2-popup_open_noprint",
            a("/Subtype /Popup /F 0 /Open true"),
        ),
        // `/AP` without `/N` and an `/AP /N` state dictionary without `/AS` are drawn as gs
        // draws them, with the `pdf.content` note naming the clause; the page is no longer
        // refused.
        case(
            "З2-no_n_d",
            annotated(&format!("/Subtype /Square /F 4 {R} /AP << /D 5 0 R >>")),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З2-no_n_r",
            annotated(&format!("/Subtype /Square /F 4 {R} /AP << /R 5 0 R >>")),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З2-ap_empty",
            annotated(&format!("/Subtype /Square /F 4 {R} /AP << >>")),
        )
        .warns("pdf.content")
        .complaint(),
        case("З2-square_ap_c2", a("/Subtype /Square /F 4 /C [1 0]")),
        case(
            "З2-square_ap_ic5",
            a("/Subtype /Square /F 4 /IC [1 0 0 0 0]"),
        ),
        case(
            "З2-popup_open_ap_half",
            with(Page {
                annot: &format!("/Subtype /Popup /F 4 /Open true {R} {AP}"),
                view: "0 1 0 0 k 0 0 50 100 re f",
                ..Page::default()
            }),
        )
        .warns("pdf.annots"),
        case(
            "З2-state_no_as_ic",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /IC [0 0 1] /AP << /N << /On 5 0 R >> >>"
            )),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З2-state_no_as",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /AP << /N << /On 5 0 R >> >>"
            )),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З2-as_missing",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /AS /Off /AP << /N << /On 5 0 R >> >>"
            )),
        )
        .warns("pdf.annots"),
        case(
            "З2-as_on",
            annotated(&format!(
                "/Subtype /Square /F 4 {R} /AS /On /AP << /N << /On 5 0 R >> >>"
            )),
        ),
        case("З2-nozoom", a("/Subtype /Square /F 12")).warns("pdf.gs_reading"),
        // NoRotate turns the square about the upper-left corner of `/Rect` (100, 100) onto x
        // 100–200, y 100–200, off the page; gs draws it as without the flag. The twin: the
        // annotation hidden (`/F 22`), nothing of it on the page.
        case(
            "З2-norotate_rot90",
            with(Page {
                annot: &format!("/Subtype /Square /F 20 {R} {AP}"),
                page: "/Rotate 90",
                ..Page::default()
            }),
        )
        .standard_as(
            NO_ROTATE,
            with(Page {
                annot: &format!("/Subtype /Square /F 22 {R} {AP}"),
                page: "/Rotate 90",
                ..Page::default()
            }),
        ),
        case(
            "З2-rot90",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
                page: "/Rotate 90",
                ..Page::default()
            }),
        ),
        // Without `/Type` the fixed print dictionary is broken (Table 194): ignored as gs does, with
        // a `pdf.content` note.
        case(
            "З2-fixedprint",
            a("/Subtype /Watermark /F 4 /FixedPrint << /Matrix [1 0 0 1 30 0] /H 0.5 /V 0.5 >>"),
        )
        .warns("pdf.content"),
        fixed_print_rot(),
        case("З2-printermark", a("/Subtype /PrinterMark /F 4")),
        case("З2-trapnet", a("/Subtype /TrapNet /F 4")),
        case("З2-unknown_subtype", a("/Subtype /Foo /F 4")),
        // `/CA` does not apply in PDF 1.x (Table 170, gs likewise). The compositor turns `/CA` on,
        // as in gs, also in 16 bits.
        case("З2-ca_17", a("/Subtype /Square /F 4 /CA 0.5")),
        case(
            "З2-ca_20",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /CA 0.5 {R} {AP}"),
                version: "2.0",
                ..Page::default()
            }),
        )
        .draft_too(),
        case(
            "З2-ca_20_catalog",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /CA 0.5 {R} {AP}"),
                catalog: "/Version /2.0",
                ..Page::default()
            }),
        )
        .draft_too(),
        case(
            "З2-bm_20",
            with(Page {
                annot: &format!("/Subtype /Square /F 4 /BM /Multiply {R} {AP}"),
                version: "2.0",
                ..Page::default()
            }),
        )
        // The appearance painted with `/BM` (Table 166), over a white page the same picture
        // as gs's, which paints it without the mode; the note counted.
        .draft_too()
        .match_counted("/BM /Multiply"),
        case("З2-widget_bare", a("/Subtype /Widget /F 4")).expect(Expect::Error),
        case("З2-widget_ft_t", a("/Subtype /Widget /F 4 /FT /Tx /T (a)")),
    ]
}

/// The Z2 rows by R4: numbers, special cases, state.
fn z2_view_rows() -> Vec<Case> {
    let sq = |annot: &str| format!("/Subtype /Square /F 4 {annot}");
    let with = |page: Page<'_>| page.pdf();
    vec![
        case("З2в-plain", annotated(&sq(&format!("{R} {AP}")))),
        case(
            "З2в-rect_reversed",
            annotated(&sq(&format!("/Rect [200 100 100 0] {AP}"))),
        ),
        case(
            "З2в-bbox_offset",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 k 100 200 5 10 re f",
                bbox: Some("/BBox [100 200 110 210]"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-matrix_rot",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 k 0 0 50 50 re f",
                bbox: Some("/BBox [0 0 100 50]"),
                view_dict: "/Matrix [0 1 -1 0 0 0]",
                ..Page::default()
            }),
        ),
        case(
            "З2в-matrix_scale",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 k 0 0 25 50 re f",
                bbox: Some("/BBox [0 0 50 50]"),
                view_dict: "/Matrix [2 0 0 2 0 0]",
                ..Page::default()
            }),
        ),
        case(
            "З2в-rect_zero_width",
            annotated(&sq(&format!("/Rect [150 0 150 100] {AP}"))),
        )
        // Drawn as gs draws it.
        .complaint(),
        case(
            "З2в-rect_zero_height",
            annotated(&sq(&format!("/Rect [100 50 200 50] {AP}"))),
        )
        // Drawn as gs draws it.
        .complaint(),
        case(
            "З2в-no_bbox",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                bbox: Some(""),
                ..Page::default()
            }),
        )
        .draft_too()
        .complaint(),
        case(
            "З2в-bbox_degenerate",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                bbox: Some("/BBox [0 0 0 100]"),
                ..Page::default()
            }),
        )
        .complaint()
        .warns("pdf.content"),
        case("З2в-rect_missing", annotated(&sq(AP))).warns("pdf.annots"),
        case(
            "З2в-rect_len3",
            annotated(&sq(&format!("/Rect [100 0 200] {AP}"))),
        )
        .expect(Expect::Error),
        case(
            "З2в-bbox_len3",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                bbox: Some("/BBox [0 0 100]"),
                ..Page::default()
            }),
        )
        .draft_too()
        .complaint(),
        case(
            "З2в-matrix_len5",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view_dict: "/Matrix [1 0 0 1 0]",
                ..Page::default()
            }),
        )
        .draft_too()
        .complaint(),
        case(
            "З2в-matrix_degenerate",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view_dict: "/Matrix [0 0 0 0 0 0]",
                ..Page::default()
            }),
        ),
        // M12: the `/Rect` numbers in float32 are visible only at large coordinates; the
        // half-appearance edge is 67 with float32 and 66.6 without it (`z2_view.py`, `rect_f32`).
        case(
            "З2в-rect_f32",
            with(Page {
                annot: &sq(&format!("/Rect [8400017.4 0 8400116.6 100] {AP}")),
                media: "8400000 0 8400200 100",
                content: Some("1 0 0 0 k 8400000 0 10 100 re f"),
                view: "0 1 0 0 k 50 0 50 100 re f",
                ..Page::default()
            }),
        ),
        // Not all integers above 2²⁴ fit float32; the half-appearance edge is 67 with float32 and
        // 66.5 without it (`z2_view.py`, `rect_int24`).
        case(
            "З2в-rect_int24",
            with(Page {
                annot: &sq(&format!("/Rect [16777217 0 16777318 100] {AP}")),
                media: "16777200 0 16777400 100",
                content: Some("1 0 0 0 k 16777200 0 10 100 re f"),
                view: "0 1 0 0 k 50 0 50 100 re f",
                ..Page::default()
            }),
        ),
        // The scale rule: xx·sx in double stored to float32, not xx·f32(sx). At 600 ppi the left
        // edge of the fill is 680.25 px, by the second rule — 679.75: pixel 679 is empty in gs.
        //
        case(
            "З2в-scale_rule",
            with(Page {
                annot: &sq(&format!("/Rect [50 0 178.875 100] {AP}")),
                bbox: Some("/BBox [532136.375 0 532272.625 100]"),
                view: "0 1 0 0 k 532169.75 0 50 100 re f",
                ..Page::default()
            }),
        )
        .at_ppi(600),
        // Beyond the gs reading limit (an integer > 2³² − 1) — the value by the standard, without
        // float32: the `/Rect` width is 100, not 0 (f32(2³² + 1) = f32(2³² + 101) = 2³²), there is
        // no 'scale factor of zero' repair.
        case(
            "З2в-rect_beyond",
            with(Page {
                annot: &sq(&format!("/Rect [4294967297 0 4294967397 100] {AP}")),
                ..Page::default()
            }),
        )
        .expect(Expect::Own),
        // An appearance + 511 forms is drawn by gs (`z2_forms.py`).
        case("З2в-forms_511", nested_view(511)),
        case(
            "З2в-rot90_page",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                page: "/Rotate 90",
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_color",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 0 100 100 re f",
                content: Some("1 0 0 0 k 0 0 100 100 re f 0 0 1 0 k 5 w"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_clip",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                content: Some("1 0 0 0 k 0 0 100 100 re f 0 0 50 50 re W n"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_ctm",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                content: Some("1 0 0 0 k 0 0 100 100 re f 1 0 0 1 -50 0 cm"),
                ..Page::default()
            }),
        ),
        case(
            "З2в-state_q",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 0 100 100 re f",
                content: Some("1 0 0 0 k 0 0 100 100 re f q q 0 0 1 0 k"),
                ..Page::default()
            }),
        )
        .complaint(),
        //
        //
        //
        //
        case(
            "З2в-state_width",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                view: "0 1 0 0 K 0 50 m 100 50 l S",
                content: Some("1 0 0 0 k 0 0 100 100 re f 20 w"),
                ..Page::default()
            }),
        )
        .match_counted(STROKE_SA),
        case(
            "З2в-state_ca",
            with(Page {
                annot: &sq(&format!("{R} {AP}")),
                content: Some("1 0 0 0 k 0 0 100 100 re f /G gs"),
                resources: "/ExtGState << /G << /ca 0.5 >> >>",
                ..Page::default()
            }),
        ),
    ]
}

/// The Z3 rows: subtypes without `/AP` and the R3 branches.
fn z3_rows() -> Vec<Case> {
    const HELV: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let dr = "/DR << /Font << /Helv 6 0 R >> >>";
    let da = "/DA (/Helv 12 Tf 0 g)";
    // Without `/AP`: a white 200 × 100 page, the annotation is object 7, the font — 6, the parent —
    // 8.
    let page_at = |rect: &str, annot: &str, acroform: &str, parent: Option<&str>| {
        let fields = if parent.is_some() { "8 0 R" } else { "7 0 R" };
        let catalog = if acroform.is_empty() && parent.is_none() {
            String::new()
        } else {
            format!("/AcroForm << /Fields [{fields}] {acroform} >>")
        };
        let mut objects = vec![
            (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> \
                 /Annots [7 0 R] >>"
                    .to_string(),
            ),
            (6, HELV.to_string()),
            (7, format!("<< /Type /Annot /F 4 {rect} {annot} >>")),
        ];
        if let Some(parent) = parent {
            objects.push((8, parent.to_string()));
        }
        model::build("1.7", &objects, "", &[])
    };
    let page =
        |annot: &str, acroform: &str, parent: Option<&str>| page_at(R, annot, acroform, parent);
    let plain = |annot: &str| page(annot, "", None);
    let w = "/Subtype /Widget /T (a)";
    let wp = "/Subtype /Widget /Parent 8 0 R";
    let parent_tx = "<< /FT /Tx /T (p) /Kids [7 0 R] >>";
    let mut v = Vec::new();
    // The `Stamp` on `psdcmyk16`: |Δ| ≤ 2 in the magenta plate at 252 pixels, `tiffsep`
    // equal.
    //
    for (name, keys, complaint, psd) in [
        (
            "highlight",
            "/Subtype /Highlight /QuadPoints [100 100 200 100 100 0 200 0] /C [1 1 0]",
            false,
            None,
        ),
        (
            "stamp_draft",
            "/Subtype /Stamp /Name /Draft",
            true,
            Some(Expect::Quant16(STAMP_CMYK_16)),
        ),
    ] {
        let mut c = case(format!("З3-{name}"), plain(keys));
        if complaint {
            c = c.complaint();
        }
        if let Some(expect) = psd {
            c = c.on_psd(expect);
        }
        v.push(c);
    }
    // gs draws nothing and prints nothing, the own appearance is empty: 'matched' with gs.
    //
    for (name, keys) in [
        ("square_bare", "/Subtype /Square"),
        ("stamp", "/Subtype /Stamp"),
        ("redact", "/Subtype /Redact /C [0 0 1]"),
        ("caret", "/Subtype /Caret /C [0 0 1]"),
    ] {
        v.push(case(format!("З3-{name}"), plain(keys)));
    }
    // The R3 branches: `Widget`.
    v.extend([
        case(
            "З3-w_tx_da",
            page(&format!("{w} /FT /Tx {da} /MK << >>"), dr, None),
        ),
        case(
            "З3-w_tx_da_own_dr",
            plain(&format!("{w} /FT /Tx {da} {dr}")),
        ),
        case("З3-w_tx_noda", plain(&format!("{w} /FT /Tx"))),
        // The `/DA` font is a reference to a missing object: not found; gs repairs the xref table
        // with a message.
        case(
            "З3-w_tx_da_font_broken",
            page(
                &format!("{w} /FT /Tx {da}"),
                "/DR << /Font << /Helv 99 0 R >> >>",
                None,
            ),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З3-w_tx_da_nofont",
            page(&format!("{w} /FT /Tx {da}"), "", None),
        )
        .warns("pdf.content")
        .complaint(),
        // The widget value is drawn as gs draws it.
        case(
            "З3-w_tx_v",
            page(&format!("{w} /FT /Tx {da} /V (Abc)"), dr, None),
        ),
        // A Type 3 font of `/DA`, placed by the `d1` boxes of its H and y, and the face of the
        // engine map whose name `/DA` gives where no dictionary has the font. Catches a face not
        // reaching the device, the height by `/FontBBox`.
        //
        case(
            "S316-t3",
            model::build(
                "1.7",
                &[
                    (
                        1,
                        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] /DR << /Font \
                         << /T3 6 0 R >> >> >> >>"
                            .to_string(),
                    ),
                    (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
                    (
                        3,
                        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
                         /Annots [5 0 R] >>"
                            .to_string(),
                    ),
                    (4, model::stream("", "")),
                    (
                        5,
                        "<< /Type /Annot /Subtype /Widget /F 4 /Rect [10 10 190 90] /FT /Tx /T (f) \
                         /V (Hy) /DA (/T3 20 Tf 0 0 1 rg) >>"
                            .to_string(),
                    ),
                    (
                        6,
                        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix \
                         [0.001 0 0 0.001 0 0] /FirstChar 72 /LastChar 73 /Widths [1000 0] \
                         /Encoding << /Type /Encoding /Differences [72 /a 121 /a] >> /CharProcs \
                         << /a 7 0 R >> /Resources << >> >>"
                            .to_string(),
                    ),
                    (
                        7,
                        model::stream("", "1000 0 0 0 750 750 d1 0 0 750 750 re f"),
                    ),
                ],
                "",
                &[],
            ),
        ),
        case(
            "S316-face",
            page(
                &format!("{w} /FT /Tx /DA (/Times-Bold 20 Tf 0 0 1 rg) /V (Hy)"),
                dr,
                None,
            ),
        )
        .complaint(),
        // The `/MK` border.
        case(
            "З3-w_tx_mk_bg",
            page(&format!("{w} /FT /Tx {da} /MK << /BG [0 0 1] >>"), dr, None),
        ),
        // `/Q 2` right-justified by ISO 32000-2 Table 228 at x₁ − 2 − the advance, as the twin
        // at `/Q 0` whose `/Rect` starts 2 before that x (gs places it at x₀ + x₁ − the
        // advance). The advance of "Hello Hy" in Helvetica 12 is 45.345703125 (`ifpdf-content`
        // `own_text.rs`, `positions_are_the_gauge_positions`): x = 200 − 2 − 45.345703125 =
        // 152.654296875.
        case(
            "З3-w_tx_q2",
            page(&format!("{w} /FT /Tx {da} /V (Hello Hy) /Q 2"), dr, None),
        )
        .standard_as(
            "ISO 32000-2 Table 228",
            page_at(
                "/Rect [150.654296875 0 250.654296875 100]",
                &format!("{w} /FT /Tx {da} /V (Hello Hy) /Q 0"),
                dr,
                None,
            ),
        ),
        case("З3-w_ch_da", page(&format!("{w} /FT /Ch {da}"), dr, None)),
        // With `/Parent` and a found `/DA` gs writes `circular reference`; without `/V` and the
        // `/MK` colours, with the `/DA` font, the appearance is empty and by the standard is not
        // drawn, `pdf.content` (corpus — 96 pages).
        case(
            "З3-w_parent_da_self",
            page(&format!("{wp} /FT /Tx {da}"), dr, Some(parent_tx)),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З3-w_parent_da_parent",
            page(
                &format!("{wp} /FT /Tx"),
                dr,
                Some(&format!("<< /FT /Tx /T (p) /Kids [7 0 R] {da} >>")),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З3-w_parent_da_acroform",
            page(
                &format!("{wp} /FT /Tx"),
                &format!("{dr} {da}"),
                Some(parent_tx),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        // The `/DA` font is in the `/DR` of the parent, `/AcroForm` has no `/DR` (§1.6.16: along
        // the chain).
        case(
            "З3-w_parent_dr_parent",
            page(
                &format!("{wp} /FT /Tx {da}"),
                "",
                Some(&format!("<< /FT /Tx /T (p) /Kids [7 0 R] {dr} >>")),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        // Font not found: nothing to draw, a note.
        case(
            "З3-w_parent_da_nofont",
            page(&format!("{wp} /FT /Tx {da}"), "", Some(parent_tx)),
        )
        .warns("pdf.content")
        .complaint(),
        // A kid without its own `/T`, with its own `/V`, is drawn as gs draws it, after gs's
        // `circular reference` message.
        case(
            "З3-w_parent_v",
            page(&format!("{wp} /FT /Tx {da} /V (Abc)"), dr, Some(parent_tx)),
        )
        .complaint(),
        // `/DA`, `/Q` and `/Ff` (multi-line) inherited from the parent.
        case(
            "З3-w_parent_da_q_ff",
            page(
                &format!("{wp} /FT /Tx /V (Hello there, hello again)"),
                dr,
                Some(&format!(
                    "<< /FT /Tx /T (p) /Kids [7 0 R] {da} /Q 1 /Ff 4096 >>"
                )),
            ),
        )
        .complaint(),
        // The `/MK /BG` background as gs draws it.
        case(
            "З3-w_parent_mk_bg",
            page(
                &format!("{wp} /FT /Tx {da} /MK << /BG [0 0 1] >>"),
                dr,
                Some(parent_tx),
            ),
        )
        .complaint(),
        // `/V` only in the parent is the field value (Table 226), gs draws none: the twin has it as
        // its own.
        case(
            "З3-w_parent_v_parent",
            page(
                &format!("{wp} /FT /Tx {da}"),
                dr,
                Some("<< /FT /Tx /T (p) /Kids [7 0 R] /V (Abc) >>"),
            ),
        )
        .complaint()
        .standard_as(
            "ISO 32000-2 Table 226",
            page(
                &format!("/Subtype /Widget /F 4 /FT /Tx /T (p) {da} /V (Abc)"),
                dr,
                None,
            ),
        ),
        case(
            "З3-w_parent_ch",
            page(
                &format!("{wp} /FT /Ch {da}"),
                dr,
                Some("<< /FT /Ch /T (p) /Kids [7 0 R] >>"),
            ),
        )
        .warns("pdf.content")
        .complaint(),
        case(
            "З3-w_parent_noda",
            page(&format!("{wp} /FT /Tx"), dr, Some(parent_tx)),
        ),
    ]);
    // The R3 branches: `Link`.
    for (name, keys) in [
        ("link_bs_w0", "/BS << /W 0 >>"),
        ("link_border0", "/Border [0 0 0]"),
        ("link_bs_w0_border2", "/BS << /W 0 >> /Border [0 0 2]"),
        ("link_bs_w_neg", "/BS << /W -1 >>"),
        ("link_corpus", "/BS << /W 0 >> /Border [0 0 0]"),
    ] {
        v.push(case(
            format!("З3-{name}"),
            plain(&format!("/Subtype /Link {keys}")),
        ));
    }
    v.push(case("З3-link_c_empty", plain("/Subtype /Link /C []")));
    // The border of a print `Link` without `/AP` is drawn (ISO 32000-2 §12.5.4, Tables 166 and
    // 168). gs adjusts the stroke below 150 ppi and the engine strokes by Table 52 (`/SA`
    // false), so gs differs on the input and draws as the engine on the twin: the same page
    // without the annotation, the border as content after an ExtGState `/SA false`.
    //
    let twin_page = |content: &str| {
        model::build(
            "1.7",
            &[
                (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
                (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
                (
                    3,
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << \
                     /ExtGState << /S0 << /SA false >> >> >> /Contents 4 0 R >>"
                        .to_string(),
                ),
                (4, model::stream("", &format!("/S0 gs q {content} Q"))),
            ],
            "",
            &[],
        )
    };
    let border_twin = |border: &str| twin_page(&format!("0 G {border} re S"));
    for (name, annot, border) in [
        ("link", "/Subtype /Link", "1 w [] 0 d 100.5 0.5 99 99"),
        (
            "link_bs_default",
            "/Subtype /Link /BS << >>",
            "1 w [] 0 d 100.5 0.5 99 99",
        ),
        (
            "link_border2",
            "/Subtype /Link /Border [0 0 2]",
            "2 w [] 0 d 101 1 98 98",
        ),
    ] {
        v.push(
            case(format!("З3-{name}"), plain(annot)).standard_as(STROKE_SA, border_twin(border)),
        );
    }
    // The border styles of a `Link` without `/AP` where gs 10.08 draws the plain solid frame.
    // By Table 168, `/S /U` is one line of the width along the bottom of `/Rect` (catches the
    // full border); by Table 166, corner radii round the frame (quarter ellipses on the stroked
    // path). `/S /B` and `/S /I` name no shades: the solid frame, as gs draws it, noted. Each
    // twin is the drawing as page content with `/SA false`, as the rows above; each catches its
    // shape left not drawn.
    //
    v.push(
        case(
            "З3-link_bs_under",
            plain("/Subtype /Link /BS << /S /U /W 2 >> /C [1 0 0]"),
        )
        .standard_as(
            "ISO 32000-2 Table 168",
            twin_page("1 0 0 RG 2 w [] 0 d 100 1 m 200 1 l S"),
        ),
    );
    v.push(
        case("З3-link_round", plain("/Subtype /Link /Border [10 6 2]")).standard_as(
            "ISO 32000-2 Table 166",
            // `/Rect [100 0 200 100]` by the half width: x 101..199, y 1..99; the radii 10 and 6,
            // each control point (1 − κ)·radius from its corner, κ = 4(√2 − 1)/3 (a quarter
            // circle by one cubic Bézier).
            twin_page(&{
                let kappa = 4.0 * (2f64.sqrt() - 1.0) / 3.0;
                let (kx, ky) = (10.0 * (1.0 - kappa), 6.0 * (1.0 - kappa));
                let (a, b, c, d) = (199.0 - kx, 1.0 + ky, 99.0 - ky, 101.0 + kx);
                format!(
                    "0 G 2 w [] 0 d 111 1 m 189 1 l {a} 1 199 {b} 199 7 c 199 93 l 199 {c} {a} 99 \
                     189 99 c 111 99 l {d} 99 101 {c} 101 93 c 101 7 l 101 {b} {d} 1 111 1 c h S"
                )
            }),
        ),
    );
    for style in ["B", "I"] {
        v.push(
            case(
                format!("З3-link_bs_{}", style.to_lowercase()),
                plain(&format!("/Subtype /Link /BS << /S /{style} >>")),
            )
            .standard_as(STROKE_SA, border_twin("1 w [] 0 d 100.5 0.5 99 99"))
            .warns("pdf.gs_reading"),
        );
    }
    // gs draws its own appearance of a `Text` (the Note icon at the top-left corner of
    // `/Rect`) as this content; at 72 ppi it adjusts its strokes, so the twin is drawn with
    // `/SA false`, as the border of a `Link` above. The contour of a `Square /C` on whole
    // points gives the same pixels either way.
    let note_icon = "1 0 0 1 100.5 81.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g \
                     0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S \
                     3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S";
    v.push(case("З3-text", plain("/Subtype /Text")).standard_as(STROKE_SA, twin_page(note_icon)));
    v.push(case("З3-square_c", plain("/Subtype /Square /C [0 0 1]")).match_counted(STROKE_SA));
    // gs draws a `Square` with `/Path` (not a `Square` key, Table 180) and a `Line` with `/IT`
    // (an intent, Table 178) as without the key; each row catches its shape left not drawn.
    //
    v.push(
        case(
            "З3-square_path",
            plain("/Subtype /Square /C [0 0 1] /Path [[100 0] [200 100]]"),
        )
        .match_counted(STROKE_SA),
    );
    v.push(case(
        "З3-line_it",
        plain("/Subtype /Line /L [110 10 190 90] /C [0 0 1] /IT /LineArrow"),
    ));
    // A page of the version, the `/MediaBox`, the extra page keys and the content (none: no
    // `/Contents`), with the annotation `annot` as object 7, or none.
    //
    let built = |version: &str, page: &str, content: Option<&str>, annot: Option<&str>| {
        let annots = if annot.is_some() {
            " /Annots [7 0 R]"
        } else {
            ""
        };
        let contents = if content.is_some() {
            " /Contents 4 0 R"
        } else {
            ""
        };
        let mut objects = vec![
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
            (
                3,
                format!("<< /Type /Page /Parent 2 0 R {page}{contents}{annots} >>"),
            ),
        ];
        if let Some(content) = content {
            objects.push((4, model::stream("", content)));
        }
        if let Some(annot) = annot {
            objects.push((7, format!("<< /Type /Annot {annot} >>")));
        }
        model::build(version, &objects, "", &[])
    };
    // `NoRotate` (`/F` 20: Print and NoRotate) on a `/Rotate 90` page: by §12.5.3 the `Text` icon
    // keeps its orientation, turned back about the upper-left corner (100, 100) of `/Rect`:
    // `[0 1 −1 0 200 0]`; the taller page holds the turned icon. Catches the icon drawn turned
    // with the page, and the shape left not drawn.
    let sa_false = "/Resources << /ExtGState << /S0 << /SA false >> >> >>";
    v.push(
        case(
            "З3-text_norotate",
            built(
                "1.7",
                "/MediaBox [0 0 200 200] /Rotate 90 /Resources << >>",
                None,
                Some("/F 20 /Rect [100 0 200 100] /Subtype /Text"),
            ),
        )
        .standard_as(
            NO_ROTATE,
            built(
                "1.7",
                &format!("/MediaBox [0 0 200 200] /Rotate 90 {sa_false}"),
                Some(&format!("/S0 gs q 0 1 -1 0 200 0 cm {note_icon} Q")),
                None,
            ),
        ),
    );
    // `/BM /Multiply` over a yellow page: in a PDF 2.0 and in a PDF 1.7 file Table 166 paints the
    // annotation in its blend mode (the twin: the `Square`'s own drawing as content under that
    // mode, `/SA false`). Each catches its shape left not drawn and the mode left out in its
    // version.
    let yellow = "0 0 1 0 k 0 0 200 100 re f";
    let square = "/F 4 /Rect [110 10 190 90] /Subtype /Square /C [0 0 1] /BS << /W 6 >> \
                  /BM /Multiply";
    v.push(
        case(
            "З3-square_bm",
            built(
                "2.0",
                "/MediaBox [0 0 200 100] /Resources << >>",
                Some(yellow),
                Some(square),
            ),
        )
        .standard_as(
            "ISO 32000-2 Table 166",
            built(
                "2.0",
                "/MediaBox [0 0 200 100] /Resources << /ExtGState << /S0 << /SA false \
                 /BM /Multiply >> >> >>",
                Some(&format!(
                    "{yellow} /S0 gs 0 0 1 RG 6 w [] 0 d 110 10 80 80 re S"
                )),
                None,
            ),
        ),
    );
    v.push(
        case(
            "З3-square_bm17",
            built(
                "1.7",
                "/MediaBox [0 0 200 100] /Resources << >>",
                Some(yellow),
                Some(square),
            ),
        )
        .standard_as(
            "ISO 32000-2 Table 166",
            built(
                "1.7",
                "/MediaBox [0 0 200 100] /Resources << /ExtGState << /S0 << /SA false \
                 /BM /Multiply >> >> >>",
                Some(&format!(
                    "{yellow} /S0 gs 0 0 1 RG 6 w [] 0 d 110 10 80 80 re S"
                )),
                None,
            ),
        ),
    );
    // A print `Link` with an appearance stream that gs draws its own border over (a `/Border`
    // corner that is a name) or nothing of (a `/BS` that is not a dictionary, with an error: the
    // complaint flag): by §12.5.5 the appearance only. The twin: the same `Link` with `/Border [0
    // 0 0]`, which gs draws as the appearance only (`ap0`). Each catches its shape left out.
    //
    let link = |keys: &str| {
        Page {
            annot: &format!("/Subtype /Link /F 4 {keys} {R} {AP}"),
            view: LINK_VIEW,
            ..Page::default()
        }
        .pdf()
    };
    for (name, keys, complaint) in [
        ("link_ap_corner", "/Border [/a 0 2]", false),
        ("link_ap_bs", "/BS 5", true),
    ] {
        let row =
            case(format!("З3-{name}"), link(keys)).standard_as(LINK_BS, link("/Border [0 0 0]"));
        v.push(if complaint { row.complaint() } else { row });
    }
    v
}

/// After the content — a gray colour, a blue stroke, width 3, `cm` and an unclosed `q`; appearances
/// with a rotation in `/Matrix`, a state dictionary, `/CA`, `PrinterMark`.
///
fn s18_rows() -> Vec<Case> {
    const DIRTY: &str = "q 0.9 0.9 0.9 rg 0 0 200 200 re f Q 0 0 1 RG 3 w 0 0 1 rg 2 0 0 2 5 5 cm \
                         q 0 0 20 20 re f";
    const STAMP: &str = "/Subtype /Stamp /Rect [120 20 180 60] /F 4 /AP << /N 5 0 R >>";
    const WIDGET: &str = "/Subtype /Widget /FT /Btn /Rect [20 120 60 160] /F 4 /AS /On /AP << /N \
                          << /On 6 0 R /Off 7 0 R >> >>";
    const TRANSLUCENT: &str =
        "/Subtype /Stamp /Rect [120 120 180 180] /F 4 /CA 0.5 /AP << /N 8 0 R >>";
    const MARK: &str = "/Subtype /PrinterMark /Rect [150 5 190 15] /F 4 /AP << /N 9 0 R >>";
    // The model does not let such a widget pass (gs does not draw it, with a message). With `/T`
    // — the same input, which is drawn.
    let widget_t = WIDGET.replace("/FT /Btn", "/FT /Btn /T (w)");
    let source = |catalog: &str, page: &str, annots: &[&str]| {
        let list = annots
            .iter()
            .map(|annot| format!("<< /Type /Annot {annot} >>"))
            .collect::<Vec<_>>()
            .join(" ");
        model::build(
            "1.7",
            &[
                (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
                (
                    2,
                    "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
                ),
                (
                    3,
                    format!(
                        "<< /Type /Page /Parent 2 0 R {page} /Contents 4 0 R /Annots [{list}] >>"
                    ),
                ),
                (4, model::stream("", DIRTY)),
                (
                    5,
                    model::stream(
                        "/Type /XObject /Subtype /Form /BBox [10 10 60 40] /Matrix [0 1 -1 0 0 0] \
                         /Resources << >>",
                        "10 10 m 60 40 l S 30 15 5 5 re f 0 1 0 rg 20 20 20 10 re f",
                    ),
                ),
                (
                    6,
                    model::stream(
                        "/BBox [0 0 40 40] /Resources << >>",
                        "1 0 0 rg 0 0 40 40 re f 0 0 m 40 40 l S",
                    ),
                ),
                (
                    7,
                    model::stream(
                        "/BBox [0 0 40 40] /Resources << >>",
                        "0 0 1 rg 0 0 40 40 re f",
                    ),
                ),
                (
                    8,
                    model::stream(
                        "/Subtype /Form /BBox [0 0 10 10] /Resources << >>",
                        "0 0 10 10 re f",
                    ),
                ),
                (
                    9,
                    model::stream(
                        "/Subtype /Form /BBox [0 0 20 5] /Resources << >>",
                        "0 0 0 1 k 0 0 20 5 re f",
                    ),
                ),
                (10, "<< /Type /OCG /Name (Marks) >>".into()),
            ],
            "",
            &[],
        )
    };
    let hidden_state = WIDGET.replace("/AS /On", "/AS /Missing");
    let hidden_state_t = widget_t.replace("/AS /On", "/AS /Missing");
    let stamp_unprinted_oc = format!("{} /OC 10 0 R", STAMP.replace(" /F 4", ""));
    let unprinted = "/Subtype /Stamp /Rect [20 20 80 60] /AP << /N 5 0 R >>";
    let stamp_oc = format!("{STAMP} /OC 10 0 R");
    let hidden = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    let shown = "/OCProperties << /OCGs [10 0 R] /D << >> >>";
    // The unclosed `q` of the content is a gs complaint.
    //
    //
    vec![
        case(
            "S18-printable",
            source("", "", &[STAMP, WIDGET, TRANSLUCENT, MARK]),
        )
        .expect(Expect::Error),
        case(
            "S18-printable_t",
            source("", "", &[STAMP, &widget_t, TRANSLUCENT, MARK]),
        )
        .complaint(),
        case(
            "S18-printable_t_rot90_crop",
            source(
                "",
                "/Rotate 90 /CropBox [10 5 190 195]",
                &[STAMP, &widget_t, TRANSLUCENT, MARK],
            ),
        )
        .complaint(),
        case("S18-mark", source("", "", &[MARK])).complaint(),
        case(
            "S18-mark_rot90_crop",
            source("", "/Rotate 90 /CropBox [10 5 190 195]", &[MARK]),
        )
        .complaint(),
        case("S18-translucent", source("", "", &[TRANSLUCENT])).complaint(),
        case("S18-unprinted", source("", "", &[unprinted, &hidden_state])).expect(Expect::Error),
        case(
            "S18-unprinted_t",
            source("", "", &[unprinted, &hidden_state_t]),
        )
        .complaint()
        .warns("pdf.annots"),
        case("S18-layer_hidden", source(hidden, "", &[&stamp_oc]))
            .standard_as(OC, source(hidden, "", &[&stamp_unprinted_oc]))
            .complaint(),
        case("S18-layer_shown", source(shown, "", &[&stamp_oc])).complaint(),
    ]
}

/// The AM family (A3): `/Rect`, `/BBox`, `/Matrix` × `/Rotate` 90, 180, 270. The appearance is
/// asymmetric: magenta over the whole `BBox`, a light blue square in the lower left corner, a
/// yellow strip on top.
fn am_rows() -> Vec<Case> {
    let view = |bbox: [f64; 4]| {
        let [x0, y0, x1, y1] = bbox;
        let (w, h) = (x1 - x0, y1 - y0);
        format!(
            "0 1 0 0 k {x0} {y0} {w} {h} re f 1 0 0 0 k {x0} {y0} {} {} re f 0 0 1 0 k {x0} {} \
             {w} {} re f",
            w / 3.0,
            h / 3.0,
            y1 - h / 5.0,
            h / 5.0
        )
    };
    let geometries: [(&str, &str, [f64; 4], &str); 10] = [
        ("plain", "100 0 200 100", [0.0, 0.0, 100.0, 100.0], ""),
        ("scaled", "20 10 180 90", [0.0, 0.0, 50.0, 50.0], ""),
        ("reversed", "180 90 20 10", [0.0, 0.0, 50.0, 50.0], ""),
        (
            "bbox_offset",
            "30 20 130 80",
            [100.0, 200.0, 150.0, 250.0],
            "",
        ),
        (
            "rot",
            "40 10 140 90",
            [0.0, 0.0, 60.0, 40.0],
            "/Matrix [0 1 -1 0 0 0]",
        ),
        (
            "rot45",
            "50 10 150 90",
            [0.0, 0.0, 50.0, 50.0],
            "/Matrix [0.7071 0.7071 -0.7071 0.7071 0 0]",
        ),
        (
            "skew",
            "60 20 160 80",
            [0.0, 0.0, 40.0, 40.0],
            "/Matrix [1 0 0.5 1 0 0]",
        ),
        (
            "scale_shift",
            "10 10 110 90",
            [0.0, 0.0, 40.0, 80.0],
            "/Matrix [2 0 0 0.5 10 -5]",
        ),
        (
            "flip",
            "100 0 200 100",
            [0.0, 0.0, 50.0, 50.0],
            "/Matrix [-1 0 0 1 0 0]",
        ),
        (
            "fraction",
            "10.3 20.7 150.45 77.25",
            [0.5, 0.25, 33.3, 21.1],
            "/Matrix [1 0 0 1 0.125 0.375]",
        ),
    ];
    let mut v = Vec::new();
    for rotate in [90, 180, 270] {
        for (name, rect, bbox, matrix) in geometries {
            let [x0, y0, x1, y1] = bbox;
            v.push(case(
                format!("АМ-{name}-{rotate}"),
                Page {
                    annot: &format!("/Subtype /Square /F 4 /Rect [{rect}] {AP}"),
                    page: &format!("/Rotate {rotate}"),
                    view: &view(bbox),
                    bbox: Some(&format!("/BBox [{x0} {y0} {x1} {y1}]")),
                    view_dict: matrix,
                    content: Some(""),
                    ..Page::default()
                }
                .pdf(),
            ));
        }
    }
    v
}

/// The appearance group and appearance spot colourants without annotations (§1.11).
///
fn group_rows() -> Vec<Case> {
    // Two fills with `ca 0.5` overlapping: with a knockout group the second does not lie on the
    // first.
    let grouped = |group: &str| {
        Page {
            annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
            view: "/G gs 0 1 0 0 k 0 0 70 70 re f 1 0 0 0 k 30 30 70 70 re f",
            view_dict: &format!(
                "/Group << /S /Transparency {group} >> /Resources << /ExtGState << /G << /ca 0.5 \
                 >> >> >>"
            ),
            ..Page::default()
        }
        .pdf()
    };
    // An appearance from the state dictionary does not turn the compositor on (§1.9: only the `/AP
    // /N` stream).
    let state_group = Page {
        annot: &format!("/Subtype /Square /F 4 {R} /AS /On /AP << /N << /On 5 0 R >> >>"),
        view_dict: "/Group << /S /Transparency >>",
        ..Page::default()
    }
    .pdf();
    // Spot colourant `B` and `All` of the content, spot colourant `A` of the appearance: without
    // annotations there is no place for `A` in the capacity — `psdcmyk16` has no free place that `All` paints either
    // (§1.11, A50).
    let separation = |name: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 0.5 0 0] /N 1 >>]"
        )
    };
    let spot = Page {
        annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
        view: "/CS0 cs 1 scn 0 0 100 100 re f",
        view_dict: &format!(
            "/Resources << /ColorSpace << /CS0 {} >> >>",
            separation("A")
        ),
        content: Some("/CSB cs 1 scn 0 0 50 100 re f /CSAll cs 1 scn 50 0 50 100 re f"),
        resources: &format!(
            "/ColorSpace << /CSB {} /CSAll {} >>",
            separation("B"),
            separation("All")
        ),
        ..Page::default()
    }
    .pdf();
    // A view group without transparency in the resources does not turn the compositor on (§1.9;
    // measurement `z2_view.py`, `group_only`): in gs the page group `/CS /DeviceRGB` does not act,
    // the view's K stays K. By the standard the page group acts always: the row is a `KindRow` of
    // kind `page_cs` (`r11/harness.rs`).
    let group_only = Page {
        annot: &format!("/Subtype /Square /F 4 {R} {AP}"),
        page: "/Group << /S /Transparency /CS /DeviceRGB >>",
        view: "0 0 0 1 k 0 0 100 100 re f",
        view_dict: "/Group << /S /Transparency >>",
        ..Page::default()
    }
    .pdf();
    vec![
        case("АГ-group", grouped("")),
        case("АГ-group_knockout", grouped("/K true")),
        case("АГ-group_isolated", grouped("/I true")),
        case("АГ-state_group", state_group),
        case("АГ-group_only", group_only),
        case("АГ-spot", spot.clone()),
        case("АГ-spot_no_annots", spot).without_annotations(),
    ]
}

/// The 'Show' and `/Annots` rows of the model: a refusal — an error; a printable one — 'matched'
/// (the not-ready 'R11+' and repairs — `NotReady`); a non-printable one — 'matched'; 3D without
/// `Print` — by the standard with the twin `Hidden`; a null `/Annots` or one referring to an
/// undefined object — as the twin without the entry. The gs complaint — by the row column.
fn model_rows() -> Vec<Case> {
    // Absent by ISO 32000-2 §7.3.7, §7.3.10: gs draws the page as without the key but says `Page
    // drawing error occurred`, so `gsref` has no reference.
    let absent = [
        ("annots_ref_missing", "/Annots 500 0 R"),
        ("annots_null_key", "/Annots null"),
    ];
    let mut all = model::annot_cases::annots();
    all.extend(model::annot_cases::printing());
    let mut cases = Vec::new();
    // The 'Selection' rows (R2) repeat Z2 — there their expectations are explicit.
    for row in all.into_iter().filter(|row| row.table != "Отбор") {
        let name = format!("модель-{}", row.name);
        let complained = ![model::cases::CLEAN, model::cases::UNMEASURED].contains(&row.gs);
        let mut c = case(name, row.bytes.clone());
        // The page run leaves out the entry without `/Subtype` (Table 166) with a `pdf.content`
        // note and its record, the page drawn; the model's list still refuses.
        let drawn = row.name == "annots_no_subtype";
        if !drawn
            && matches!(
                row.expect,
                model::Expect::Refuse(..) | model::Expect::Limit(..)
            )
        {
            cases.push(c.expect(Expect::Error));
            continue;
        }
        let (printed, pending) = selected(&row.bytes);
        let beyond = matches!(row.expect, model::Expect::Accept(codes) if codes
            .iter()
            .any(|(_, code)| *code == "pdf.gs_limit"));
        let standard = matches!(row.expect, model::Expect::Accept(codes) if codes
            .iter()
            .any(|(_, code)| *code == "pdf.by_standard"));
        // `Highlight` turns the gs compositor on even when non-printable; in 16 bits it is not
        // ready yet.
        c = if row.name == "foo_print_invisible" {
            // Hidden by bit 1; the twin is hidden by bit 2.
            let twin = String::from_utf8_lossy(&row.bytes)
                .replace("/Subtype /Foo /F 5", "/Subtype /Foo /F 2");
            c.standard_as(INVISIBLE_FLAG, twin.into_bytes())
        } else if standard && row.name == "link_print" {
            // The twin — a `Text` with the same appearance, which gs draws alone: a replacement
            // of the same length, the xref does not shift.
            let twin = String::from_utf8_lossy(&row.bytes)
                .replace("/Subtype /Link /F 4", "/Subtype /Text /F 4");
            c.standard_as(LINK_BS, twin.into_bytes())
        } else if standard {
            // The twin — the same 3D with `Hidden`: a replacement of the same length, the xref does
            // not shift.
            let twin = String::from_utf8_lossy(&row.bytes)
                .replace("/Subtype /3D /F 0", "/Subtype /3D /F 2")
                .replace("/Subtype /3D /F 32", "/Subtype /3D /F 34");
            c.standard_as(PRINT_FLAG, twin.into_bytes())
        } else if let Some((_, entry)) = absent.iter().find(|(name, _)| *name == row.name) {
            // The twin — the entry blanked out in place: the same length, the xref does not shift.
            let at = row
                .bytes
                .windows(entry.len())
                .position(|w| w == entry.as_bytes())
                .unwrap_or_else(|| panic!("{}: no {entry}", row.name));
            let mut twin = row.bytes.clone();
            if let Some(span) = twin.get_mut(at..at + entry.len()) {
                span.fill(b' ');
            }
            c.by_twin(twin)
        } else if printed && pending {
            // The gs own drawing (the `Link` border, an appearance without `/AP`) — 'R11+'.
            c.expect(Expect::NotReady(R11_PLUS))
        } else if beyond {
            c.expect(Expect::Own)
        } else {
            c
        };
        if complained {
            c = c.complaint();
        }
        cases.push(c);
    }
    cases
}

/// By the model for the printable annotations of page 1: whether there is a printable one, whether
/// any has a not-ready 'R11+' (`pending` or an own appearance without `/AP`, except the empty R3
/// branches — there are none here: the `Link` and `Widget` model rows without `/AP` are not empty).
fn selected(pdf: &[u8]) -> (bool, bool) {
    let Ok(doc) = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    ) else {
        return (false, false);
    };
    let Some(Ok(page)) = doc.page(1) else {
        return (false, false);
    };
    let list = page
        .annotations()
        .map(|read| read.value)
        .unwrap_or_default();
    let printed: Vec<_> = list.iter().filter(|a| a.printed()).collect();
    (
        !printed.is_empty(),
        printed.iter().any(|a| {
            a.pending() != ifpdf_model::Pending::default()
                || matches!(a.appearance(), ifpdf_model::Appearance::Own)
        }),
    )
}

/// The text of an own appearance in an embedded Type 0 font whose CID is the glyph (ASCII minus
/// 31), over a CMap of one-byte and two-byte codes (`mix`), `Identity-H`, and a vertical one-byte
/// one. Catches a string split into other codes than gs splits it into, a line centred by bytes,
/// "Hy" measured side by side under a vertical font or an advance along x there.
///
fn type0_rows() -> Vec<Case> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");
    let program: String = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let cmap = |wmode: u8, space: &str, ranges: &str| {
        let info = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
        let of = |list: &str| list.split(',').count();
        model::stream(
            &format!("/Type /CMap /CMapName /Test /WMode {wmode} {info}"),
            &format!(
                "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n{info} def\n\
                 /CMapName /Test def\n/CMapType 1 def\n/WMode {wmode} def\n{} \
                 begincodespacerange\n{}\nendcodespacerange\n{} begincidrange\n{}\nendcidrange\n\
                 endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend",
                of(space),
                space.replace(',', "\n"),
                of(ranges),
                ranges.replace(',', "\n"),
            ),
        )
    };
    let page = |encoding: &str, cmap: Option<String>, annot: &str| {
        let mut objects = vec![
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] /DR 6 0 R >> >>"
                    .to_string(),
            ),
            (
                2,
                "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>".into(),
            ),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R] >>".into(),
            ),
            (4, model::stream("", "")),
            (
                5,
                format!(
                    "<< /Type /Annot /F 4 /Rect [10 10 190 90] /P 3 0 R /DR 6 0 R \
                     /DA (/F1 24 Tf 0 0 1 rg) {annot} >>"
                ),
            ),
            (6, "<< /Font << /F1 7 0 R >> >>".into()),
            (
                7,
                format!(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTestSans /Encoding {encoding} \
                     /DescendantFonts [8 0 R] >>"
                ),
            ),
            (
                8,
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTestSans /CIDSystemInfo << \
                 /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 9 0 R \
                 /DW 667 /CIDToGIDMap /Identity >>"
                    .into(),
            ),
            (
                9,
                "<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 4 /FontBBox [-544 -303 \
                 1302 980] /ItalicAngle 0 /Ascent 905 /Descent -212 /CapHeight 729 /StemV 80 \
                 /FontFile2 10 0 R >>"
                    .into(),
            ),
            (
                10,
                model::stream("/Filter /ASCIIHexDecode", &format!("{program}>")),
            ),
        ];
        objects.extend(cmap.map(|cmap| (11, cmap)));
        model::build("1.7", &objects, "", &[])
    };
    let one = "<1F> <FF> 0";
    let field = "/Subtype /Widget /FT /Tx /T (a) /V (AB) /Q 1";
    vec![
        case(
            "З3-ft_t0_mix",
            page(
                "11 0 R",
                Some(cmap(
                    0,
                    "<00> <7F>,<8000> <FFFF>",
                    "<1F> <7F> 0,<8141> <815A> 34",
                )),
                "/Subtype /FreeText /Border [0 0 0] /Contents <41424142>",
            ),
        ),
        // The characters A and B, for which the font has no codes, are of the stand-in face; gs shows
        // one code of two bytes, a CID the font has no glyph for. In the twin they stand at x = 10 +
        // (180 - 2 * 1366 / 2048 * 24) / 2 and y = 10 + (80 - h) / 2 + (h + 6) / 10, h = 1409 / 2048 *
        // 24 of the box the code "Hy" shows in the font of the field.
        case("З3-w_t0_id_q1", page("/Identity-H", None, field)).standard_as(
            "ISO 32000-2 7.9.2.2",
            Page {
                annot: "/Subtype /Text /F 2 /Rect [0 0 1 1]",
                content: Some("BT /F2 24 Tf 0 0 1 rg 83.992 43.995 Td (AB) Tj ET"),
                resources: "/Font << /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
                ..Page::default()
            }
            .pdf(),
        ),
        case(
            "З3-w_t0_down_q1",
            page("11 0 R", Some(cmap(1, "<00> <FF>", one)), field),
        ),
    ]
}

/// The text of a field without `/AP` by the standard where gs reads the key otherwise. The twin of
/// each is the picture the standard describes, drawn by gs; the second row of each input is the gs
/// mode against gs. Catches a rule that is not off there and a record missing from
/// `GS_MODE_RECORDS`.
fn field_rows() -> Vec<Case> {
    let field = |keys: &str| {
        Page {
            annot: &format!(
                "/Subtype /Widget /FT /Tx /T (a) /F 4 /DA (/H 24 Tf 0 0 1 rg) /DR << /Font << /H << \
                 /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >> \
                 >> {keys}"
            ),
            ..Page::default()
        }
        .pdf()
    };
    // The code 92 of PDFDocEncoding is the trademark sign, 99 in WinAnsiEncoding.
    let unmarked = field(&format!("{R} /V <92>"));
    // Five cells of 20, the letters in the second and the third, H of 1479 and y of 1024 units of
    // 2048; y as in `type0_rows`.
    let comb = field(&format!("{R} /V (Hy) /Ff 16777216 /MaxLen 5 /Q 1"));
    let cells = Page {
        annot: "/Subtype /Text /F 2 /Rect [0 0 1 1]",
        content: Some(
            "1 0 0 0 k 0 0 100 100 re f BT /F2 24 Tf 0 0 1 rg 1 0 0 1 121.334 41.975 Tm (H) Tj \
             1 0 0 1 144 41.975 Tm (y) Tj ET",
        ),
        resources: "/Font << /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        ..Page::default()
    }
    .pdf();
    // The upright text of a field 80 by 40 in a stream that `/Matrix` turns clockwise.
    let place = "/Rect [110 10 150 90]";
    let turned = field(&format!("{place} /V (Hy) /MK << /R 270 >>"));
    let stream = Page {
        annot: &format!("/Subtype /Square /F 4 {place} {AP}"),
        bbox: Some("/BBox [0 0 80 40]"),
        view: "BT /F2 24 Tf 0 0 1 rg 2 11.975 Td (Hy) Tj ET",
        view_dict: "/Matrix [0 -1 1 0 0 0] /Resources << /Font << /F2 << /Type /Font /Subtype \
                    /Type1 /BaseFont /Helvetica >> >> >>",
        ..Page::default()
    }
    .pdf();
    // Their rows by the standard are `…link_ap_c_empty` above and `…foo_print_invisible` of the
    // model's table.
    let [link, hidden] = ["/Subtype /Link /F 4 /C []", "/Subtype /Foo /F 5"].map(|keys| {
        Page {
            annot: &format!("{keys} {R} {AP}"),
            ..Page::default()
        }
        .pdf()
    });
    vec![
        case("S460-unmarked", unmarked.clone())
            .standard_as("ISO 32000-2 7.9.2.2", field(&format!("{R} /V <99>"))),
        case("S460-unmarked_gs", unmarked).expect(Expect::StandardRec("own_unmarked")),
        case("S460-comb", comb.clone()).standard_as("ISO 32000-2 Table 231", cells),
        case("S460-comb_gs", comb).expect(Expect::StandardRec("own_comb")),
        case("S460-turned", turned.clone()).standard_as("ISO 32000-2 Table 192", stream),
        case("S460-turned_gs", turned).expect(Expect::StandardRec("own_mk_r")),
        case("S460-link_gs", link).expect(Expect::StandardRec("link_c_empty")),
        case("S460-invisible_gs", hidden).expect(Expect::StandardRec("invisible")),
    ]
}

fn all() -> Vec<Case> {
    let mut cases = model_rows();
    cases.extend(z2_rows());
    cases.extend(z2_view_rows());
    cases.extend(z3_rows());
    cases.extend(s18_rows());
    cases.extend(am_rows());
    cases.extend(group_rows());
    cases.extend(type0_rows());
    cases.extend(field_rows());
    cases
}

/// The annotation appearance is not counted in the form nesting level: in gs an appearance
/// with a chain of 511 forms is drawn, with 512 — `Unrecoverable error` (`z2_forms.py`), like
/// a chain of 511 and 512 forms in the page content.
///
#[test]
fn view_form_levels() {
    let limit = |n| {
        let (_, codes) = harness::render_codes(&nested_view(n), false).expect("render");
        codes.contains(&"pdf.gs_limit")
    };
    assert!(!limit(511), "appearance + 511 forms — within the gs limit");
    assert!(limit(512), "appearance + 512 forms — the gs limit");
}

/// 'Matched' with the declared `pdf.by_standard` (`Case::match_counted`): exactly one declared —
/// yes; declared but not issued — an error; another or an extra one — an error; without a
/// declaration — none.
#[test]
fn match_counted_needs_exactly_declared_warning() {
    let stroke = format!("by the standard (ISO 32000-2: {STROKE_SA}, …): 1 stroke");
    let other = "аннотация: Link с /BS — рамка по стандарту".to_string();
    let check = harness::standard_warnings;
    assert!(check(Some(STROKE_SA), std::slice::from_ref(&stroke)).is_ok());
    assert!(check(Some(STROKE_SA), &[]).is_err(), "declared, not issued");
    assert!(
        check(Some(STROKE_SA), std::slice::from_ref(&other)).is_err(),
        "other"
    );
    assert!(
        check(Some(STROKE_SA), &[stroke.clone(), other]).is_err(),
        "extra"
    );
    assert!(check(None, &[]).is_ok());
    assert!(check(None, &[stroke]).is_err(), "without a declaration");
}

/// A `Square` with NoRotate, `/Rect [5 5 25 15]`, on a 40 × 40 page with `/Rotate 90` keeps
/// its orientation: its 20 × 10 blue bar stays wider than tall, and its upper-left pixel is
/// where the upper-left corner of `/Rect`, (5, 15) of default user space, lands on the turned
/// page: x = 15, y = 5 at 72 ppi. One note.
#[test]
fn no_rotate_keeps_orientation() {
    let pdf = model::build(
        "1.7",
        &[
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Rotate 90 /Resources << >> \
                 /Contents 4 0 R /Annots [<< /Type /Annot /Subtype /Square /F 20 \
                 /Rect [5 5 25 15] /AP << /N 5 0 R >> >>] >>"
                    .to_string(),
            ),
            (4, model::stream("", "")),
            (
                5,
                model::stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 20 10] /Resources << /Font << /F \
                     << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
                    "0 0 1 rg 0 0 20 10 re f 1 g BT /F 6 Tf 2 2 Td (Up) Tj ET",
                ),
            ),
        ],
        "",
        &[],
    );
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf),
        &ifpdf_model::Limits::default(),
    )
    .expect("a document");
    let page = doc.page(1).expect("page 1").expect("page");
    let rendered =
        ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).expect("drawn");
    let plates = &rendered.plates;
    // The bar's box: the pixels with ink on the first plate (cyan of the blue bar).
    let ifpdf_render::Samples::U8(cyan) = &plates.planes[0].samples else {
        panic!("8-bit plates")
    };
    let inked: Vec<(u32, u32)> = (0..plates.height)
        .flat_map(|y| (0..plates.width).map(move |x| (x, y)))
        .filter(|(x, y)| cyan[(y * plates.width + x) as usize] > 0)
        .collect();
    let left = inked.iter().map(|p| p.0).min().expect("a bar");
    let right = inked.iter().map(|p| p.0).max().expect("a bar");
    let top = inked.iter().map(|p| p.1).min().expect("a bar");
    let bottom = inked.iter().map(|p| p.1).max().expect("a bar");
    assert!(right - left > bottom - top, "{left} {top} {right} {bottom}");
    assert_eq!((left, top), (15, 5));
    let notes: Vec<_> = rendered
        .warnings
        .iter()
        .filter(|warning| warning.code == "pdf.by_standard")
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].text.contains(NO_ROTATE), "{notes:?}");
}

/// An own appearance of a subtype for which Table 166 requires `/AP` is noted `pdf.gs_repair`
/// in a PDF 2.0 file (broken input, drawn as gs draws it) and `pdf.gs_reading` in a PDF 1.7
/// file (the reader's look). Catches the 2.0 note left a reading.
#[test]
fn own_appearance_note_by_version() {
    for (version, code) in [("2.0", "pdf.gs_repair"), ("1.7", "pdf.gs_reading")] {
        let pdf = model::build(
            version,
            &[
                (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
                (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
                (
                    3,
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Resources << >> \
                     /Annots [<< /Type /Annot /Subtype /Square /F 4 /Rect [5 5 25 15] \
                     /C [0 0 1] >>] >>"
                        .to_string(),
                ),
            ],
            "",
            &[],
        );
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(pdf),
            &ifpdf_model::Limits::default(),
        )
        .expect("a document");
        let page = doc.page(1).expect("page 1").expect("page");
        let rendered =
            ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).expect("drawn");
        let codes: Vec<&str> = (rendered.warnings.iter())
            .chain(&rendered.repairs)
            .filter(|warning| warning.text == ifpdf_model::ANNOT_OWN_SQUARE)
            .map(|warning| warning.code)
            .collect();
        assert_eq!(codes, [code], "PDF {version}");
    }
}

/// The transparency of an appearance composes the page also where the resources do not show it, and
/// `/BM` of the annotation blends below PDF 2.0. Every picture is that of the same form painted by
/// the page content, and not the opaque one. Catches a place that does not make the page compose,
/// the reason lost below the annotation, and `/BM` left to PDF 2.0.
///
#[test]
fn transparency_of_an_appearance_composes_the_page() {
    const GROUND: &str = "1 0 0 0 k 0 0 200 100 re f";
    const TWICE: &str = "0 1 0 0 k 10 10 60 60 re f 0 0 1 0 k 30 30 60 60 re f";
    // Overprinting shows the backdrop a group starts from.
    let over = format!("/O gs {TWICE}");
    let states = |more: &str| {
        format!(
            "/Resources << /ExtGState << /O << /OP true /op true /OPM 1 >> {more} >> \
             /XObject << /F 6 0 R /H 7 0 R /I 8 0 R >> >>"
        )
    };
    // Without an `/XObject`: the walk reads the resources of a stream `/AP /N`, and the mask of
    // `/I` there would compose the page without the group.
    let overprint = "/Resources << /ExtGState << /O << /OP true /op true /OPM 1 >> >> >>";
    let form = |more: &str| format!("/Type /XObject /Subtype /Form {BBOX} {more}");
    let image = "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /Filter /ASCIIHexDecode";
    let isolated = "/Group << /S /Transparency /I true >>";
    let objects = vec![
        (6, model::stream(&form(&states("")), "/H Do")),
        (
            7,
            model::stream(&form(&format!("{} {isolated}", states(""))), &over),
        ),
        (
            8,
            model::stream(
                &format!("{image} /ColorSpace /DeviceCMYK /SMask 9 0 R"),
                "00FF000000FF0000>",
            ),
        ),
        (
            9,
            model::stream(&format!("{image} /ColorSpace /DeviceGray"), "40C0>"),
        ),
        (
            12,
            model::stream(
                &form("/Group << /S /Transparency /CS /DeviceGray >>"),
                "0.4 g 0 0 100 100 re f",
            ),
        ),
    ];
    let render = |page: Page<'_>, opaque: bool| {
        let doc = common::open(&page.pdf());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = ifpdf_render::Options::new(72);
        options.keys.force.opaque = opaque;
        ifpdf_render::render(&doc, &page, &options)
            .expect("drawn")
            .plates
    };
    let stream = format!("/Subtype /Square /F 4 {R} {AP}");
    let state = format!("/Subtype /Square /F 4 {R} /AS /On /AP << /N << /On 5 0 R >> >>");
    let blended = format!("{stream} /BM /Multiply");
    let hidden = format!("/Subtype /Square /F 2 {R}");
    let mask = "/G << /SMask << /Type /Mask /S /Luminosity /G 12 0 R >> >>";
    for (name, annot, view_dict, view, called) in [
        (
            "own group /I",
            &stream,
            format!("{overprint} {isolated}"),
            over.as_str(),
            None,
        ),
        (
            "own group /K",
            &stream,
            format!("{overprint} /Group << /S /Transparency /K true >>"),
            &over,
            None,
        ),
        (
            "/ca",
            &state,
            states("/G << /ca 0.5 >>"),
            "/G gs 0 1 0 0 k 9 9 50 50 re f",
            None,
        ),
        (
            "/SMask",
            &state,
            states(mask),
            "/G gs 0 1 0 0 k 9 9 50 50 re f",
            None,
        ),
        (
            "an image",
            &state,
            states(""),
            "q 80 0 0 80 10 10 cm /I Do Q",
            None,
        ),
        ("a group in a form", &state, states(""), "/F Do", None),
        (
            "/BM in 1.7",
            &blended,
            String::new(),
            TWICE,
            Some("/Group << /S /Transparency >>"),
        ),
    ] {
        let page = |annot, view_dict, content, resources| Page {
            annot,
            view_dict,
            view,
            content: Some(content),
            resources,
            objects: objects.clone(),
            ..Page::default()
        };
        let drawn = render(page(annot, &view_dict, GROUND, ""), false);
        let content = format!(
            "{GROUND} q 1 0 0 1 100 0 cm {} /X Do Q",
            called.map_or("", |_| "/M gs")
        );
        let twin = render(
            page(
                &hidden,
                called.unwrap_or(&view_dict),
                &content,
                "/XObject << /X 5 0 R >> /ExtGState << /M << /BM /Multiply >> >>",
            ),
            false,
        );
        assert!(drawn == twin, "{name}: the form of the page content");
        let opaque = render(page(annot, &view_dict, GROUND, ""), true);
        assert!(drawn != opaque, "{name}: opaque");
    }
}

/// With `Options::viewer_appearances` off the render leaves out the appearances a reader draws by
/// its own means, as a gs raster draft draws none, with no record and no `render.unmodelled` note:
/// a `Text` and a `Link` with `/BS /S /U` without `/AP` (an own view of no drawing), a `Link` with
/// `/AP` and a `/Border` corner that is a string (the border over the appearance). Catches the
/// `annotation_appearance` record of the run left.
///
#[test]
fn viewer_appearances_off_records_nothing() {
    let pdf = model::build(
        "1.7",
        &[
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 60] /Resources << >> \
                 /Contents 4 0 R /Annots [\
                 << /Type /Annot /Subtype /Text /F 4 /Rect [5 5 25 25] /Contents (t) >> \
                 << /Type /Annot /Subtype /Link /F 4 /Rect [30 5 55 25] /BS << /S /U /W 2 >> >> \
                 << /Type /Annot /Subtype /Link /F 4 /Rect [5 30 25 55] /Border [(x) 0 1] \
                 /AP << /N 5 0 R >> >>] >>"
                    .to_string(),
            ),
            (4, model::stream("", "")),
            (
                5,
                model::stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
                    "0 0 1 rg 0 0 20 20 re f",
                ),
            ),
        ],
        "",
        &[],
    );
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = ifpdf_render::Options::new(72);
    options.viewer_appearances = false;
    let rendered = ifpdf_render::render(&doc, &page, &options).expect("drawn");
    assert!(
        rendered.omitted.list.is_empty()
            && !(rendered.warnings.iter()).any(|w| w.code == "render.unmodelled"),
        "{:?} {:?}",
        rendered.omitted.list,
        rendered.warnings
    );
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
}
