//! A form without its own `/Resources` takes the page dictionary, wherever it is called from (ISO
//! 32000-2 §7.8.3; decision 2026-12-05). With the gs rule (`Interpreter::set_form_resources_gs`)
//! it is the dictionary of the calling stream, the Ts6 count (`Outcome::form_resources_differs`)
//! is 0.
//!
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Lookup, Operator, Options, Outcome, Sink};
use ifpdf_model::Category;

const FILL: &[u8] = b"/CS0 cs 1 scn 0 0 10 10 re f";

fn space(name: &str) -> String {
    String::from_utf8(sep(name, "0 0 0 1")).expect("ASCII")
}

/// `run` and `inks` (repeat skipping) of the first page; `gs_rule` is the gs rule Ts6.
fn both(page: &Page, gs_rule: bool) -> (Outcome, Outcome) {
    let bytes = page.bytes();
    let doc = open(&bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let run = interpreter
        .run(&page, &mut ifpdf_content::NoSink)
        .expect("run");
    let inks = interpreter.inks(&page).expect("inks");
    assert_eq!(run.inks, inks.inks, "inks = run");
    assert_eq!(
        run.form_resources_differs, inks.form_resources_differs,
        "the Ts6 count with skipping of repeats = without skipping"
    );
    (run, inks)
}

/// The colourants, the Ts6 count and the note feature (code, substring) by the standard and with
/// the gs rule.
fn expect(page: &Page, standard: (&[&str], u64, (&str, &str)), gs: (&[&str], (&str, &str))) {
    let (run, _) = both(page, false);
    assert_eq!(spots(&run), standard.0, "colourants by the standard");
    assert_eq!(
        run.form_resources_differs, standard.1,
        "the Ts6 count by the standard"
    );
    assert!(
        has(&run, standard.2.0, standard.2.1),
        "by the standard there is no {:?}: {:?}",
        standard.2,
        run.warnings
    );
    let (run, _) = both(page, true);
    assert_eq!(spots(&run), gs.0, "colourants with the gs rule");
    assert_eq!(
        run.form_resources_differs, 0,
        "the Ts6 count with the gs rule"
    );
    assert!(
        has(&run, gs.1.0, gs.1.1),
        "with the gs rule there is no {:?}: {:?}",
        gs.1,
        run.warnings
    );
}

const PAGE_NOTE: (&str, &str) = (
    "pdf.content",
    "stream without /Resources takes the page resources",
);
const CALLER_NOTE: (&str, &str) = ("pdf.gs_repair", "resources of the calling stream");
const FOUND_BELOW: (&str, &str) = ("pdf.gs_repair", "taken from the calling stream");

/// Scene 10: the page and F1 with its own `/Resources` have one `/CS0` with different colourants;
/// F2 without `/Resources` from F1: the page, count 1; with the gs rule: F1.
#[test]
fn scene_10_takes_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R>>>>",
                    space("FormSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["FormSpot"], CALLER_NOTE),
    );
}

/// F1 and F2 without `/Resources`: the page in both modes, no count.
#[test]
fn both_without_resources_take_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R /F2 11 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(10, &form(b"/F2 Do", None, b""))
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 0, PAGE_NOTE),
        (&["PageSpot"], PAGE_NOTE),
    );
}

/// The name is only in F1: the finding is at F1 (Gp), no count.
#[test]
fn name_only_at_caller_is_found_there() {
    let page = Page::new(b"/F1 Do", b"<</XObject <</F1 10 0 R>>>>")
        .obj(
            10,
            &form(
                b"/F2 Do",
                Some(
                    format!(
                        "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R>>>>",
                        space("FormSpot")
                    )
                    .as_bytes(),
                ),
                b"",
            ),
        )
        .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["FormSpot"], 0, FOUND_BELOW),
        (&["FormSpot"], CALLER_NOTE),
    );
}

/// The name is only in the page: the page, note A, no count; with the gs rule Gp (the lookup went
/// below F1).
#[test]
fn name_only_at_page_is_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(b"/F2 Do", Some(b"<</XObject <</F2 11 0 R>>>>"), b""),
    )
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 0, PAGE_NOTE),
        (&["PageSpot"], FOUND_BELOW),
    );
}

