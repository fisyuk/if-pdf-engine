//! The sixth place of [`crate::mesh_families::EDGES`]: a pixel on a slope of the colour, where gs has
//! the colour of the same sheet beside the centre. The place is bounded here for each pixel: the
//! sheet goes on for a pixel around, the engine has the colour of the centre (ISO 32000-2,
//! 8.7.4.5.7), gs that of a point of the sheet no farther than [`Steep::reach`].
//!

use crate::common::{self, Pdf, Temp, cache, gs_ready, to_gsref};
use crate::mesh_families::{EDGES, find};
use crate::{A2, Case, Device, Expect, GS_LOCK, Job, all_cases, render_case};

/// A pixel at 72 ppi.
struct Steep {
    case: &'static str,
    pixel: (u32, u32),
    /// The patch that is seen there, the first is 0.
    patch: usize,
    /// About where its centre lies on the sheet that is seen, `(v, u)`.
    at: (f64, f64),
}

const fn steep(case: &'static str, pixel: (u32, u32), patch: usize, at: (f64, f64)) -> Steep {
    Steep {
        case,
        pixel,
        patch,
        at,
    }
}

/// `(v, u)` by `s398_exact.py`; the test finds the exact place from there.
const STEEP: &[Steep] = &[
    steep("с-018", (18, 79), 1, (0.8126, 0.0174)),
    steep("р11-lab-шире-сетка-6", (42, 31), 0, (0.6251, 0.5750)),
    steep("р11-lab-015", (50, 12), 1, (0.5292, 0.0150)),
    steep("р11-lab-015", (50, 13), 1, (0.5320, 0.0226)),
    steep("р11-lab-015", (51, 13), 1, (0.5810, 0.0239)),
    steep("р11-lab-015", (51, 14), 1, (0.5843, 0.0322)),
    steep("р11-lab-015", (54, 15), 1, (0.7553, 0.0527)),
    steep("р11-lab-015", (54, 17), 1, (0.7686, 0.0774)),
    steep("р11-lab-015", (51, 18), 1, (0.5937, 0.0674)),
    steep("р11-lab-015", (51, 19), 1, (0.5950, 0.0767)),
    steep("р11-lab-015", (52, 31), 1, (0.6060, 0.2110)),
    steep("р11-lab-015", RIDGE, 1, (0.8188, 0.2469)),
];

/// The one pixel where gs is farther off, on a ridge of the colour: 1.5 pixels.
const RIDGE: (u32, u32) = (55, 27);

/// The levels of 255 of the class, and those the engine may be off the exact colour (D7).
const DISPUTED: f64 = 13.0;
const RIGHT: f64 = 1.5;
/// The points around a centre: rays, and steps of a quarter of a pixel on each.
const RAYS: usize = 16;
const PIXEL: usize = 4;

impl Steep {
    fn ridge(&self) -> bool {
        self.pixel == RIDGE
    }

    /// How far from the centre the colour of gs may lie, in steps.
    fn reach(&self) -> usize {
        if self.ridge() { 6 } else { PIXEL / 2 }
    }
}

type Point = (f64, f64);

/// A type 6 patch: `P[v][u]` in points and the colours at `(v, u)` = 00, 01, 10, 11.
struct Patch {
    poles: [[Point; 4]; 4],
    colors: [Vec<f64>; 4],
}

/// The numbers after `key` in a dictionary, in an array or not.
fn numbers(dict: &str, key: &str) -> Vec<f64> {
    let rest = dict.split(key).nth(1).expect(key);
    let end = rest.find([']', '/', '>']).expect("the end of a value");
    let text = rest[..end].trim_start_matches([' ', '[']);
    text.split_whitespace()
        .map(|v| v.parse().expect("a number"))
        .collect()
}

/// The bytes of object `number`: its dictionary and its data.
fn object(pdf: &[u8], number: usize) -> (String, &[u8]) {
    let head = format!("\n{number} 0 obj\n");
    let body = &pdf[find(pdf, head.as_bytes()).expect("the object") + head.len()..];
    let at = find(body, b" >>\nstream\n").expect("a stream");
    let dict = String::from_utf8_lossy(&body[..at]).into_owned() + " >>";
    let length = numbers(&dict, "/Length ")[0] as usize;
    let data = &body[at + b" >>\nstream\n".len()..];
    (dict, &data[..length])
}

