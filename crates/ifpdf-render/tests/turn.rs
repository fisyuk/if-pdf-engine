//! A page drawn turned by an angle ([`Options::turn`]).

mod common;

#[path = "window/pages.rs"]
mod pages;

use std::fmt::Write;
use std::sync::Arc;

use common::*;
use ifpdf_render::{KeptDocument, Options, Plates, Samples, Window};
use pages::{IMAGES_RESOURCES, font_objects, images_objects};

/// A page whose content runs over all four edges of a box of 144 × 108 pt: a fill, a stroke, two
/// strokes of width 0, three images (of 8 bits, a stencil, one with `/SMask`), text, a shading by
/// `sh` and as a pattern, a tiling, a transparent object and one under a soft mask.
fn bleed() -> Pdf {
    let mut pdf = Pdf::new(
        "0 0 144 108",
        "0.2 0 0 0 k -20 -20 60 40 re f 9 w 0 0.8 0 0 K -10 60 m 160 70 l S \
         0 w 0 0 0 1 K -10 50 m 160 40 l S 20.5 -5 m 24 120 l S \
         q 60 0 0 30 100 90 cm /Im1 Do Q q 60 0 0 60 -30 80 cm /Im4 Do Q \
         q 40 0 0 40 120 -20 cm /Im5 Do Q \
         BT /F1 40 Tf 0.9 0 0 0 k -10 30 Td (Window) Tj ET \
         q 130 40 40 30 re W n /Sh sh Q \
         /Pattern cs /P scn 40 -10 50 40 re f /T scn 60 95 60 40 re f \
         q /G gs 0 0 0.9 0 k 30 80 60 60 re f Q q /M gs 0 0.6 0.9 0 k -20 0 40 140 re f Q",
    );
    let (fonts, more) = font_objects(12);
    pdf.resources = format!(
        "{IMAGES_RESOURCES} {fonts} /Shading << /Sh 14 0 R >> \
         /Pattern << /P << /PatternType 2 /Shading 14 0 R >> /T 15 0 R >> \
         /ExtGState << /G << /ca 0.5 /BM /Multiply >> \
         /M << /SMask << /S /Luminosity /G 16 0 R >> >> >>"
    );
    pdf.objects = images_objects();
    pdf.objects.extend(more);
    pdf.objects.extend([
        b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [40 0 160 90] /Extend [true true] \
          /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 1 >> >>"
            .to_vec(),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 7 7] /XStep 7.3 /YStep 7.1 \
             /Resources << >>",
            b"0 1 0 0 k 1 1 4 3 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [-50 -50 200 200] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"0.7 g -40 10 100 60 re f",
        ),
    ]);
    pdf
}

/// A turned page: its boxes in the user space, `/Rotate` (0 or 90), `/UserUnit`, and the render.
struct Case {
    media: [f64; 4],
    /// The box that clips the page: the CropBox, or the MediaBox where there is none.
    clip: [f64; 4],
    rotate: u16,
    unit: f64,
    turn: f64,
    ppi: u32,
    output_pixel: u8,
}

const PLAIN: Case = Case {
    media: [0.0, 0.0, 144.0, 108.0],
    clip: [0.0, 0.0, 144.0, 108.0],
    rotate: 0,
    unit: 1.0,
    turn: 0.3,
    ppi: 300,
    output_pixel: 1,
};

/// `m` before `n`.
fn mul(m: [f64; 6], n: [f64; 6]) -> [f64; 6] {
    let at = |x: f64, y: f64| [x * n[0] + y * n[2], x * n[1] + y * n[3]];
    let ([a, b], [c, d], [e, f]) = (at(m[0], m[1]), at(m[2], m[3]), at(m[4], m[5]));
    [a, b, c, d, e + n[4], f + n[5]]
}

fn numbers(values: &[f64]) -> String {
    let text: Vec<String> = values.iter().map(|v| format!("{v:.12}")).collect();
    text.join(" ")
}

impl Case {
    fn options(&self) -> Options {
        let mut options = Options::new(self.ppi);
        options.turn = self.turn;
        options.output_pixel = self.output_pixel;
        options.threads = 2;
        options
    }