/// F0 (its own value) → F1 (its own, without the name) → F2: the page; with the gs rule F0, count
/// 1.
#[test]
fn caller_below_the_nearest_is_not_taken() {
    let page = Page::new(
        b"/F0 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F0 9 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        9,
        &form(
            b"/F1 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
                    space("ZeroSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(
        10,
        &form(b"/F2 Do", Some(b"<</XObject <</F2 11 0 R>>>>"), b""),
    )
    .obj(11, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["ZeroSpot"], FOUND_BELOW),
    );
}

/// The chain F1 (own) → F2 → F3 without `/Resources`: the page. `/F3` in F2 is only in F1 (the
/// finding is at the caller in both modes, no count); `/CS0` in F3: count 1.
#[test]
fn chain_of_forms_without_resources_takes_the_page() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R /F3 12 0 R>>>>",
                    space("FormSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(11, &form(b"/F3 Do", None, b""))
    .obj(12, &form(FILL, None, b""));
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["FormSpot"], CALLER_NOTE),
    );
}

/// A page with `/CS0` PageSpot and F1 (object 10) with its own `/Resources`: `/CS0` FormSpot, F2
/// (11) and F3 (12); F2 without `/Resources` calls F3 with its own `/Resources` without `/CS0`
/// (`f3`), F3 calls F4 (13) without `/Resources`, which paints with `/CS0` (`f4`).
fn own_under_bare(f3: (&[u8], &[u8]), f4: &[u8]) -> Page {
    Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R /F3 12 0 R>>>>",
                    space("FormSpot")
                )
                .as_bytes(),
            ),
            b"",
        ),
    )
    .obj(11, &form(b"/F3 Do", None, b""))
    .obj(12, &form(f3.0, Some(f3.1), b""))
    .obj(13, &form(f4, None, b""))
}

/// F1 (own) → F2 (without) → F3 (own, without `/CS0`) → F4 (without), `/CS0` in F4. By the
/// standard the page; the gs chain goes past F3 by the gs contexts of the callers (F2 is the
/// dictionary of F1): FormSpot, count 1.
#[test]
fn gs_chain_follows_the_callers_gs_context() {
    let page = own_under_bare((b"/F4 Do", b"<</XObject <</F4 13 0 R>>>>"), FILL);
    expect(
        &page,
        (&["PageSpot"], 1, PAGE_NOTE),
        (&["FormSpot"], FOUND_BELOW),
    );
}

/// The same chain, `/CS0` is painted by F3 itself with its own `/Resources` over F2 without them:
/// by the standard F2 is the page, with the gs rule F1; count 1.
#[test]
fn own_resources_above_a_bare_form_are_probed() {
    let page = own_under_bare((FILL, b"<<>>"), b"");
    expect(
        &page,
        (&["PageSpot"], 1, FOUND_BELOW),
        (&["FormSpot"], FOUND_BELOW),
    );
}

/// The `/CS0` of F1 is a reference to a missing object, F2 without `/Resources` paints with
/// `/CS0`. The gs chain stops at F1's dangling `/CS0` where the standard finds the page's:
/// PageSpot, count 1; with the gs rule the run reads no `/CS0` (the K4 note) and no error either.
///
#[test]
fn broken_caller_dictionary_is_a_count_not_an_error() {
    let page = Page::new(
        b"/F1 Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(b"<</ColorSpace <</CS0 99 0 R>> /XObject <</F2 11 0 R>>>>"),
            b"",
        ),
    )
    .obj(11, &form(FILL, None, b""));
    let (run, _) = both(&page, false);
    assert_eq!(spots(&run), ["PageSpot"], "colourants by the standard");
    assert_eq!(
        run.form_resources_differs, 1,
        "the Ts6 count by the standard"
    );
    let (run, _) = both(&page, true);
    assert!(
        spots(&run).is_empty(),
        "with the gs rule: {:?}",
        spots(&run)
    );
    assert!(
        has(
            &run,
            "pdf.gs_repair",
            "cs: resource /ColorSpace /CS0 not found"
        ),
        "with the gs rule: {:?}",
        run.repairs
    );
}

