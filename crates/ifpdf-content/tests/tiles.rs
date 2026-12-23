//! Pattern tiles by the sink's course: the cell is executed for every tile from [`Sink::tiles`],
//! [`Sink::tile`] with its own initial CTM, number and shift; without the sink's answer once, as
//! before; the number of tiles is within `Limits::tiles`.
mod common;

use common::*;
use ifpdf_content::{
    Interpreter, Limits, Matrix, Options, Paint, PaintKind, Scope, Sink, Tile, TileAt, Tiling,
};
use ifpdf_model::ErrorKind;

/// The sink: answers `answer` with tiles and records what it saw.
#[derive(Default)]
struct Tiles {
    answer: Option<Vec<Tile>>,
    asked: Vec<(f64, f64, u8, bool)>,
    entered: Vec<Option<TileAt>>,
    painted: Vec<[f32; 6]>,
    /// `ca`, `CA` of the drawings in the cell.
    alphas: Vec<(f64, f64)>,
    /// [`Tiling::then_stroke`] of each question.
    then: Vec<bool>,
}

impl Sink for Tiles {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        self.asked.push((
            tiling.xstep,
            tiling.ystep,
            tiling.tiling_type,
            tiling.stroke,
        ));
        self.then.push(tiling.then_stroke);
        self.answer.as_ref().map(Vec::len)
    }
    fn tile(&mut self, index: usize) -> Option<Tile> {
        self.answer.as_ref()?.get(index).copied()
    }
    fn enter(&mut self, scope: &Scope<'_>) -> ifpdf_content::Flow {
        if let Scope::Pattern { tile, .. } = scope {
            self.entered.push(*tile);
        }
        ifpdf_content::Flow::Continue
    }
    fn paint(&mut self, paint: &Paint<'_>) -> ifpdf_content::Flow {
        if let PaintKind::Path { .. } = paint.kind
            && !self.entered.is_empty()
        {
            self.painted.push(paint.state.ctm.gs);
            self.alphas
                .push((paint.state.alpha.fill, paint.state.alpha.stroke));
        }
        ifpdf_content::Flow::Continue
    }
}

fn page() -> Vec<u8> {
    page_of(b"/Pattern cs /P scn 0 0 30 30 re f")
}

fn page_of(content: &[u8]) -> Vec<u8> {
    page_with(content, b"<</Pattern <</P 5 0 R>>>>")
}

fn page_with(content: &[u8], resources: &[u8]) -> Vec<u8> {
    let cell = stream(
        b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [0 0 10 10] \
          /XStep 10 /YStep 12 /Resources <<>>",
        b"0 0 5 5 re f",
    );
    Page::new(content, resources).obj(5, &cell).bytes()
}

fn run_tiles(
    sink: &mut Tiles,
    limits: Limits,
) -> Result<ifpdf_content::Outcome, ifpdf_model::Error> {
    run_on(sink, limits, &page())
}

fn run_on(
    sink: &mut Tiles,
    limits: Limits,
    bytes: &[u8],
) -> Result<ifpdf_content::Outcome, ifpdf_model::Error> {
    let doc = open(bytes);
    let options = Options {
        limits,
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options)?.value;
    let page = doc.page(1).expect("page 1")?;
    interpreter.run(&page, sink)
}

fn tile(tx: f64, offset: (i32, i32)) -> Tile {
    Tile {
        ctm: Matrix::new([2.0, 0.0, 0.0, 2.0, tx, 0.0]),
        offset,
        bbox_clip: false,
        alpha: None,
    }
}

