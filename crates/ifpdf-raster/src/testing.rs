//
//

use crate::clip::clip;
use crate::fill::{Coverage, Fill, Rule, fill};
use crate::guard::Frame;
use crate::limits::{Error, Limits, Need};
use crate::path::Path;
use crate::region::{Area, Builder, PixelRect, Runs};

/// A page [0 0 side side] at `ppi` by §1.2, §1.3: the raster W × H, the initial matrix [r 0 0 −r 0
/// H], the default clip — the whole raster (§1.6, the height fraction is not ½).
pub(crate) struct Page {
    pub(crate) matrix: [f32; 6],
    pub(crate) width: u32,
    pub(crate) height: u32,
}

pub(crate) fn page(ppi: u32, side: f64) -> Page {
    let w = f64::from(side as f32);
    let n = (w * f64::from(ppi) / 72.0 + 0.5).floor() as u32;
    let r = (f64::from(ppi) / 72.0) as f32;
    Page {
        matrix: [r, 0.0, 0.0, -r, 0.0, n as f32],
        width: n,
        height: n,
    }
}

impl Page {
    pub(crate) fn clip(&self) -> Area {
        Area::Rect(PixelRect {
            x0: 0,
            y0: 0,
            x1: self.width as i32,
            y1: self.height as i32,
        })
    }

    pub(crate) fn frame(&self) -> Frame {
        Frame::new(self.width, self.height).unwrap()
    }
}

/// A real number from the stream by §1.1: the integer part — 32 bits, the fraction — the quotient
/// of two `f32` with one rounding at the step 10·n + digit, the sum in `f32`.
pub(crate) fn gs_number(token: &str) -> f64 {
    let Some((int, frac)) = token.split_once('.') else {
        return token.parse::<i64>().unwrap() as f64;
    };
    let negative = int.starts_with('-');
    let int = int.trim_start_matches(['-', '+']);
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = 10f32.mul_add(n, f32::from(digit - b'0'));
        d *= 10.0;
    }
    let v = whole as f32 + n / d;
    f64::from(if negative { -v } else { v })
}

/// A path from stream operators (`m l c v y h re`) and the rule of the last `f`, `f*`, `W`, `W*`;
/// `n` does nothing.
pub(crate) fn parse(page: &Page, content: &str) -> (Path, Rule) {
    let mut path = Path::new(page.matrix);
    let mut stack: Vec<f64> = Vec::new();
    let mut current = (0.0, 0.0);
    let mut rule = Rule::NonZero;
    for token in content.split_whitespace() {
        let mut take = |n: usize| stack.split_off(stack.len() - n);
        match token {
            "m" => {
                let a = take(2);
                current = (a[0], a[1]);
                path.move_to(a[0], a[1]);
            }
            "l" => {
                let a = take(2);
                current = (a[0], a[1]);
                path.line_to(a[0], a[1]);
            }
            "c" => {
                let a = take(6);
                current = (a[4], a[5]);
                path.curve_to(a[0], a[1], a[2], a[3], a[4], a[5]);
            }
            "v" => {
                let a = take(4);
                path.curve_to(current.0, current.1, a[0], a[1], a[2], a[3]);
                current = (a[2], a[3]);
            }
            "y" => {
                let a = take(4);
                path.curve_to(a[0], a[1], a[2], a[3], a[2], a[3]);
                current = (a[2], a[3]);
            }
            "re" => {
                let a = take(4);
                current = (a[0], a[1]);
                path.rect(a[0], a[1], a[2], a[3]);
            }
            "h" => path.close(),
            "f" | "W" => rule = Rule::NonZero,
            "f*" | "W*" => rule = Rule::EvenOdd,
            "n" => {}
            number => stack.push(gs_number(number)),
        }
    }
    (path, rule)
}

/// A whole page: the content pieces up to `n` are clips (`W n`, `W* n`) in order, the rest is a
/// fill inside them with flatness 1.
pub(crate) fn render(page: &Page, content: &str) -> Runs {
    let frame = page.frame();
    let limits = Limits::default();
    let mut area = page.clip();
    let mut part = String::new();
    for token in content.split_whitespace() {
        part.push_str(token);
        part.push(' ');
        if token == "n" {
            let (path, rule) = parse(page, &part);
            if let Some((next, _)) = clip(&area, &path, rule, 1.0, &frame, &limits).unwrap() {
                area = next;
            }
            part.clear();
        }
    }
    let (path, rule) = parse(page, &part);
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &area,
        frame: &frame,
        limits: &limits,
    };
    fill(&path, &f).unwrap().0
}

//
pub(crate) fn gs_rows(text: &str) -> Runs {
    let mut b = Builder::new(0);
    for row in text.split(';').filter(|s| !s.is_empty()) {
        let (r, spans) = row.split_once(':').unwrap();
        let mut spans: Vec<(i64, i64)> = spans
            .split(',')
            .map(|s| {
                let (a, z) = s.split_once('-').unwrap();
                (a.parse().unwrap(), z.parse().unwrap())
            })
            .collect();
        b.row(r.parse().unwrap(), &mut spans);
    }
    b.finish()
}

/// Rows r0…r1 and columns inclusive.
pub(crate) type Part<'a> = (i32, i32, &'a [(i64, i64)]);

pub(crate) fn rows(parts: &[Part<'_>]) -> Runs {
    let mut b = Builder::new(0);
    for &(r0, r1, cols) in parts {
        for r in r0..=r1 {
            let mut spans: Vec<(i64, i64)> = cols.iter().map(|&(a, z)| (a, z + 1)).collect();
            b.row(r, &mut spans);
        }
    }
    b.finish()
}

/// The pixel count, the rows and columns of the box inclusive.
pub(crate) type Summary = (u64, (i32, i32), (i32, i32));

pub(crate) fn count_and_box(runs: &Runs) -> Summary {
    let b = runs.bounds().unwrap_or(PixelRect {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    });
    (runs.count(), (b.y0, b.y1 - 1), (b.x0, b.x1 - 1))
}

pub(crate) const CIRCLE: &str = "50 10 m 72.09 10 90 27.91 90 50 c 90 72.09 72.09 90 50 90 c \
                      27.91 90 10 72.09 10 50 c 10 27.91 27.91 10 50 10 c";

/// T-need-raster: a walk `go` under the limits of work and memory it is given yields its answer
/// and work, and its need. Run without limits it yields its need; under limits at the need it
/// passes with the same answer and work; one less in a kind refuses in that kind. Returns the
/// need.
pub(crate) fn need_holds<T: std::fmt::Debug + PartialEq>(
    go: impl Fn(u64, u64) -> Result<(T, Need), Error>,
) -> Need {
    let (free, need) = go(u64::MAX, u64::MAX).expect("the walk without limits");
    assert!(need.work > 0 && need.memory > 0, "{need:?}");
    let (at, again) = go(need.work, need.memory).expect("the walk at its need");
    assert_eq!(at, free, "the walk at its need");
    assert_eq!(again, need);
    for (kind, work, memory) in [
        ("work", need.work - 1, u64::MAX),
        ("memory", u64::MAX, need.memory - 1),
    ] {
        match go(work, memory) {
            Err(Error::Limit { what, .. }) => assert_eq!(what, kind, "{need:?}"),
            Ok(_) => panic!("{kind} at need − 1 passed: {need:?}"),
        }
    }
    need
}