/// Repeat skipping: F2 from F1 and from F1′ with different `/CS0`: the count and the `inks`
/// colourants are the same as in `run` (`both` checks): the repeat key carries the gs context of
/// the caller.
#[test]
fn repeats_keep_the_count() {
    let caller = |spot: &str| {
        form(
            b"/F2 Do",
            Some(
                format!(
                    "<</ColorSpace <</CS0 {}>> /XObject <</F2 11 0 R>>>>",
                    space(spot)
                )
                .as_bytes(),
            ),
            b"",
        )
    };
    let page = Page::new(
        b"/F1 Do /F1b Do",
        format!(
            "<</ColorSpace <</CS0 {}>> /XObject <</F1 10 0 R /F1b 13 0 R>>>>",
            space("PageSpot")
        )
        .as_bytes(),
    )
    .obj(10, &caller("FormSpot"))
    .obj(13, &caller("OtherSpot"))
    .obj(11, &form(FILL, None, b""));
    let (run, inks) = both(&page, false);
    assert_eq!(spots(&run), ["PageSpot"]);
    assert_eq!(run.form_resources_differs, 2);
    assert_eq!(inks.form_resources_differs, 2);
    let (run, _) = both(&page, true);
    assert_eq!(spots(&run), ["FormSpot", "OtherSpot"]);
}

/// A lookup event: the category, the name, for a finding the holder of the value and the holder of
/// the resources dictionary, the finding frame.
type Seen = (Category, String, Found, usize);

/// A finding: the holder of the value and the holder of the resources dictionary.
type Found = Option<(u32, Option<u32>)>;

/// A category case: the category name, the name, the content of F2, the page and caller values.
type CategoryCase = (&'static str, &'static str, &'static [u8], Vec<u8>, Vec<u8>);

#[derive(Default)]
struct Lookups {
    seen: Vec<Seen>,
    operators: usize,
}

impl Sink for Lookups {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, _: &Operator<'_>) -> Flow {
        self.operators += 1;
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.seen.push((
            lookup.category,
            String::from_utf8_lossy(lookup.name).into_owned(),
            lookup.found.map(|(value, resources)| {
                (value.holder().num, resources.holder().map(|id| id.num))
            }),
            lookup.frame,
        ));
    }
}

/// The lookup events and the outcome of the run of the first page; `gs_rule` is the gs rule Ts6,
/// `gs_mode` is the gs mode of `/Default*`.
fn lookups(bytes: &[u8], gs_rule: bool, gs_mode: bool) -> (Lookups, Outcome) {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Lookups::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    assert!(sink.operators > 0, "the operators are executed");
    (sink, outcome)
}

/// The lookup events of the name `name`.
fn found(seen: &[Seen], name: &str) -> Vec<(Found, usize)> {
    seen.iter()
        .filter(|(_, n, _, _)| n == name)
        .map(|(_, _, found, frame)| (*found, *frame))
        .collect()
}

/// The page is object 3, the page value is object 20, the caller value is 21: by the standard one
/// event `name` with the finding at the page, count 1; with the gs rule at the caller `caller`,
/// count 0. The frame in both modes is `frame`, the frame of F2 (the step of its own resources is
/// the top frame). The probe has no event of its own.
fn page_vs_caller(bytes: &[u8], name: &str, caller: u32, frame: usize) {
    let (sink, outcome) = lookups(bytes, false, false);
    assert_eq!(
        found(&sink.seen, name),
        [(Some((20, Some(3))), frame)],
        "by the standard: {:?}",
        sink.seen
    );
    assert_eq!(
        outcome.form_resources_differs, 1,
        "the Ts6 count by the standard"
    );
    let (sink, outcome) = lookups(bytes, true, false);
    assert_eq!(
        found(&sink.seen, name),
        [(Some((21, Some(caller))), frame)],
        "with the gs rule: {:?}",
        sink.seen
    );
    assert_eq!(
        outcome.form_resources_differs, 0,
        "the Ts6 count with the gs rule"
    );
}

