//! A tiling pattern stroke cell for text: visible text, not Type 3, `Tr` 1, 2, 5, 6, the stroke
//! colour is a tile. The stroke cell comes after the drawing of the batch stroke; for `Tr` 2, 6 by
//! the standard a batch is a glyph, in gs mode a show.
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Options, Paint, PaintKind, Scope, Sink, Tiling};

/// What the sink sees outside cells: the text drawing (`Tr` at the moment of drawing, the number of
/// glyphs) and the question about the tiles of a cell (stroke or fill).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ev {
    Text(u8, usize),
    Cell { stroke: bool },
}

#[derive(Default)]
struct Order {
    events: Vec<Ev>,
    depth: usize,
}

impl Sink for Order {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        self.events.push(Ev::Cell {
            stroke: tiling.stroke,
        });
        None
    }
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Pattern { .. } = scope {
            self.depth += 1;
        }
        Flow::Continue
    }
    fn leave(&mut self, scope: &Scope<'_>) {
        if let Scope::Pattern { .. } = scope {
            self.depth -= 1;
        }
    }
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { glyphs, .. } = paint.kind
            && self.depth == 0
        {
            self.events
                .push(Ev::Text(paint.state.text.render, glyphs.len()));
        }
        Flow::Continue
    }
}

const DESCRIPTOR: &[u8] =
    b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] \
    /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /MissingWidth 250>>";

const FONT: &str = "<</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 /LastChar 67 \
    /Widths [500 500 500] /FontDescriptor 30 0 R>>";

/// A tiling pattern cell: a square in the space `space` (the name `/CSA` is its own or inherited).
fn cell(body: &[u8], resources: &str) -> Vec<u8> {
    stream(
        format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
             /XStep 10 /YStep 10 /Resources {resources}"
        )
        .as_bytes(),
        body,
    )
}

/// A page: `content` with the font `/F`, the patterns `/P` (stroke) and `/Q` (fill).
fn page(content: &str) -> Vec<u8> {
    Page::new(
        content.as_bytes(),
        format!(
            "<</Font <</F {FONT}>> /Pattern <</P 11 0 R /Q 12 0 R>> /Properties <</oc1 20 0 R>>>>"
        )
        .as_bytes(),
    )
    .obj(30, DESCRIPTOR)
    .obj(11, &cell(b"0 0 5 5 re f", "<<>>"))
    .obj(12, &cell(b"0 0 5 5 re f", "<<>>"))
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes()
}

fn order(bytes: &[u8], gs_mode: bool) -> Vec<Ev> {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = Order::default();
    interpreter.run(&page, &mut sink).expect("the page runs");
    assert_eq!(sink.depth, 0);
    sink.events
}

const STROKE: &str = "/Pattern CS /P SCN";
const FILL: &str = "/Pattern cs /Q scn";

fn shown(colors: &str, mode: u8) -> String {
    format!("{colors} BT /F 10 Tf {mode} Tr 10 10 Td (ABC) Tj ET")
}

/// `Tr` 1, 5: the stroke cell after the batch is the whole show, in both modes; a pattern fill at
/// `Tr` 1, 5 gives no cell.
#[test]
fn stroke_cell_after_batch_for_tr_1_5() {
    for mode in [1, 5] {
        for gs_mode in [false, true] {
            for colors in [STROKE.to_string(), format!("{FILL} {STROKE}")] {
                assert_eq!(
                    order(&page(&shown(&colors, mode)), gs_mode),
                    [Ev::Text(mode, 3), Ev::Cell { stroke: true }],
                    "Tr {mode}, gs {gs_mode}, {colors}"
                );
            }
        }
    }
}

/// A stroke with a solid colour and modes without a stroke have no stroke cell.
#[test]
fn no_stroke_cell_without_tiling_stroke() {
    for (colors, mode) in [
        ("0 0 0 1 K", 1),
        (STROKE, 0),
        (STROKE, 4),
        (STROKE, 3),
        (STROKE, 7),
    ] {
        let events = order(&page(&shown(colors, mode)), false);
        assert!(
            !events.contains(&Ev::Cell { stroke: true }),
            "Tr {mode}, {colors}: {events:?}"
        );
    }
}

