//! The start of a tiling pattern cell is the start state of the parent stream of the pattern (ISO
//! 32000-2 §8.7.3.1 b, §11.6.7).
//!
//!

mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Options, Outcome, Paint, Scope, Sink};

/// Drawing in a cell: the depth of cells, the family and components of the fill and stroke, the
/// line width, the overprint (`OP`, `op`, `OPM`), the rendering intent, the fill alpha.
#[derive(Clone, Debug, PartialEq)]
struct Shot {
    cells: usize,
    fill: (&'static str, Vec<f64>),
    stroke: (&'static str, Vec<f64>),
    width: f64,
    overprint: (bool, bool, u8),
    intent: String,
    alpha: f64,
}

/// The sink: drawing inside cells and the alpha of pattern drawing outside them.
#[derive(Default)]
struct Cells {
    scopes: Vec<&'static str>,
    shots: Vec<Shot>,
    /// The fill alpha of drawing with a pattern colour outside cells.
    outer: Vec<f64>,
}

impl Sink for Cells {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let cells = self.scopes.iter().filter(|s| **s == "pattern").count();
        if cells == 0 {
            if state.fill.pattern.is_some() {
                self.outer.push(state.alpha.fill);
            }
            return Flow::Continue;
        }
        self.shots.push(Shot {
            cells,
            fill: (state.fill.space.family(), state.fill.components.to_vec()),
            stroke: (
                state.stroke.space.family(),
                state.stroke.components.to_vec(),
            ),
            width: state.line.width,
            overprint: (
                state.overprint.stroke,
                state.overprint.fill,
                state.overprint.mode,
            ),
            intent: String::from_utf8_lossy(state.intent.as_bytes()).into_owned(),
            alpha: state.alpha.fill,
        });
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.scopes.push(match scope {
            Scope::Pattern { .. } => "pattern",
            _ => "other",
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.scopes.pop();
    }
}

fn cells_of(bytes: &[u8], gs_mode: bool) -> (Outcome, Cells) {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Cells::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    assert!(sink.scopes.is_empty(), "each enter is closed by leave");
    (outcome, sink)
}

fn shots(bytes: &[u8]) -> Vec<Shot> {
    cells_of(bytes, false).1.shots
}

/// A 10 × 10 tiling pattern, step 10, `PaintType` `paint`, resources `res`.
fn tile(cell: &[u8], paint: u8, res: &str) -> Vec<u8> {
    stream(
        format!(
            "/PatternType 1 /PaintType {paint} /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources {res}"
        )
        .as_bytes(),
        cell,
    )
}

fn cell(cell: &[u8]) -> Vec<u8> {
    tile(cell, 1, "<< >>")
}

/// A form that sets its own pattern `/P` (object `pattern`) and fills the page with it.
fn pattern_form(pattern: u32) -> Vec<u8> {
    form(
        b"/Pattern cs /P scn 0 0 100 100 re f",
        Some(format!("<< /Pattern << /P {pattern} 0 R >> >>").as_bytes()),
        b"",
    )
}

/// The scene 'a form with a pattern': `before` on the page before `/Fm Do`, the cell `body`.
fn in_form(before: &str, body: &[u8], extra_res: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    Page::new(
        format!("{before} /Fm Do").as_bytes(),
        format!("<< /XObject << /Fm 10 0 R >> {extra_res} >>").as_bytes(),
    )
    .obj(10, &pattern_form(11))
    .obj(11, &cell(body))
    .objs(extra)
    .bytes()
}

/// The same cell on the page: the page start.
fn on_page(before: &str, body: &[u8], extra_res: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    Page::new(
        format!("{before} /Pattern cs /P scn 0 0 100 100 re f").as_bytes(),
        format!("<< /Pattern << /P 11 0 R >> {extra_res} >>").as_bytes(),
    )
    .obj(11, &cell(body))
    .objs(extra)
    .bytes()
}

const OP: &str = "/ExtGState << /O 12 0 R >>";
const ALPHA: &str = "/ExtGState << /A 12 0 R >>";

fn first(shots: &[Shot]) -> &Shot {
    shots.first().expect("the cell has a draw")
}

fn cmyk(c: f64, m: f64, y: f64, k: f64) -> (&'static str, Vec<f64>) {
    ("DeviceCMYK", vec![c, m, y, k])
}

fn gray(g: f64) -> (&'static str, Vec<f64>) {
    ("DeviceGray", vec![g])
}

//

/// t1, t2, t3, t4, c1: the cell start is the state at the `Do` of the form where the pattern was
/// set.
#[test]
fn cell_starts_with_the_state_of_its_parent_stream() {
    let t1 = shots(&in_form("1 0 0 0 k", b"0 0 10 10 re f", "", &[]));
    assert_eq!(first(&t1).fill, cmyk(1.0, 0.0, 0.0, 0.0), "t1");

    let t2 = shots(&in_form("6 w", b"5 0 m 5 10 l S", "", &[]));
    assert_eq!(first(&t2).width, 6.0, "t2");

    let ext = vec![(
        12,
        b"<< /Type /ExtGState /OP true /op true /OPM 1 >>".to_vec(),
    )];
    let t3 = shots(&in_form(
        "/O gs",
        b"1 0 0 0 k 0 0 10 10 re f 0 0 1 0 k 2 2 6 6 re f",
        OP,
        &ext,
    ));
    assert_eq!(first(&t3).overprint, (true, true, 1), "t3");

    let ext = vec![(12, b"<< /ca 0.5 /CA 0.5 >>".to_vec())];
    let (_, t4) = cells_of(&in_form("/A gs", b"0 0 10 10 re f", ALPHA, &ext), false);
    assert_eq!(
        first(&t4.shots).alpha,
        1.0,
        "t4: ca is 1 in the cell (§11.6.7)"
    );
    assert_eq!(
        t4.outer,
        [0.5],
        "t4: the pattern fill of the form: ca is 0.5"
    );

    let c1 = shots(&in_form(
        "/AbsoluteColorimetric ri",
        b"0.2 0.6 0.3 rg 0 0 10 10 re f",
        "",
        &[],
    ));
    assert_eq!(first(&c1).intent, "AbsoluteColorimetric", "c1");
}

/// t1p, t3c, c1p: the pattern is set on the page: the page start, as before.
#[test]
fn cell_on_page_starts_with_the_page_start() {
    let t1p = shots(&on_page("1 0 0 0 k", b"0 0 10 10 re f", "", &[]));
    assert_eq!(first(&t1p).fill, gray(0.0), "t1p");

    let ext = vec![(
        12,
        b"<< /Type /ExtGState /OP true /op true /OPM 1 >>".to_vec(),
    )];
    let t3c = shots(&on_page("/O gs", b"0 0 10 10 re f", OP, &ext));
    assert_eq!(first(&t3c).overprint, (false, false, 0), "t3c");

    let c1p = shots(&on_page(
        "/AbsoluteColorimetric ri",
        b"0.2 0.6 0.3 rg 0 0 10 10 re f",
        "",
        &[],
    ));
    assert_eq!(first(&c1p).intent, "RelativeColorimetric", "c1p");
}

/// t1n: a form without `/Resources`, the pattern from the page dictionary: the start of the form
/// (T1).
#[test]
fn form_without_resources_is_the_parent_stream() {
    let bytes = Page::new(
        b"1 0 0 0 k /Fm Do",
        b"<< /XObject << /Fm 10 0 R >> /Pattern << /P 11 0 R >> >>",
    )
    .obj(10, &form(b"/Pattern cs /P scn 0 0 100 100 re f", None, b""))
    .obj(11, &cell(b"0 0 10 10 re f"))
    .bytes();
    assert_eq!(first(&shots(&bytes)).fill, cmyk(1.0, 0.0, 0.0, 0.0));
}

// ---- T1: different parent streams ----

/// A pattern inside a cell: the start of the inner cell is the start of the outer one (yellow at
/// `Do`), not the colour set in the outer cell before `scn`.
#[test]
fn pattern_in_a_cell_starts_with_the_outer_cell_start() {
    let inner = cell(b"0 0 5 5 re f");
    let outer = tile(
        b"0 1 0 0 k /Pattern cs /Q scn 0 0 10 10 re f",
        1,
        "<< /Pattern << /Q 12 0 R >> >>",
    );
    let bytes = Page::new(b"0 0 1 0 k /Fm Do", b"<< /XObject << /Fm 10 0 R >> >>")
        .obj(10, &pattern_form(11))
        .obj(11, &outer)
        .obj(12, &inner)
        .bytes();
    let shots = shots(&bytes);
    let inner: Vec<_> = shots.iter().filter(|shot| shot.cells == 2).collect();
    assert!(!inner.is_empty(), "{shots:?}");
    assert!(
        inner
            .iter()
            .all(|shot| shot.fill == cmyk(0.0, 0.0, 1.0, 0.0)),
        "{inner:?}"
    );
}

/// A pattern from the resources of a Type 3 glyph: the start of the glyph frame is the show colour.
#[test]
fn pattern_in_a_glyph_starts_with_the_glyph_start() {
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /g 13 0 R >> /Encoding << /Type /Encoding /Differences [65 /g] >> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources << /Pattern << /P 11 0 R >> >> >>";
    let bytes = Page::new(
        b"0 0 1 0 k BT /T3 50 Tf 10 10 Td (A) Tj ET",
        b"<< /Font << /T3 12 0 R >> >>",
    )
    .obj(11, &cell(b"0 0 10 10 re f"))
    .obj(12, font)
    .obj(
        13,
        &stream(b"", b"1000 0 d0 /Pattern cs /P scn 0 0 1000 1000 re f"),
    )
    .bytes();
    assert_eq!(first(&shots(&bytes)).fill, cmyk(0.0, 0.0, 1.0, 0.0));
}

/// An annotation appearance and a soft mask group start from the initial state (`w` 1): a pattern
/// from their resources starts at their frame; a form in them with `6 w` at `Do` starts at the
/// form.
#[test]
fn pattern_in_annotation_and_mask_starts_with_their_frame() {
    let res = "<< /Pattern << /P 11 0 R >> /XObject << /Fm 14 0 R >> >>";
    let body = b"/Pattern cs /P scn 0 0 50 100 re f 6 w /Fm Do";
    let appearance = stream(
        format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources {res}").as_bytes(),
        body,
    );
    let annotated = Page::new(b"", b"<< >>")
        .obj(
            10,
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 12 0 R >> >>",
        )
        .obj(11, &cell(b"5 0 m 5 10 l S"))
        .obj(12, &appearance)
        .obj(14, &pattern_form(11))
        .page_extra(b" /Annots [10 0 R]")
        .bytes();
    let mask_group = stream(
        format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources {res}"
        )
        .as_bytes(),
        body,
    );
    let masked = Page::new(
        b"/M gs 0 0 100 100 re f",
        b"<< /ExtGState << /M 13 0 R >> >>",
    )
    .obj(11, &cell(b"5 0 m 5 10 l S"))
    .obj(12, &mask_group)
    .obj(
        13,
        b"<< /Type /ExtGState /SMask << /S /Luminosity /G 12 0 R >> >>",
    )
    .obj(14, &pattern_form(11))
    .bytes();
    for (name, bytes) in [("annotation", annotated), ("mask", masked)] {
        let widths: Vec<f64> = shots(&bytes).iter().map(|shot| shot.width).collect();
        assert!(widths.contains(&1.0), "{name}: {widths:?}");
        assert!(widths.contains(&6.0), "{name}: {widths:?}");
        assert!(
            widths.iter().all(|w| [1.0, 6.0].contains(w)),
            "{name}: {widths:?}"
        );
    }
}

/// One pattern is set in the form Fx (`3 w` at `Do`) and in the form Fm (`6 w` at `Do`): two
/// different starts. The colour is set in Fx, the drawing is in Fy (`9 w` at `Do`): the start of
/// Fx.
#[test]
fn one_pattern_two_parent_streams() {
    let p = cell(b"5 0 m 5 10 l S");
    let fy = form(b"0 0 100 100 re f", Some(b"<< >>"), b"");
    let fx = form(
        b"/Pattern cs /P scn 0 0 10 10 re f 6 w /Fm Do 9 w /Pattern cs /P scn /Fy Do",
        Some(b"<< /Pattern << /P 11 0 R >> /XObject << /Fm 10 0 R /Fy 13 0 R >> >>"),
        b"",
    );
    let bytes = Page::new(b"3 w /Fx Do", b"<< /XObject << /Fx 12 0 R >> >>")
        .obj(10, &pattern_form(11))
        .obj(11, &p)
        .obj(12, &fx)
        .obj(13, &fy)
        .bytes();
    let widths: Vec<f64> = shots(&bytes).iter().map(|shot| shot.width).collect();
    assert_eq!(widths.first(), Some(&3.0), "{widths:?}");
    assert!(widths.contains(&6.0), "{widths:?}");
    assert_eq!(
        widths.last(),
        Some(&3.0),
        "Fy: the start of Fx, not 9 — {widths:?}"
    );
}

/// `PaintType` 2: the colour is from `scn`, the rest is the start of the form (`4 w` at `Do`).
#[test]
fn uncolored_cell_takes_scn_color_and_the_form_start() {
    let fm = form(
        b"/CSp cs 0 0.5 0 0 /P scn 0 0 100 100 re f",
        Some(b"<< /Pattern << /P 11 0 R >> /ColorSpace << /CSp [/Pattern /DeviceCMYK] >> >>"),
        b"",
    );
    let bytes = Page::new(b"4 w 1 0 0 0 k /Fm Do", b"<< /XObject << /Fm 10 0 R >> >>")
        .obj(10, &fm)
        .obj(11, &tile(b"5 0 m 5 10 l S", 2, "<< >>"))
        .bytes();
    let shot = first(&shots(&bytes)).clone();
    assert_eq!(shot.stroke, cmyk(0.0, 0.5, 0.0, 0.0));
    assert_eq!(shot.width, 4.0);
}

// ---- T5: repeat skipping ----

/// The outcome of `inks` and of the census equals a full run: the cell key is by its start (T5).
/// The census has, beyond the outcome, the same distinct fill and stroke families of drawing in
/// cells: the repeat skip loses none of them.
fn repeats_agree(name: &str, bytes: &[u8]) {
    let (run, _) = run(bytes);
    let skipped = inks(bytes).expect("inks");
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let families = |sink: &Cells| -> std::collections::BTreeSet<_> {
        sink.shots
            .iter()
            .map(|shot| (shot.cells, shot.fill.0, shot.stroke.0))
            .collect()
    };
    let mut all = Cells::default();
    interpreter.run(&page, &mut all).expect("run");
    let mut sink = Cells::default();
    let census = interpreter.census(&page, &mut sink).expect("census");
    assert_eq!(skipped.inks, run.inks, "{name}: inks");
    assert_eq!(census.inks, run.inks, "{name}: census");
    assert_eq!(skipped.features, run.features, "{name}: inks features");
    assert_eq!(census.features, run.features, "{name}: census features");
    assert_eq!(
        families(&sink),
        families(&all),
        "{name}: families in the cells"
    );
}

/// A form with a pattern in its resources; the cell draws with the start colour.
fn form_called(calls: &[&str], spaces: &str) -> Vec<u8> {
    let content: Vec<String> = calls.iter().map(|call| format!("{call} /Fm Do")).collect();
    Page::new(
        content.join(" ").as_bytes(),
        format!("<< /XObject << /Fm 10 0 R >> /ColorSpace << {spaces} >> >>").as_bytes(),
    )
    .obj(10, &pattern_form(11))
    .obj(11, &cell(b"0 0 5 5 re f 5 5 m 10 10 l S"))
    .bytes()
}

/// The form G under two states with equal starts whose strokes hold their pattern from different
/// ones: X1 sets /Q itself, so the cell of /Q begins with the colours of X1, SpotA; Y1 leaves the
/// /Q of its caller, whose cell begins with the colour of the page, SpotB.
fn linked(content: &str) -> Vec<u8> {
    let res = "5 0 R";
    let spot = |name: &str| String::from_utf8(sep(name, "0 1 0 0")).expect("string");
    let resources = format!(
        "<< /ColorSpace << /SA {} /SB {} /SP {} >> \
          /XObject << /X0 6 0 R /Y0 7 0 R /X1 8 0 R /Y1 9 0 R /G 10 0 R >> \
          /Pattern << /P0 11 0 R /P 12 0 R /Q 13 0 R >> >>",
        spot("SpotA"),
        spot("SpotB"),
        spot("SpotP")
    );
    let mut page = Page::new(format!("/SB cs 1 scn {content}").as_bytes(), res.as_bytes())
        .obj(5, resources.as_bytes());
    for (number, body) in [
        (6, "/Pattern cs /P0 scn /Pattern CS /Q SCN /X1 Do"),
        (7, "/Pattern cs /P0 scn /Pattern CS /Q SCN /Y1 Do"),
        (8, "/Pattern cs /P scn /Pattern CS /Q SCN /G Do"),
        (9, "/Pattern cs /P scn /G Do"),
        (10, "20 w 20 20 50 50 re S"),
    ] {
        page = page.obj(number, &form(body.as_bytes(), Some(res.as_bytes()), b""));
    }
    for (number, body) in [
        (11, "/SA cs 1 scn 0 0 10 10 re f"),
        (12, "/SP cs 1 scn 0 0 10 10 re f"),
        (13, "0 0 10 10 re f"),
    ] {
        page = page.obj(number, &tile(body.as_bytes(), 1, res));
    }
    page.bytes()
}

#[test]
fn repeats_through_cell_start_keep_inks_equal_to_run() {
    let gold = String::from_utf8(sep("Gold", "0 0.2 0.8 0.1")).expect("string");
    let silver = String::from_utf8(sep("Silver", "0 0 0 0.3")).expect("string");
    let values = form_called(&["1 0 0 0 k", "0 1 0 0 k", "0 0 1 0 k"], "");
    let spots = form_called(
        &[
            "1 0 0 0 k",
            "/G cs 1 scn /G CS 1 SCN",
            "/S cs 1 scn /S CS 1 SCN",
            "/G cs 0.5 scn",
        ],
        &format!("/G {gold} /S {silver}"),
    );
    let c5 = cell(b"0 0 5 5 re f");
    let f0 = form(
        b"/Pattern cs /P scn /Fm Do",
        Some(b"<< /Pattern << /P 12 0 R >> /XObject << /Fm 11 0 R >> >>"),
        b"",
    );
    let t6 = Page::new(
        b"1 0 0 0 k /F0 Do /G cs 1 scn /F0 Do",
        format!("<< /XObject << /F0 10 0 R >> /ColorSpace << /G {gold} >> >>").as_bytes(),
    )
    .obj(10, &f0)
    .obj(11, &pattern_form(13))
    .obj(12, &c5)
    .obj(13, &c5)
    .bytes();
    // `PaintType` 2: one pattern object through two base spaces: in the drawing state the colour is
    // the same pattern, only the cell start (the `scn` colour) tells them apart.
    let uncolored = Page::new(
        b"/CSg cs 0.5 /P scn 0 0 10 10 re f /CSc cs 0 0.5 0 0 /P scn 0 0 10 10 re f",
        b"<< /Pattern << /P 11 0 R >> \
          /ColorSpace << /CSg [/Pattern /DeviceGray] /CSc [/Pattern /DeviceCMYK] >> >>",
    )
    .obj(11, &tile(b"0 0 5 5 re f 5 5 m 10 10 l S", 2, "<< >>"))
    .bytes();
    for (name, bytes) in [
        ("values", values),
        ("spots", spots),
        ("t6", t6),
        ("uncolored", uncolored),
        ("X, then Y", linked("/X0 Do /Y0 Do")),
        ("Y, then X", linked("/Y0 Do /X0 Do")),
    ] {
        repeats_agree(name, &bytes);
    }
}

// ---- T6: a pattern colour at the cell start ----

/// t6 and t6s: the page is cyan, F0 sets P (object 12) and calls Fm; Fm sets its own `/P`: another
/// object (13, t6) or the same one (12, t6s). The cell of Fm without its own colour draws with the
/// pattern of F0, its cell with cyan.
fn t6(same: bool) -> Vec<u8> {
    let c5 = cell(b"0 0 5 5 re f");
    let f0 = form(
        b"/Pattern cs /P scn /Fm Do",
        Some(b"<< /Pattern << /P 12 0 R >> /XObject << /Fm 11 0 R >> >>"),
        b"",
    );
    Page::new(b"1 0 0 0 k /F0 Do", b"<< /XObject << /F0 10 0 R >> >>")
        .obj(10, &f0)
        .obj(11, &pattern_form(if same { 12 } else { 13 }))
        .obj(12, &c5)
        .obj(13, &c5)
        .bytes()
}

fn nested(sink: &Cells) -> Vec<&Shot> {
    sink.shots.iter().filter(|shot| shot.cells == 2).collect()
}

#[test]
fn inherited_pattern_color_paints_with_its_own_start() {
    for (name, same, count) in [("t6", false, 0), ("t6s", true, 1)] {
        let (outcome, sink) = cells_of(&t6(same), false);
        let inner = nested(&sink);
        assert!(!inner.is_empty(), "{name}: {:?}", sink.shots);
        assert!(
            inner
                .iter()
                .all(|shot| shot.fill == cmyk(1.0, 0.0, 0.0, 0.0)),
            "{name}: {inner:?}"
        );
        assert_eq!(outcome.pattern_nested, count, "{name}");
        assert!(outcome.repairs.is_empty(), "{name}: {:?}", outcome.repairs);
    }
    // gs mode: nesting the same object is a loop by number, the cell is empty, the count is 0.
    let (outcome, sink) = cells_of(&t6(true), true);
    assert!(nested(&sink).is_empty(), "{:?}", sink.shots);
    assert_eq!(outcome.pattern_nested, 0);
    let (outcome, sink) = cells_of(&t6(false), true);
    assert!(!nested(&sink).is_empty());
    assert_eq!(outcome.pattern_nested, 0);
}

/// The pattern P is set in its own cell: directly, through a form, through the cell of a pattern Q:
/// a loop, a repair, the cell is empty; the nesting limit does not trigger.
#[test]
fn pattern_set_in_its_own_cell_is_a_cycle() {
    let res = "<< /Pattern << /P 11 0 R /Q 12 0 R >> /XObject << /Fm 13 0 R >> >>";
    let direct = tile(b"0 0 5 5 re f /Pattern cs /P scn 0 0 5 5 re f", 1, res);
    let through_form = tile(b"0 0 5 5 re f /Fm Do", 1, res);
    let through_q = tile(b"0 0 5 5 re f /Pattern cs /Q scn 0 0 5 5 re f", 1, res);
    let q = tile(b"/Pattern cs /P scn 0 0 5 5 re f", 1, res);
    let fm = form(
        b"/Pattern cs /P scn 0 0 5 5 re f",
        Some(res.as_bytes()),
        b"",
    );
    for (name, p) in [("direct", direct), ("form", through_form), ("q", through_q)] {
        let bytes = Page::new(
            b"1 0 0 0 k /Pattern cs /P scn 0 0 100 100 re f",
            res.as_bytes(),
        )
        .obj(11, &p)
        .obj(12, &q)
        .obj(13, &fm)
        .bytes();
        let (outcome, sink) = cells_of(&bytes, false);
        assert!(
            outcome
                .repairs
                .iter()
                .any(|w| w.text.contains("pattern loop")),
            "{name}: {:?}",
            outcome.repairs
        );
        assert_eq!(outcome.pattern_nested, 0, "{name}");
        let deepest = sink.shots.iter().map(|shot| shot.cells).max();
        assert!(deepest <= Some(2), "{name}: {deepest:?}");
    }
}