/// The resource categories: the page and F1 (object 10, own `/Resources`) have one name with
/// different values (20 and 21); F2 without `/Resources` from F1: the page by the standard, F1 with
/// the gs rule.
#[test]
fn every_category_takes_the_page() {
    let shading = |c: u8| {
        format!(
            "<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 10 0] /Function \
             <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [{c}] /N 1>>>>"
        )
    };
    let cases: Vec<CategoryCase> = vec![
        (
            "ColorSpace",
            "N0",
            b"/N0 cs 1 scn 0 0 1 1 re f",
            sep("PageSpot", "0 0 0 1"),
            sep("FormSpot", "0 0 0 1"),
        ),
        (
            "ExtGState",
            "N0",
            b"/N0 gs 0 0 1 1 re f",
            b"<</Type /ExtGState /LW 2>>".to_vec(),
            b"<</Type /ExtGState /LW 3>>".to_vec(),
        ),
        (
            "Font",
            "N0",
            b"BT /N0 12 Tf ET",
            b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>".to_vec(),
            b"<</Type /Font /Subtype /Type1 /BaseFont /Courier>>".to_vec(),
        ),
        (
            "XObject",
            "N0",
            b"/N0 Do",
            form(b"", Some(b"<<>>"), b""),
            form(b"0 g", Some(b"<<>>"), b""),
        ),
        (
            "Pattern",
            "N0",
            b"/Pattern cs /N0 scn 0 0 1 1 re f",
            format!("<</PatternType 2 /Shading {}>>", shading(1)).into_bytes(),
            format!("<</PatternType 2 /Shading {}>>", shading(0)).into_bytes(),
        ),
        (
            "Shading",
            "N0",
            b"/N0 sh",
            shading(1).into_bytes(),
            shading(0).into_bytes(),
        ),
    ];
    for (category, name, body, page_value, caller_value) in cases {
        let (page_res, caller_res) = match category {
            "XObject" => (
                format!("<</XObject <</{name} 20 0 R /F1 10 0 R>>>>"),
                format!("<</XObject <</{name} 21 0 R /F2 11 0 R>>>>"),
            ),
            _ => (
                format!("<</{category} <</{name} 20 0 R>> /XObject <</F1 10 0 R>>>>"),
                format!("<</{category} <</{name} 21 0 R>> /XObject <</F2 11 0 R>>>>"),
            ),
        };
        let bytes = Page::new(b"/F1 Do", page_res.as_bytes())
            .obj(10, &form(b"/F2 Do", Some(caller_res.as_bytes()), b""))
            .obj(11, &form(body, None, b""))
            .obj(20, &page_value)
            .obj(21, &caller_value)
            .bytes();
        eprintln!("category {category}");
        page_vs_caller(&bytes, name, 10, 2);
    }
}

/// The caller's resources with its own `/CS0` (object 21) and `/F2`, the page `/CS0` is 20.
const CALLER_RES: &[u8] = b"<</ColorSpace <</CS0 21 0 R>> /XObject <</F2 11 0 R>>>>";