    /// The page [`bleed`] with the boxes of the case.
    fn page(&self) -> Pdf {
        let mut pdf = bleed();
        let mut page = format!("/MediaBox [{}]", numbers(&self.media));
        if self.clip != self.media {
            write!(page, " /CropBox [{}]", numbers(&self.clip)).unwrap();
        }
        pdf.page = format!("{page} /Rotate {} /UserUnit {}", self.rotate, self.unit);
        pdf
    }

    /// The matrix from the user space to the page as seen, in points from its lower left corner,
    /// and the sides of that page.
    fn seen(&self) -> ([f64; 6], [f64; 2]) {
        let ([x0, y0, x1, y1], u) = (self.media, self.unit);
        let (w, h) = ((x1 - x0) * u, (y1 - y0) * u);
        match self.rotate {
            0 => ([u, 0.0, 0.0, u, -x0 * u, -y0 * u], [w, h]),
            // Clockwise: the left side of the box is seen at the top.
            90 => ([0.0, -u, u, 0.0, -y0 * u, x1 * u], [h, w]),
            other => panic!("/Rotate {other}"),
        }
    }

    /// The least x and y of the turned page box, by the formulas of [`Options::turn`].
    fn least(&self) -> [f64; 2] {
        let (_, [w, h]) = self.seen();
        let sin = self.turn.to_radians().sin();
        [(h * sin).min(0.0), (-w * sin).min(0.0)]
    }

    /// The page as one form, its `/Matrix` the turn, on an upright page of the size of `plates`.
    fn twin(&self, plates: &Plates) -> Pdf {
        let mut pdf = bleed();
        let (sin, cos) = self.turn.to_radians().sin_cos();
        let [left, bottom] = self.least();
        let turned = mul(self.seen().0, [cos, -sin, sin, cos, -left, -bottom]);
        let form = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{}] /Matrix [{}] /Resources << {} >>",
                numbers(&self.clip),
                numbers(&turned),
                pdf.resources
            ),
            &pdf.content,
        );
        pdf.objects.push(form);
        pdf.resources = format!("/XObject << /Page {} 0 R >>", 4 + pdf.objects.len());
        pdf.content = b"/Page Do".to_vec();
        let pt = |side: u32| f64::from(side) * 72.0 / f64::from(self.ppi);
        pdf.page = format!(
            "/MediaBox [0 0 {}]",
            numbers(&[pt(plates.width), pt(plates.height)])
        );
        pdf
    }

    /// The painted samples of `plates`, a part of a raster of `height` rows whose first pixel is
    /// `at`, in pixels that lie more than 0.01 pixel past a side of the turned clip box.
    fn outside(&self, plates: &Plates, at: [i32; 2], height: u32) -> usize {
        let (seen, _) = self.seen();
        let [x0, y0, x1, y1] = self.clip;
        // The clip box as seen: two opposite corners.
        let corner = |x: f64, y: f64| {
            [
                x * seen[0] + y * seen[2] + seen[4],
                x * seen[1] + y * seen[3] + seen[5],
            ]
        };
        let (p, q) = (corner(x0, y0), corner(x1, y1));
        let (sin, cos) = self.turn.to_radians().sin_cos();
        let [left, bottom] = self.least();
        let pt = 72.0 / f64::from(self.ppi);
        // A corner of a pixel turned back to the page as seen.
        let back = |x: i32, y: i32| {
            let x = f64::from(x) * pt + left;
            let y = (f64::from(height) - f64::from(y)) * pt + bottom;
            [x * cos - y * sin, x * sin + y * cos]
        };
        let past = |x: i32, y: i32| {
            let square = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| back(x + i, y + j));
            (0..2).any(|axis| {
                let (lo, hi) = (p[axis].min(q[axis]), p[axis].max(q[axis]));
                square.iter().all(|c| c[axis] < lo - 0.01 * pt)
                    || square.iter().all(|c| c[axis] > hi + 0.01 * pt)
            })
        };
        let planes = samples(plates);
        let mut found = 0;
        for (index, (y, x)) in (0..plates.height as i32)
            .flat_map(|y| (0..plates.width as i32).map(move |x| (y, x)))
            .enumerate()
        {
            if past(at[0] + x, at[1] + y) {
                found += planes.iter().filter(|plane| plane[index] > 0).count();
            }
        }
        found
    }
}