/// The patches of the shading of a page (object 5): Tables 83 and 84 of ISO 32000-2.
fn patches(pdf: &[u8]) -> Vec<Patch> {
    let (dict, data) = object(pdf, 5);
    assert!(dict.contains("/ShadingType 6 "), "{dict}");
    let width = |key| numbers(&dict, key)[0] as usize;
    let (bc, bk) = (width("/BitsPerCoordinate"), width("/BitsPerComponent"));
    let bf = width("/BitsPerFlag");
    let decode = numbers(&dict, "/Decode");
    let mut at = 0;
    let mut read = |n: usize| {
        let bits = (at..at + n).map(|k| u64::from(data[k / 8] >> (7 - k % 8) & 1));
        at += n;
        bits.fold(0, |v, bit| v << 1 | bit)
    };
    let part = |v: u64, n: usize, pair: usize| {
        let (lo, hi) = (decode[2 * pair], decode[2 * pair + 1]);
        lo + v as f64 * (hi - lo) / ((1u64 << n) - 1) as f64
    };
    let comps = decode.len() / 2 - 2;
    let mut out = Vec::new();
    let (mut ring, mut tints): (Vec<Point>, Vec<Vec<f64>>) = Default::default();
    let mut left = 8 * data.len();
    while left >= bf {
        let flag = (read(bf) & 3) as usize;
        let shared = usize::from(flag > 0);
        let mut next: Vec<Point> = Vec::new();
        let mut colors: Vec<Vec<f64>> = Vec::new();
        if flag > 0 {
            next.extend((0..4).map(|k| ring[(3 * flag + k) % 12]));
            colors.extend([tints[flag].clone(), tints[(flag + 1) % 4].clone()]);
        }
        for _ in next.len()..12 {
            next.push((part(read(bc), bc, 0), part(read(bc), bc, 1)));
        }
        for _ in colors.len()..4 {
            colors.push((0..comps).map(|k| part(read(bk), bk, 2 + k)).collect());
        }
        let used = bf + (12 - 4 * shared) * 2 * bc + (4 - 2 * shared) * comps * bk;
        let pad = used.next_multiple_of(8) - used;
        read(pad);
        left -= used + pad;
        (ring, tints) = (next, colors);
        // The corners of the stream: `(v, u)` = 00, 10, 11, 01.
        let [c00, c10, c11, c01] = [0, 1, 2, 3].map(|k| tints[k].clone());
        out.push(Patch {
            poles: poles(&ring),
            colors: [c00, c01, c10, c11],
        });
    }
    out
}

/// `P[v][u]` of the 12 points of the border, the inner ones by the formulas of 8.7.4.5.8.
fn poles(ring: &[Point]) -> [[Point; 4]; 4] {
    const PLACES: [(usize, usize); 12] = [
        (0, 0),
        (1, 0),
        (2, 0),
        (3, 0),
        (3, 1),
        (3, 2),
        (3, 3),
        (2, 3),
        (1, 3),
        (0, 3),
        (0, 2),
        (0, 1),
    ];
    let mut p = [[(0.0, 0.0); 4]; 4];
    for (&(v, u), &q) in PLACES.iter().zip(ring) {
        p[v][u] = q;
    }
    let edge = p;
    for (v, u) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
        let (a, b) = if v == 1 { (0, 3) } else { (3, 0) };
        let (c, d) = if u == 1 { (0, 3) } else { (3, 0) };
        let mix = |k: fn(Point) -> f64| {
            let e = |i: usize, j: usize| k(edge[i][j]);
            (-4.0 * e(a, c) + 6.0 * (e(a, u) + e(v, c)) - 2.0 * (e(a, d) + e(b, c))
                + 3.0 * (e(b, u) + e(v, d))
                - e(b, d))
                / 9.0
        };
        p[v][u] = (mix(|q| q.0), mix(|q| q.1));
    }
    p
}

