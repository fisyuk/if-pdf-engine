//! The marks entry [`ifpdf_raster::stroke_marks`] hands out the pieces and thin segments the
//! stroker paints. The reference is the stroker's own recording of the same stroke painted
//! ([`recorded`] around [`stroke_area`]): no PDF, no render, no fill of the marks.

use ifpdf_raster::stroke::record::{Element, Mark, recorded};
use ifpdf_raster::{
    Area, Cap, Dash, Frame, Gradient, Join, Limits, Path, PixelRect, Stroke, StrokeLimits,
    StrokeWork, Variant, stroke_area,
};

const SIDE: i32 = 100;

/// A path in device pixels (the identity matrix) through `points`.
fn polyline(points: &[(f64, f64)]) -> Path {
    let mut p = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    p.move_to(points[0].0, points[0].1);
    for q in &points[1..] {
        p.line_to(q.0, q.1);
    }
    p
}

/// The curve of the crate's window test, a cubic with an S-turn.
fn curve() -> Path {
    let mut p = polyline(&[(4.2, 40.1)]);
    p.curve_to(10.0, -12.0, 40.0, 60.0, 44.3, 6.7);
    p
}

/// A closed subpath whose curve starts with `P1 = P0`: its vertices from a curve carry a
/// contour 'under the join' (§7.3).
fn closed_curve() -> Path {
    let mut p = polyline(&[(2.0, 19.0)]);
    p.curve_to(2.0, 19.0, 2.5, 18.0, 6.0, 44.0);
    p.line_to(30.0, 40.0);
    p.close();
    p
}

/// The marks of `stroke_area` for the stroke, recorded.
fn painted(path: &Path, s: &Stroke<'_>) -> Vec<Mark> {
    let ((), marks) = recorded(|| {
        stroke_area(
            path,
            s,
            &mut Gradient::default(),
            &mut StrokeWork::default(),
        )
        .unwrap();
    });
    marks
}

/// The marks of the entry in `window`.
fn entry(path: &Path, s: &Stroke<'_>, window: Option<[i64; 4]>) -> Vec<Mark> {
    let mut got = Vec::new();
    ifpdf_raster::stroke_marks(
        path,
        s,
        window,
        None,
        &mut StrokeWork::default(),
        &mut |m| {
            got.push(m);
            Ok(())
        },
    )
    .unwrap();
    got
}

/// The box of a mark in `fixed`: a piece's contour points with the control points, a thin
/// segment's ends.
fn bounds(mark: &Mark) -> Option<[i64; 4]> {
    let points: Vec<(i64, i64)> = match mark {
        Mark::Piece(contours) => contours
            .iter()
            .flat_map(|c| {
                std::iter::once(c.start).chain(c.items.iter().flat_map(|e| match *e {
                    Element::Line(p) => vec![p],
                    Element::Curve(a, b, c) => vec![a, b, c],
                }))
            })
            .collect(),
        Mark::Thin(a, b) => vec![*a, *b],
    };
    points.iter().fold(None, |f, &(x, y)| {
        Some(match f {
            None => [x, y, x, y],
            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
        })
    })
}

#[test]
fn stroke_marks() {
    let clip = Area::Rect(PixelRect {
        x0: 0,
        y0: 0,
        x1: SIDE,
        y1: SIDE,
    });
    let frame = Frame::new(SIDE as u32, SIDE as u32).unwrap();
    let (fill_limits, limits) = (Limits::default(), StrokeLimits::default());
    let base = Stroke {
        width: 6.0,
        cap: Cap::Butt,
        join: Join::Miter,
        miter: 10.0,
        dash: None,
        adjust: false,
        gs_adjust: false,
        gs: false,
        glyph: false,
        output_pixel: 1,
        grid: None,
        flatness: 1.0,
        variant: Variant::Opaque,
        reflected: true,
        clip: &clip,
        frame: &frame,
        fill_limits: &fill_limits,
        limits: &limits,
    };
    let zigzag = polyline(&[(10.0, 10.0), (50.0, 30.0), (20.0, 60.0), (70.0, 80.0)]);
    let line = polyline(&[(10.0, 50.0), (80.0, 55.0)]);
    let dash = Dash {
        array: &[5.0, 3.0],
        phase: 1.5,
    };
    let dashed = Stroke {
        width: 2.0,
        cap: Cap::Round,
        join: Join::Round,
        dash: Some(dash),
        ..base
    };
    let cases = [
        ("miter join", zigzag.clone(), base),
        (
            "round join",
            zigzag.clone(),
            Stroke {
                join: Join::Round,
                ..base
            },
        ),
        (
            "bevel join",
            zigzag.clone(),
            Stroke {
                join: Join::Bevel,
                ..base
            },
        ),
        ("butt cap", line.clone(), Stroke { width: 8.0, ..base }),
        (
            "round cap",
            line.clone(),
            Stroke {
                width: 8.0,
                cap: Cap::Round,
                ..base
            },
        ),
        (
            "square cap",
            line,
            Stroke {
                width: 8.0,
                cap: Cap::Square,
                ..base
            },
        ),
        ("dashed curve", curve(), dashed),
        (
            "curve",
            closed_curve(),
            Stroke {
                width: 10.0,
                join: Join::Round,
                ..base
            },
        ),
        ("width 0", zigzag, Stroke { width: 0.0, ..base }),
    ];
    for (name, path, s) in &cases {
        let whole = painted(path, s);
        assert!(!whole.is_empty(), "{name}: no marks recorded");
        if *name == "curve" {
            let under = |m: &Mark| matches!(m, Mark::Piece(c) if c.len() == 2);
            assert!(whole.iter().any(under), "{name}: no contour under a join");
        }
        assert_eq!(entry(path, s, None), whole, "{name}");
    }
    // A window over part of the dashed curve: a band of columns 20 to 35 px, in `fixed`.
    let path = curve();
    let whole = painted(&path, &dashed);
    let window = [20 * 256, 0, 35 * 256, i64::from(SIDE) * 256];
    let meets = |m: &&Mark| {
        bounds(m).is_some_and(|b| {
            b[0] <= window[2] && window[0] <= b[2] && b[1] <= window[3] && window[1] <= b[3]
        })
    };
    let expected: Vec<Mark> = whole.iter().filter(meets).cloned().collect();
    assert!(
        !expected.is_empty() && expected.len() < whole.len(),
        "the window cuts the curve: {} of {}",
        expected.len(),
        whole.len()
    );
    assert_eq!(entry(&path, &dashed, Some(window)), expected);
}