/// Callers with their own resources: a pattern cell, a Type 3 glyph, an annotation appearance, a
/// soft mask group (object 30): F2 without `/Resources` takes the page; with the gs rule their
/// dictionary.
#[test]
fn every_caller_with_resources_gives_the_page() {
    let caller_res = String::from_utf8(CALLER_RES.to_vec()).expect("ASCII");
    let base = |content: &[u8], extra: &str| {
        Page::new(
            content,
            format!("<</ColorSpace <</CS0 20 0 R>>{extra}>>").as_bytes(),
        )
        .obj(11, &form(b"/CS0 cs 1 scn 0 0 1 1 re f", None, b""))
        .obj(20, &sep("PageSpot", "0 0 0 1"))
        .obj(21, &sep("FormSpot", "0 0 0 1"))
    };
    let cell = base(
        b"/Pattern cs /P1 scn 0 0 10 10 re f",
        " /Pattern <</P1 30 0 R>>",
    )
    .obj(
        30,
        &stream(
            format!(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                 /YStep 10 /Resources {caller_res}"
            )
            .as_bytes(),
            b"/F2 Do",
        ),
    );
    let glyph = base(b"BT /T3 1 Tf (A) Tj ET", " /Font <</T3 30 0 R>>")
        .obj(
            30,
            format!(
                "<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix \
                 [0.1 0 0 0.1 0 0] /CharProcs <</g 31 0 R>> /Encoding <</Type /Encoding \
                 /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [10] \
                 /Resources {caller_res}>>"
            )
            .as_bytes(),
        )
        .obj(31, &stream(b"", b"10 0 d0 /F2 Do"));
    let annotation = base(b"0 g", "")
        .page_extra(b" /Annots [30 0 R]")
        .obj(
            30,
            b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP <</N 31 0 R>>>>",
        )
        .obj(31, &form(b"/F2 Do", Some(CALLER_RES), b""));
    let mask = base(
        b"/GS1 gs 0 0 10 10 re f",
        " /ExtGState <</GS1 <</Type /ExtGState /SMask <</Type /Mask /S /Luminosity \
         /G 30 0 R>>>>>>",
    )
    .obj(
        30,
        &form(
            b"/F2 Do",
            Some(CALLER_RES),
            b" /Group <</S /Transparency /CS /DeviceGray>>",
        ),
    );
    // The frame of F2: for an annotation appearance, under the annotation frame and the appearance
    // frame.
    for (what, page, holder, frame) in [
        ("pattern cell", cell, 30, 2),
        ("Type 3 glyph", glyph, 30, 2),
        ("annotation appearance", annotation, 31, 3),
        ("группа мягкой маски", mask, 30, 2),
    ] {
        eprintln!("caller: {what}");
        page_vs_caller(&page.bytes(), "CS0", holder, frame);
    }
}

/// `/Default*` (T3): F1 with `/DefaultRGB` X (object 21), the page with Y (20); in F2 without
/// `/Resources` by the standard Y (the page dictionary) and `default_gs_differs` > 0, the Ts6 count
/// 0 (the difference is the old `/Default*` count); with `gs_mode` X.
#[test]
fn default_space_follows_the_page_and_gs_mode() {
    let bytes = Page::new(
        b"/F1 Do",
        b"<</ColorSpace <</DefaultRGB 20 0 R>> /XObject <</F1 10 0 R>>>>",
    )
    .obj(
        10,
        &form(
            b"/F2 Do",
            Some(b"<</ColorSpace <</DefaultRGB 21 0 R>> /XObject <</F2 11 0 R>>>>"),
            b"",
        ),
    )
    .obj(11, &form(b"1 0 0 rg 0 0 1 1 re f", None, b""))
    .obj(20, b"[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]")
    .obj(
        21,
        b"[/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [2 2 2]>>]",
    )
    .bytes();
    // The `/DefaultRGB` events in the frame of F2 (2): at the entry into the frames of the page and
    // F1 their own.
    let in_f2 = |sink: &Lookups| {
        found(&sink.seen, "DefaultRGB")
            .into_iter()
            .filter(|(_, frame)| *frame == 2)
            .map(|(found, _)| found)
            .collect::<Vec<_>>()
    };
    let (sink, outcome) = lookups(&bytes, false, false);
    let rgb = in_f2(&sink);
    assert!(
        !rgb.is_empty() && rgb.iter().all(|found| *found == Some((20, Some(3)))),
        "by the standard — Y of the page: {:?}",
        sink.seen
    );
    assert!(outcome.default_gs_differs > 0, "`/Default*` discrepancy");
    assert_eq!(outcome.form_resources_differs, 0, "the Ts6 count is 0 (T3)");
    let (sink, outcome) = lookups(&bytes, false, true);
    // The gs chain is the last lookup in the frame of F2: X at F1.
    assert_eq!(
        in_f2(&sink).last(),
        Some(&Some((21, Some(10)))),
        "with gs_mode — X of F1: {:?}",
        sink.seen
    );
    assert_eq!(outcome.default_gs_differs, 0, "gs mode");
}