fn render(pdf: &Pdf, options: &Options) -> Plates {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let rendered = ifpdf_render::render(&doc, &page, options);
    rendered.unwrap_or_else(|e| panic!("render: {e}")).plates
}

/// The samples of every plate.
fn samples(plates: &Plates) -> Vec<&[u8]> {
    let planes = plates.planes.iter().map(|plane| match &plane.samples {
        Samples::U8(v) => v.as_slice(),
        Samples::U16(_) => panic!("8 bits asked"),
    });
    planes.collect()
}

/// T1: a turned page is the page of its raster's size with the page as a form, whose `/Matrix` is
/// the turn by the formulas of [`Options::turn`] and whose `/BBox` is the box that clips the page;
/// nothing lies past that box. The bound is for the last bit of the matrix.
#[test]
fn turned_page_is_its_turned_form() {
    let full = Case {
        media: [13.0, 7.0, 157.0, 115.0],
        clip: [25.0, 15.0, 149.0, 109.0],
        rotate: 90,
        unit: 1.5,
        turn: -30.0,
        ppi: 72,
        output_pixel: 4,
    };
    for (name, case) in [("the page box", PLAIN), ("the CropBox", full)] {
        let mut options = case.options();
        let page = render(&case.page(), &options);
        options.turn = 0.0;
        let form = render(&case.twin(&page), &options);
        assert_eq!(
            [page.width, page.height],
            [form.width, form.height],
            "{name}"
        );
        let (page_samples, form_samples) = (samples(&page), samples(&form));
        assert_eq!(page_samples.len(), form_samples.len(), "{name}");
        let differences = || {
            let planes = page_samples.iter().zip(&form_samples);
            planes.flat_map(|(a, b)| a.iter().zip(*b).map(|(a, b)| a.abs_diff(*b)))
        };
        let (any, more) = (
            differences().filter(|d| *d > 0).count(),
            differences().filter(|d| *d > 1).count(),
        );
        assert!(
            any <= 64 && more <= 8,
            "{name}: {any} differ, {more} by more"
        );
        assert_eq!(case.outside(&page, [0, 0], page.height), 0, "{name}");
    }
}

/// T2: windows of a turned page are its parts, one across a corner of the raster included; a rough
/// one paints nothing past the turned box.
#[test]
fn turned_windows_are_parts_of_the_page() {
    let case = Case {
        turn: -30.0,
        ppi: 100,
        ..PLAIN
    };
    let pdf = case.page();
    let whole = render(&pdf, &case.options());
    let (w, h) = (whole.width, whole.height);
    let (x, y) = (w / 2, h / 2);
    let windows = [
        (0, 0, x, y),
        (x as i32, 0, w - x, y),
        (0, y as i32, x, h - y),
        (x as i32, y as i32, w - x, h - y),
        (-20, h as i32 - 60, 90, 80),
    ];
    for (x, y, width, height) in windows {
        let mut options = case.options();
        options.window = Some(Window {
            x,
            y,
            width,
            height,
        });
        let part = render(&pdf, &options);
        for (part, whole) in samples(&part).iter().zip(samples(&whole)) {
            for (row, line) in (y..).zip(part.chunks(width as usize)) {
                for (column, sample) in (x..).zip(line) {
                    let inside = (0..w as i32).contains(&column) && (0..h as i32).contains(&row);
                    let want = if inside {
                        whole[row as usize * w as usize + column as usize]
                    } else {
                        0
                    };
                    assert_eq!(*sample, want, "{x} {y}: column {column}, row {row}");
                }
            }
        }
        options.rough_window = true;
        let rough = render(&pdf, &options);
        assert_eq!(case.outside(&rough, [x, y], h), 0, "{x} {y}: rough");
    }
}