#[test]
fn cell_runs_once_per_tile_with_its_ctm() {
    let mut sink = Tiles {
        answer: Some(vec![
            tile(1.0, (0, 0)),
            tile(2.0, (7, 0)),
            tile(3.0, (14, 9)),
        ]),
        ..Tiles::default()
    };
    run_tiles(&mut sink, Limits::default()).expect("the page runs");
    assert_eq!(sink.asked, vec![(10.0, 12.0, 2, false)]);
    let offsets: Vec<_> = sink
        .entered
        .iter()
        .map(|t| t.map(|t| (t.index, t.count, t.offset)))
        .collect();
    assert_eq!(
        offsets,
        vec![
            Some((0, 3, (0, 0))),
            Some((1, 3, (7, 0))),
            Some((2, 3, (14, 9)))
        ]
    );
    let tx: Vec<_> = sink.painted.iter().map(|m| m[4]).collect();
    assert_eq!(tx, vec![1.0, 2.0, 3.0]);
}

#[test]
fn without_answer_cell_runs_once() {
    let mut sink = Tiles::default();
    run_tiles(&mut sink, Limits::default()).expect("the page runs");
    assert_eq!(sink.entered, vec![None]);
    // An empty answer: no execution at all.
    let mut sink = Tiles {
        answer: Some(Vec::new()),
        ..Tiles::default()
    };
    run_tiles(&mut sink, Limits::default()).expect("the page runs");
    assert!(sink.entered.is_empty());
}

#[test]
fn tile_count_is_limited_before_running() {
    let answer = vec![tile(1.0, (0, 0)); 3];
    let limits = |tiles| Limits {
        tiles,
        ..Limits::default()
    };
    let mut sink = Tiles {
        answer: Some(answer.clone()),
        ..Tiles::default()
    };
    run_tiles(&mut sink, limits(3)).expect("exactly the limit — the page runs");
    let mut sink = Tiles {
        answer: Some(answer),
        ..Tiles::default()
    };
    let error = run_tiles(&mut sink, limits(2)).expect_err("beyond the limit — an error");
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(sink.entered.is_empty(), "the tiles were not executed");
}

/// The initial `ca`, `CA` of the cell are from the sink's tile (the rule of gs mode, the entry
/// `tiling_inherit_alpha`); without them 1 (ISO 32000-2 §11.6.7), also at `ca`, `CA` < 1 of a
/// pattern fill.
#[test]
fn cell_alpha_comes_from_tile() {
    let mut inherit = tile(1.0, (0, 0));
    inherit.alpha = Some((0.5, 0.25));
    let mut sink = Tiles {
        answer: Some(vec![tile(1.0, (0, 0)), inherit]),
        ..Tiles::default()
    };
    let page = page_with(
        b"/G gs /Pattern cs /P scn 0 0 30 30 re f",
        b"<</Pattern <</P 5 0 R>> /ExtGState <</G <</ca 0.5 /CA 0.5>>>>>>",
    );
    run_on(&mut sink, Limits::default(), &page).expect("the page runs");
    assert_eq!(sink.alphas, vec![(1.0, 1.0), (0.5, 0.25)]);
}

/// The stroke of the same operator after the fill tiles: for `B`, `b` yes, for `f` and for a
/// pattern stroke no.
#[test]
fn then_stroke_marks_fill_and_stroke() {
    for (content, want) in [
        (&b"/Pattern cs /P scn 0 0 30 30 re B"[..], vec![true]),
        (b"/Pattern cs /P scn 0 0 30 30 re b", vec![true]),
        (b"/Pattern cs /P scn 0 0 30 30 re f", vec![false]),
        (b"/Pattern CS /P SCN 0 0 30 30 re S", vec![false]),
        (
            b"/Pattern cs /P scn /Pattern CS /P SCN 0 0 30 30 re B",
            vec![true, false],
        ),
    ] {
        let mut sink = Tiles {
            answer: Some(vec![tile(1.0, (0, 0))]),
            ..Tiles::default()
        };
        let outcome =
            run_on(&mut sink, Limits::default(), &page_of(content)).expect("the page runs");
        assert_eq!(sink.then, want, "{}", String::from_utf8_lossy(content));
        // A tiling pattern stroke is without the feature `stroke_pattern`.
        assert!(
            !outcome
                .features
                .contains(&ifpdf_content::Feature::StrokePattern)
        );
    }
}