// Null and missing resource entries ----

/// The K4 note of `/N0 Do` when the search ends without a find.
const N0_K4: (&str, &str) = ("pdf.gs_repair", "Do: resource /XObject /N0 not found");

/// `/N0`, a form painting with the page's `PageSpot`: its colourant tells whether `/N0` was found.
fn n0() -> Vec<u8> {
    form(
        FILL,
        Some(format!("<</ColorSpace <</CS0 {}>>>>", space("PageSpot")).as_bytes()),
        b"",
    )
}

/// The colourants and whether the K4 note of `/N0` is given, under both rules; the Ts6 count is
/// 0 under both.
fn n0_outcome(page: &Page) -> [(Vec<String>, bool); 2] {
    [false, true].map(|gs_rule| {
        let (run, _) = both(page, gs_rule);
        assert_eq!(
            run.form_resources_differs, 0,
            "the Ts6 count, gs rule {gs_rule}"
        );
        (spots(&run), has(&run, N0_K4.0, N0_K4.1))
    })
}

/// The page holds `/N0`, and the search for it stops at a dangling entry: (a) the form's own
/// `/XObject null`, (b) its own `/N0 99 0 R`, (c) `/N0 99 0 R` of the calling form, the called form
/// with `<< >>`. Not found under both rules, the K4 note. The twin of (a) with `<< >>` finds the
/// page's `/N0` (`FOUND_BELOW`). (d) `Tf` passes a dangling `/Font null` as before. (e) The page
/// holds `/N0 99 0 R` and a form without `/Resources` is called from a form holding `/N0`: found
/// there as before, the K15 notes, a Ts6 count of 0. Catches the search passing a dangling entry,
/// or stopping at an absent one, at each place the stop is checked; the stop applied to every
/// lookup of the shared search ((d)); and the stop at the page dictionary that a stream without
/// `/Resources` takes.
///
#[test]
fn dangling_entry_stops_the_search() {
    let page = |f1: &[u8], body: &[u8], f2: Option<&[u8]>| {
        let mut page = Page::new(b"/F1 Do", b"<</XObject <</F1 10 0 R /N0 20 0 R>>>>")
            .obj(10, &form(body, Some(f1), b""))
            .obj(20, &n0());
        if let Some(f2) = f2 {
            page = page.obj(11, &form(b"/N0 Do", Some(f2), b""));
        }
        page
    };
    let not_found = [(Vec::new(), true), (Vec::new(), true)];
    for (what, case) in [
        (
            "(a) /XObject null",
            page(b"<</XObject null>>", b"/N0 Do", None),
        ),
        (
            "(b) /N0 99 0 R",
            page(b"<</XObject <</N0 99 0 R>>>>", b"/N0 Do", None),
        ),
        (
            "(c) the caller's /N0 99 0 R",
            page(
                b"<</XObject <</N0 99 0 R /F2 11 0 R>>>>",
                b"/F2 Do",
                Some(b"<< >>"),
            ),
        ),
    ] {
        assert_eq!(n0_outcome(&case), not_found, "{what}");
    }
    let twin = page(b"<< >>", b"/N0 Do", None);
    let page_spot = (vec!["PageSpot".to_string()], false);
    assert_eq!(
        n0_outcome(&twin),
        [page_spot.clone(), page_spot],
        "twin of (a)"
    );
    for gs_rule in [false, true] {
        let (run, _) = both(&twin, gs_rule);
        assert!(
            has(&run, FOUND_BELOW.0, FOUND_BELOW.1),
            "twin of (a): {:?}",
            run.warnings
        );
    }
    // (e): the page dictionary that a form without `/Resources` takes is not its own, so its
    // dangling `/N0 99 0 R` does not stop the search; the caller's `/N0` as before.
    //
    let inherited = Page::new(b"/F1 Do", b"<</XObject <</F1 10 0 R /N0 99 0 R>>>>")
        .obj(
            10,
            &form(
                b"/F2 Do",
                Some(b"<</XObject <</F2 11 0 R /N0 21 0 R>>>>"),
                b"",
            ),
        )
        .obj(11, &form(b"/N0 Do", None, b""))
        .obj(
            21,
            &form(
                FILL,
                Some(format!("<</ColorSpace <</CS0 {}>>>>", space("FormSpot")).as_bytes()),
                b"",
            ),
        );
    expect(
        &inherited,
        (&["FormSpot"], 0, FOUND_BELOW),
        (&["FormSpot"], CALLER_NOTE),
    );
    // (d): the page's Helvetica `/F0` from a form with `/Font null`, the K15 note as before.
    let font = Page::new(
        b"/F1 Do",
        b"<</Font <</F0 20 0 R>> /XObject <</F1 10 0 R>>>>",
    )
    .obj(
        10,
        &form(
            b"BT /F0 12 Tf 0 0 Td (o) Tj ET",
            Some(b"<</Font null>>"),
            b"",
        ),
    )
    .obj(20, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .bytes();
    for gs_rule in [false, true] {
        let (sink, outcome) = lookups(&font, gs_rule, false);
        assert_eq!(
            found(&sink.seen, "F0"),
            [(Some((20, Some(3))), 0)],
            "(d), gs rule {gs_rule}: {:?}",
            sink.seen
        );
        assert!(
            has(&outcome, FOUND_BELOW.0, FOUND_BELOW.1),
            "(d), gs rule {gs_rule}: {:?}",
            outcome.repairs
        );
    }
}

/// The substring of both D2 notes.
const VOID_NOTE: &str =
    "a /Resources entry that is null or refers to an undefined object is omitted";

/// The texts of `pdf.by_standard`, counted over `warnings` and `repairs`.
fn by_standard(run: &Outcome) -> Vec<String> {
    run.warnings
        .iter()
        .chain(&run.repairs)
        .filter(|warning| warning.code == "pdf.by_standard")
        .map(|warning| warning.text.clone())
        .collect()
}

/// The colourants, the Ts6 count, whether the K4 note of `/N0` is given and the `pdf.by_standard`
/// texts of a run under the rule.
fn void_outcome(page: &Page, gs_rule: bool) -> (Vec<String>, u64, bool, Vec<String>) {
    let (run, _) = both(page, gs_rule);
    (
        spots(&run),
        run.form_resources_differs,
        has(&run, N0_K4.0, N0_K4.1),
        by_standard(&run),
    )
}

/// One D2 note naming the clauses, as the only `pdf.by_standard`.
fn one_void_note(texts: &[String], clause: &str) -> bool {
    matches!(texts, [text] if text.contains(VOID_NOTE) && text.contains(clause))
}

/// A nested stream whose own `/Resources` is null or refers to an undefined object. (a) A form from
/// the page: by the standard the page's `/N0` with one D2 note, the Ts6 count 0; with the gs rule
/// not found; its absent twin gives the class A note and no `pdf.by_standard`. (b) F2 with
/// `/Resources 99 0 R` from F1, which holds a `/N0` of its own: the page's by the standard, neither
/// with the gs rule. (c) A Type 3 glyph: the page's under both rules. (d) A pattern cell: not found
/// under both rules. (e) (a) with a name the page lacks: no note. (f) (b) with the page lacking
/// `/N0`: not found, no note. Catches the note missing, given for the omitted entry or at frame
/// entry; the frame split into a Ts6 frame; the gs rule or the cell taking a caller or the page;
/// the caller step taken past the stop.
///
#[test]
fn null_or_missing_resources_read_as_omitted() {
    let spot = |name: &str| {
        form(
            FILL,
            Some(format!("<</ColorSpace <</CS0 {}>>>>", space(name)).as_bytes()),
            b"",
        )
    };
    let page_n0 = "/N0 20 0 R";
    let one_level = |f1: Option<&[u8]>, name: &str, page: &str| {
        Page::new(
            b"/F1 Do",
            format!("<</XObject <</F1 10 0 R {page}>>>>").as_bytes(),
        )
        .obj(10, &form(format!("/{name} Do").as_bytes(), f1, b""))
        .obj(20, &spot("PageSpot"))
    };
    let two_levels = |page: &str| {
        Page::new(
            b"/F1 Do",
            format!("<</XObject <</F1 10 0 R {page}>>>>").as_bytes(),
        )
        .obj(
            10,
            &form(
                b"/F2 Do",
                Some(b"<</XObject <</F2 11 0 R /N0 21 0 R>>>>"),
                b"",
            ),
        )
        .obj(11, &form(b"/N0 Do", Some(b"99 0 R"), b""))
        .obj(20, &spot("PageSpot"))
        .obj(21, &spot("FormSpot"))
    };
    let page_spot = vec!["PageSpot".to_string()];
    for (what, case) in [
        ("(a)", one_level(Some(b"null"), "N0", page_n0)),
        ("(b)", two_levels(page_n0)),
    ] {
        let (spots, count, k4, texts) = void_outcome(&case, false);
        assert_eq!((spots, count, k4), (page_spot.clone(), 0, false), "{what}");
        assert!(one_void_note(&texts, "§7.8.3"), "{what}: {texts:?}");
        let gs = void_outcome(&case, true);
        assert_eq!(gs, (Vec::new(), 0, true, Vec::new()), "{what}, gs rule");
    }
    let twin = one_level(None, "N0", page_n0);
    let (run, _) = both(&twin, false);
    assert!(
        by_standard(&run).is_empty(),
        "twin of (a): {:?}",
        run.warnings
    );
    assert!(
        has(&run, PAGE_NOTE.0, PAGE_NOTE.1),
        "twin of (a): {:?}",
        run.warnings
    );
    // (c), (d): the page holds `/N0`; a glyph and a cell with `/Resources null` paint it.
    let t3 = Page::new(
        b"BT /T3 100 Tf 0 0 Td (o) Tj ET",
        b"<</Font <</T3 10 0 R>> /XObject <</N0 20 0 R>>>>",
    )
    .obj(
        10,
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [0.01 0 0 0.01 0 0] \
          /CharProcs <</o 11 0 R>> /Encoding <</Type /Encoding /Differences [111 /o]>> \
          /FirstChar 111 /LastChar 111 /Widths [100] /Resources null>>",
    )
    .obj(11, &stream(b"", b"100 0 d0 /N0 Do"))
    .obj(20, &spot("PageSpot"));
    let cell = Page::new(
        b"/Pattern cs /P0 scn 0 0 50 50 re f",
        b"<</Pattern <</P0 10 0 R>> /XObject <</N0 20 0 R>>>>",
    )
    .obj(
        10,
        &stream(
            b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
              /YStep 100 /Resources null",
            b"/N0 Do",
        ),
    )
    .obj(20, &spot("PageSpot"));
    for gs_rule in [false, true] {
        let (spots, count, k4, texts) = void_outcome(&t3, gs_rule);
        assert_eq!(
            (spots, count, k4),
            (page_spot.clone(), 0, false),
            "(c), {gs_rule}"
        );
        assert!(one_void_note(&texts, "§9.6.4"), "(c), {gs_rule}: {texts:?}");
        let none = (Vec::new(), 0, true, Vec::new());
        assert_eq!(void_outcome(&cell, gs_rule), none, "(d), {gs_rule}");
    }
    // (e): the page lacks `/N1`; (f): the page lacks `/N0`, which F1 holds.
    let lacks = one_level(Some(b"null"), "N1", page_n0);
    let (run, _) = both(&lacks, false);
    assert!(by_standard(&run).is_empty(), "(e): {:?}", run.warnings);
    assert!(
        has(&run, "pdf.gs_repair", "Do: resource /XObject /N1 not found"),
        "(e): {:?}",
        run.repairs
    );
    for gs_rule in [false, true] {
        let none = (Vec::new(), 0, true, Vec::new());
        assert_eq!(
            void_outcome(&two_levels(""), gs_rule),
            none,
            "(f), {gs_rule}"
        );
    }
}