/// `Tr` 2, 6 by the standard go by glyph: the fill, [the fill cell], the stroke, the stroke cell,
/// the next glyph. In gs mode by the show.
#[test]
fn tr_2_6_order_by_glyph_and_by_show_in_gs_mode() {
    let stroke = |r| [Ev::Text(r, 1), Ev::Cell { stroke: true }];
    let both = [
        Ev::Text(0, 1),
        Ev::Cell { stroke: false },
        Ev::Text(1, 1),
        Ev::Cell { stroke: true },
    ];
    for mode in [2, 6] {
        let only_stroke = order(&page(&shown(STROKE, mode)), false);
        assert_eq!(only_stroke, stroke(mode).repeat(3), "Tr {mode}");
        let fill_and_stroke = order(&page(&shown(&format!("{FILL} {STROKE}"), mode)), false);
        assert_eq!(fill_and_stroke, both.repeat(3), "Tr {mode}");
        assert_eq!(
            order(&page(&shown(STROKE, mode)), true),
            [Ev::Text(mode, 3), Ev::Cell { stroke: true }],
            "Tr {mode}, gs mode"
        );
        assert_eq!(
            order(&page(&shown(&format!("{FILL} {STROKE}"), mode)), true),
            [
                Ev::Text(0, 3),
                Ev::Cell { stroke: false },
                Ev::Text(1, 3),
                Ev::Cell { stroke: true },
            ],
            "Tr {mode}, gs mode"
        );
    }
}

/// Invisible text (`/OC` off) and a Type 3 glyph have no stroke cell.
///
/// The Type 3 page shows `(AB)`: code 66 has no `CharProcs` entry, so the batch reaches the final
/// `flush` of the show, where the Type 3 condition alone decides (a code with a glyph procedure is
/// flushed in the Type 3 branch of `resume`, which drops the result).
#[test]
fn hidden_and_type3_text_give_no_stroke_cell() {
    for mode in [1, 2] {
        let hidden = format!("/OC /oc1 BDC {} EMC", shown(STROKE, mode));
        assert!(
            !order(&page(&hidden), false).contains(&Ev::Cell { stroke: true }),
            "hidden, Tr {mode}"
        );
        let type3 = Page::new(
            format!("{STROKE} BT /T 10 Tf {mode} Tr 10 10 Td (AB) Tj ET").as_bytes(),
            b"<</Font <</T 13 0 R>> /Pattern <</P 11 0 R>>>>",
        )
        .obj(11, &cell(b"0 0 5 5 re f", "<<>>"))
        .obj(
            13,
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
              /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /g 14 0 R >> \
              /Encoding << /Type /Encoding /Differences [65 /g] >> /FirstChar 65 \
              /LastChar 65 /Widths [1000] >>",
        )
        .obj(14, &stream(b"", b"1000 0 d0 0 0 1000 1000 re f"))
        .bytes();
        assert!(
            !order(&type3, false).contains(&Ev::Cell { stroke: true }),
            "Type 3, Tr {mode}"
        );
    }
}

/// The stroke cell takes `/CSA` from the resources of the form where the text is shown: the
/// colourants of `Repeats::Inks` and `Repeats::Census` (repeat skipping) are the same as those of
/// `Repeats::Run`.
#[test]
fn repeats_through_stroke_cell_keep_inks_equal_to_run() {
    let form_with = |mode: u8, name: &str, c1: &str| {
        form(
            format!("BT /F 10 Tf {mode} Tr 10 10 Td (AB) Tj ET").as_bytes(),
            Some(
                format!(
                    "<</Font <</F {FONT}>> /ColorSpace <</CSA {}>>>>",
                    String::from_utf8(sep(name, c1)).expect("utf8")
                )
                .as_bytes(),
            ),
            b"",
        )
    };
    let bytes = Page::new(
        b"/Pattern CS /P SCN /G1 Do /G2 Do /G1 Do",
        b"<</Pattern <</P 11 0 R>> /XObject <</G1 31 0 R /G2 32 0 R>>>>",
    )
    .obj(30, DESCRIPTOR)
    .obj(11, &cell(b"/CSA cs 1 scn 0 0 5 5 re f", "<<>>"))
    .obj(31, &form_with(1, "SpotB", "1 0 0 0"))
    .obj(32, &form_with(2, "SpotC", "0 0 1 0"))
    .bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let run = interpreter
        .run_measured(&page, &mut Order::default())
        .0
        .expect("run");
    let inks = interpreter.inks_measured(&page).0.expect("inks");
    let census = interpreter
        .census_measured(&page, &mut Order::default())
        .0
        .expect("census");
    assert_eq!(
        spots(&run),
        ["SpotB", "SpotC"],
        "the colourants of the stroke cell by the form frame: {:?}",
        run.warnings
    );
    assert_eq!(inks.inks, run.inks);
    assert_eq!(census.inks, run.inks);
    assert_eq!(inks.features, run.features);
    assert_eq!(census.features, run.features);
}