/// T3: one store through the angles: every render is its fresh one, one census serves them all, and
/// a page record serves its own angle alone.
#[test]
fn a_store_through_the_turns() {
    let doc = Arc::new(open(&bleed().bytes()));
    let page = doc.page(1).expect("page 1").expect("page");
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    let calls = [
        (0.0, 0, 0),
        (0.3, 1, 0),
        (-30.0, 2, 0),
        (0.3, 2, 1),
        (0.0, 2, 2),
    ];
    for (call, (turn, census_hits, page_hits)) in calls.into_iter().enumerate() {
        let mut options = Options::new(100);
        options.turn = turn;
        options.window = Some(Window {
            x: 20,
            y: 24,
            width: 100,
            height: 70,
        });
        let text = |options: &Options| {
            let rendered = ifpdf_render::render(&doc, &page, options).expect("render");
            format!("{rendered:?}")
        };
        let fresh = text(&options);
        options.kept = Some(kept.clone());
        assert!(text(&options) == fresh, "call {call}, {turn} degrees");
        let stats = kept.stats();
        assert_eq!(
            (stats.census_hits, stats.page_hits),
            (census_hits, page_hits),
            "call {call}, {turn} degrees"
        );
    }
}

/// T5: a small window of a large turned page builds a clip in its own rows: `Spent::memory` stays
/// near that of the page without the clip, at each reader of the page's box that shows in it.
#[test]
fn a_turned_window_holds_its_rows() {
    const PPI: u32 = 4608;
    let mut bars = String::new();
    for x in (0..576).step_by(16) {
        let (a, b, c) = (x + 3, x + 11, x + 8);
        write!(bars, "{x} 0 m {a} 576 l {b} 576 l {c} 0 l h ").unwrap();
    }
    bars.push_str("W n ");
    let mut lines = "BT /F1 40 Tf 7 Tr ".to_string();
    for y in (8..568).step_by(40) {
        write!(lines, "1 0 0 1 4 {y} Tm (WindowWindow) Tj ").unwrap();
    }
    lines.push_str("ET ");
    let fill = "0 1 0 0 k 0 0 576 576 re f";
    let glyph = "0 1 0 0 k BT /T3 0.2 Tf 1 0 0 1 230 230 Tm (a) Tj ET";
    // The clip, what it holds, `rough_window`, and a painted point in the middle of the window.
    let cases = [
        ("bars", bars.as_str(), fill, false, [293.0, 288.0]),
        ("rough bars", &bars, fill, true, [293.0, 288.0]),
        ("rough text clip", &lines, fill, true, [57.0, 294.0]),
        ("glyph under bars", &bars, glyph, false, [230.0, 230.0]),
    ];
    for (name, clip, paint, rough, [x, y]) in cases {
        let memory = |content: &str| {
            let mut pdf = Pdf::new("0 0 576 576", content);
            let (fonts, objects) = font_objects(5);
            pdf.resources = fonts.replace("/Font <<", "/Font << /T3 7 0 R");
            pdf.objects = objects;
            pdf.objects.extend([
                b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                  /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 97 /LastChar 97 /Widths [1000] \
                  /Encoding << /Type /Encoding /Differences [97 /a] >> \
                  /CharProcs << /a 8 0 R >> /Resources << >> >>"
                    .to_vec(),
                stream("", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
            ]);
            let doc = open(&pdf.bytes());
            let page = doc.page(1).expect("page 1").expect("page");
            let mut options = Options::new(PPI);
            options.turn = 30.0;
            options.threads = 2;
            options.rough_window = rough;
            let geometry = ifpdf_render::geometry(&page, &options).expect("geometry");
            let m = geometry.value.device;
            let middle = [x * m[0] + y * m[2] + m[4], x * m[1] + y * m[3] + m[5]];
            options.window = Some(Window {
                x: middle[0] as i32 - 64,
                y: middle[1] as i32 - 64,
                width: 128,
                height: 128,
            });
            let (rendered, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
            let plates = rendered.unwrap_or_else(|e| panic!("{name}: {e}")).plates;
            let painted = samples(&plates).concat().iter().any(|v| *v > 0);
            assert!(painted, "{name}: the window holds paint");
            spent.memory
        };
        let (clipped, plain) = (memory(&format!("{clip}{paint}")), memory(paint));
        assert!(
            clipped * 2 <= plain * 3,
            "{name}: {clipped} bytes, {plain} without the clip"
        );
    }
}