impl Patch {
    /// The point of the surface and its derivatives by `v` and by `u`, at 72 ppi on a page of 100
    /// points: in pixels from the top.
    fn map(&self, (v, u): Point) -> [Point; 3] {
        let weights = |t: f64| {
            let s = 1.0 - t;
            [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
        };
        let slopes = |t: f64| {
            let s = 1.0 - t;
            [
                -3.0 * s * s,
                3.0 * s * s - 6.0 * s * t,
                6.0 * s * t - 3.0 * t * t,
                3.0 * t * t,
            ]
        };
        let sum = |a: [f64; 4], b: [f64; 4]| {
            let mut q = (0.0, 0.0);
            for (row, wv) in self.poles.iter().zip(a) {
                for (p, wu) in row.iter().zip(b) {
                    q.0 += wv * wu * p.0;
                    q.1 -= wv * wu * p.1;
                }
            }
            q
        };
        let (x, y) = sum(weights(v), weights(u));
        [
            (x, 100.0 + y),
            sum(slopes(v), weights(u)),
            sum(weights(v), slopes(u)),
        ]
    }

    /// The place of the point `to` on the sheet that goes on from `at`, and the sign of the map
    /// there: Newton's method.
    fn find(&self, mut at: Point, to: Point) -> Option<(Point, bool)> {
        for _ in 0..30 {
            let [q, dv, du] = self.map(at);
            let (ex, ey) = (to.0 - q.0, to.1 - q.1);
            let det = dv.0 * du.1 - dv.1 * du.0;
            if ex.hypot(ey) < 1e-9 {
                let on = |t: f64| (0.0..=1.0).contains(&t);
                return (on(at.0) && on(at.1)).then_some((at, det > 0.0));
            }
            at.0 += (ex * du.1 - ey * du.0) / det;
            at.1 += (ey * dv.0 - ex * dv.1) / det;
        }
        None
    }

    fn color(&self, (v, u): Point) -> Vec<f64> {
        let weights = [(1.0 - v) * (1.0 - u), (1.0 - v) * u, v * (1.0 - u), v * u];
        (0..self.colors[0].len())
            .map(|k| (weights.iter().zip(&self.colors).map(|(w, c)| w * c[k])).sum())
            .collect()
    }

    /// The numbers at the centre of the pixel, then those of the [`RAYS`] at each of the `steps`
    /// quarters of a pixel, all on one sheet.
    fn around(&self, row: &Steep, steps: usize) -> Vec<Vec<f64>> {
        let centre = (f64::from(row.pixel.0) + 0.5, f64::from(row.pixel.1) + 0.5);
        let (start, side) = self.find(row.at, centre).expect("the centre on the sheet");
        let off = (start.0 - row.at.0).hypot(start.1 - row.at.1);
        assert!(off < 1e-3, "{:?}: another sheet at {start:?}", row.pixel);
        let mut out = vec![self.color(start)];
        let mut places = [start; RAYS];
        for step in 1..=steps {
            for (ray, at) in places.iter_mut().enumerate() {
                let (sin, cos) = (ray as f64 * std::f64::consts::TAU / RAYS as f64).sin_cos();
                let far = step as f64 / PIXEL as f64;
                let to = (centre.0 + far * cos, centre.1 + far * sin);
                let (next, turn) = self.find(*at, to).expect("an edge of the sheet");
                // The same sheet: the map does not turn over, the place does not leap.
                let leap = (next.0 - at.0).hypot(next.1 - at.1);
                assert!(turn == side && leap < 0.1, "{:?}: a fold", row.pixel);
                *at = next;
                out.push(self.color(next));
            }
        }
        out
    }
}

/// The squares of a page of colours: `SIDE` points each, `ROW` in a row.
const SIDE: usize = 3;
const ROW: usize = 33;

/// The page of the colours `colors` in the space of the shading of `pdf`, through its function.
fn squares(pdf: &[u8], colors: &[Vec<f64>]) -> Vec<u8> {
    let (dict, _) = object(pdf, 5);
    let rest = dict.split("/ColorSpace ").nth(1).expect("a space");
    let space = rest
        .split(" /BitsPerCoordinate")
        .next()
        .expect("its value")
        .replace("6 0 R", "5 0 R");
    let call = dict.contains("/Function ").then(|| {
        // The functions of the case with a `/Function`: t → (sin 360t + 1) / 2, 0, t², 0, on the domain [0 1].
        let program = b"{ dup 360 mul sin 1 add 2 div exch dup mul 0 exch 0 }";
        assert!(find(pdf, program).is_some(), "another function");
        |t: f64| {
            let t = t.clamp(0.0, 1.0);
            vec![
                (t * std::f64::consts::TAU).sin() / 2.0 + 0.5,
                0.0,
                t * t,
                0.0,
            ]
        }
    });
    assert!(colors.len() <= ROW * ROW);
    let mut paint = String::from("/C0 cs");
    for (k, color) in colors.iter().enumerate() {
        let color = call.map_or_else(|| color.clone(), |f| f(color[0]));
        for v in color {
            paint += &format!(" {v:.7}");
        }
        let (x, y) = (SIDE * (k % ROW), SIDE * (k / ROW));
        paint += &format!(" scn {x} {y} {SIDE} {SIDE} re f");
    }
    let mut page = Pdf::new("0 0 100 100", &paint);
    page.resources = format!("/ColorSpace << /C0 {space} >>");
    page.bytes()
}

/// The levels of 255 of the pixel `(x, y)` on each plate, by the name of the plate.
fn levels(r: &gsref::Rendered, (x, y): (u32, u32)) -> Vec<(Vec<u8>, f64)> {
    let k = (y * r.width + x) as usize;
    let mut out: Vec<(Vec<u8>, f64)> = r
        .plates
        .iter()
        .map(|p| {
            let v = match &p.ink {
                gsref::Samples::U8(v) => f64::from(v[k]),
                gsref::Samples::U16(v) => f64::from(v[k]) / 257.0,
            };
            (p.name.clone(), v)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn far(a: &[(Vec<u8>, f64)], b: &[(Vec<u8>, f64)]) -> f64 {
    let names = |l: &[(Vec<u8>, f64)]| l.iter().map(|p| p.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(a), names(b), "the plates");
    (a.iter().zip(b)).fold(0.0, |m, (p, q)| f64::max(m, (p.1 - q.1).abs()))
}

/// The pixels of one case, on one device: the lines of what is wrong.
fn check(case: &Case, device: Device, rows: &[&Steep]) -> Vec<String> {
    let job = Job {
        case,
        device,
        ppi: 72,
        draft: false,
        a2: A2::Off,
    };
    let Expect::SmoothStandard { equivalent, .. } = &case.expect else {
        panic!("{}: not compared at /SM 0", case.name);
    };
    // The numbers of the page for gs: where a space cuts the corners, they are cut there.
    let shapes = patches(equivalent);
    let mut colors = Vec::new();
    let mut starts = Vec::new();
    for row in rows {
        starts.push(colors.len());
        colors.extend(shapes[row.patch].around(row, row.reach().max(PIXEL)));
    }
    let page = squares(equivalent, &colors);
    let dir = Temp::new("steep");
    let gs = |pdf: &[u8]| {
        let input = common::input(&dir.0, &case.name, pdf);
        common::shared::reference(&cache(), &input, &job.recipe(), &GS_LOCK)
            .expect("gs")
            .0
    };
    let own = |pdf: &[u8]| {
        let r = render_case(pdf, &job.options(), A2::Off).expect("the engine");
        to_gsref(&r.plates)
    };
    let (own_mesh, own_page) = (own(&case.pdf), own(&page));
    let (gs_mesh, gs_page) = (gs(equivalent), gs(&page));
    let square = |r: &gsref::Rendered, k: usize| {
        let (x, y) = (SIDE * (k % ROW) + 1, 100 - SIDE * (k / ROW) - 2);
        levels(r, (x as u32, y as u32))
    };
    let mut wrong = Vec::new();
    for (row, start) in rows.iter().zip(starts) {
        let mut claim = |holds: bool, what: String| {
            if !holds {
                let (x, y) = row.pixel;
                wrong.push(format!("{} {} ({x},{y}): {what}", case.name, device.name()));
            }
        };
        let seen = levels(&own_mesh, row.pixel);
        let theirs = levels(&gs_mesh, row.pixel);
        let off = far(&seen, &square(&own_page, start));
        claim(off <= RIGHT, format!("the engine {off:.1} off the exact"));
        let gap = far(&seen, &theirs);
        claim(gap > DISPUTED, format!("gs only {gap:.1} off the engine"));
        let centre = square(&gs_page, start);
        let around = |steps: usize| (start + 1..=start + steps * RAYS).map(|k| square(&gs_page, k));
        let slope = around(PIXEL).fold(0.0, |m, c| f64::max(m, far(&c, &centre)));
        claim(
            slope > DISPUTED || row.ridge(),
            format!("a slope of {slope:.1} levels a pixel"),
        );
        // The colour of gs is found: the nearest one has less than half the way from the centre's.
        let near = around(row.reach()).fold(f64::MAX, |m, c| f64::min(m, far(&c, &theirs)));
        let way = far(&centre, &theirs);
        claim(
            near <= way / 2.0,
            format!("the colour of gs, {way:.1} from the centre's, {near:.1} from the nearest"),
        );
    }
    wrong
}

#[test]
fn steep_pixels_have_gs_beside_the_centre() {
    if !gs_ready("steep_pixels_have_gs_beside_the_centre") {
        return;
    }
    let mut names: Vec<&str> = STEEP.iter().map(|row| row.case).collect();
    names.dedup();
    let mut wrong = Vec::new();
    let cases = all_cases();
    for name in names {
        let case = cases.iter().find(|c| c.name == name).expect(name);
        let listed = (EDGES.iter()).any(|(n, why)| *n == name && why.contains("on a steep slope"));
        assert!(listed, "{name}: the reason does not name the place");
        let rows: Vec<&Steep> = STEEP.iter().filter(|r| r.case == name).collect();
        for device in Device::ALL {
            wrong.extend(check(case, device, &rows));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
