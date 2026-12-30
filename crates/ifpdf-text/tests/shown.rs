//! `Options::shown` and `Options::shown_within`. Every page is built here; expected shares come
//! from each case's construction, partial ones from a 200 × 200 sampling of the glyph's area
//! against the case's own shapes (±0.02).
#[path = "../../ifpdf-content/tests/names/mod.rs"]
mod names;

use ifpdf_model::{Bytes, Document};
use ifpdf_text::{Error, Options, PageText, Rect, page_text};

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";

fn fixture(name: &str) -> Vec<u8> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-font/tests/fixtures/");
    std::fs::read(format!("{folder}{name}")).expect("fixture")
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

fn file(catalog: &str, page: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        (
            1,
            format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        ),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        ),
        (4, stream("", content.as_bytes())),
    ];
    objects.extend((10..).zip(rest.iter().cloned()));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = String::from("xref\n0 1\n0000000000 65535 f \n");
    for (number, body) in &objects {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let at = out.len();
    let size = 10 + rest.len();
    out.extend_from_slice(
        format!("{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
    Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("a document")
}

fn simple(attributes: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let page = format!(
        "/MediaBox [0 0 300 300] /Resources << /Font << /F {HELVETICA} >> \
         /XObject << /X 10 0 R >> >> {attributes}"
    );
    file("", &page, content, rest)
}

type Quad = [[f64; 2]; 4];

fn call(doc: &Document, options: &Options) -> Result<PageText, Error> {
    let page = doc.page(1).expect("page 1").expect("page");
    page_text(doc, &page, options)
}

fn shown_on() -> Options {
    let mut options = Options::default();
    options.shown = true;
    options
}

fn quad_box(q: &Quad) -> [f64; 4] {
    let xs = q.iter().map(|p| p[0]);
    let ys = q.iter().map(|p| p[1]);
    [
        xs.clone().fold(f64::INFINITY, f64::min),
        ys.clone().fold(f64::INFINITY, f64::min),
        xs.fold(f64::NEG_INFINITY, f64::max),
        ys.fold(f64::NEG_INFINITY, f64::max),
    ]
}

/// The share of a 200 × 200 grid of points over the quad for which `shows` holds.
fn sampled(q: &Quad, shows: &dyn Fn([f64; 2]) -> bool) -> f64 {
    let [p0, p1, _, p3] = *q;
    let (u, v) = (
        [p1[0] - p0[0], p1[1] - p0[1]],
        [p3[0] - p0[0], p3[1] - p0[1]],
    );
    let mut count = 0;
    for i in 0..200 {
        for j in 0..200 {
            let (s, t) = ((i as f64 + 0.5) / 200.0, (j as f64 + 0.5) / 200.0);
            let p = [p0[0] + s * u[0] + t * v[0], p0[1] + s * u[1] + t * v[1]];
            if shows(p) {
                count += 1;
            }
        }
    }
    f64::from(count) / 40_000.0
}

/// A circle of four cubics around `(x, y)` of radius `r`, as content.
fn circle(x: f64, y: f64, r: f64) -> String {
    let k = 0.552_284_749_8 * r;
    format!(
        "{} {y} m {} {} {} {} {x} {} c {} {} {} {} {} {y} c {} {} {} {} {x} {} c {} {} {} {} {} {y} c h",
        x + r,
        x + r,
        y + k,
        x + k,
        y + r,
        y + r,
        x - k,
        y + r,
        x - r,
        y + k,
        x - r,
        x - r,
        y - k,
        x - k,
        y - r,
        y - r,
        x + k,
        y - r,
        x + r,
        y - k,
        x + r,
    )
}

fn re(b: [f64; 4]) -> String {
    format!("{} {} {} {} re", b[0], b[1], b[2] - b[0], b[3] - b[1])
}

fn in_box(b: [f64; 4], p: [f64; 2]) -> bool {
    b[0] <= p[0] && p[0] <= b[2] && b[1] <= p[1] && p[1] <= b[3]
}

/// A square of half-side `h` turned by (cos 0.8, sin 0.6) around `c`, as content and as a test.
fn turned(c: [f64; 2], h: f64) -> (String, impl Fn([f64; 2]) -> bool) {
    let content = format!(
        "q 1 g 0.8 0.6 -0.6 0.8 {} {} cm {} {} {} {} re f Q",
        c[0],
        c[1],
        -h,
        -h,
        2.0 * h,
        2.0 * h
    );
    let inside = move |p: [f64; 2]| {
        let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
        (0.8 * dx + 0.6 * dy).abs() <= h && (-0.6 * dx + 0.8 * dy).abs() <= h
    };
    (content, inside)
}

/// The run of the T1 pages: three glyphs `H` of Helvetica at 12 pt, 6 pt apart; `{TR}` is its
/// mode.
const RUN: &str = "BT /F 12 Tf 6 Tc 8 20 Td {TR} (HHH) Tj ET";

/// What a T1 row expects of a glyph.
#[derive(Clone, Copy, Debug)]
enum X {
    Share(f64, bool),
    /// The sampled share of the row's `shows`, and `unsure`.
    Sampled(bool),
    Nil,
}

struct Row {
    name: &'static str,
    /// The page content, `{RUN}` the run, `{TR}` its mode.
    content: String,
    /// The run's own mode (an operator or nothing).
    mode: &'static str,
    /// The cover inside the forms and appearances of the page.
    cover: String,
    annots: &'static str,
    /// By run in list order, by glyph.
    expect: Vec<Vec<X>>,
    shows: Box<dyn Fn([f64; 2]) -> bool>,
}

/// The objects of every T1 page, numbered from 10; the forms carry `run` and `cover`.
fn objects(run: &str, cover: &str, b: [f64; 4]) -> (String, Vec<Vec<u8>>) {
    let resources = format!(
        "<< /Font << /F {HELVETICA} /T3 29 0 R >> /Properties << /Off 10 0 R >> \
         /ColorSpace << /CSp [/Pattern /DeviceGray] >> \
         /Pattern << /Pc 11 0 R /Psh 12 0 R /Pu 26 0 R /Ptc 28 0 R >> \
         /XObject << /Fg 13 0 R /Fb 14 0 R /Frb 15 0 R /Fk 16 0 R /Im 17 0 R /ImS 18 0 R \
         /Imk 20 0 R /Fc 27 0 R >> \
         /ExtGState << /GS0 << /ca 0 >> /GSS0 << /CA 0 >> /GSh << /ca 0.5 >> \
         /GSm << /BM /Multiply >> /GSo << /op true >> /GSop << /op true /OPM 1 >> \
         /GSsm << /SMask << /Type /Mask /S /Luminosity /G 22 0 R >> >> \
         /GSma << /SMask << /Type /Mask /S /Luminosity /G 21 0 R >> >> \
         /GSmr << /SMask << /Type /Mask /S /Luminosity /G 22 0 R >> >> \
         /GSmt << /SMask << /Type /Mask /S /Luminosity /G 21 0 R /TR << /FunctionType 2 \
         /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >> >>"
    );
    let form = |group: &str, content: String| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 60 60] {group} /Resources {resources}"
            ),
            content.as_bytes(),
        )
    };
    let group = "/Group << /S /Transparency >>";
    let mask = |bbox: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox {bbox} \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            b"1 g 0 0 60 60 re f",
        )
    };
    let image = |extra: &str, data: &[u8]| {
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 2 /Height 2 {extra}"),
            data,
        )
    };
    let gray = "/ColorSpace /DeviceGray /BitsPerComponent 8";
    let annot = |extra: &str| {
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [{} {} {} {}] /F 4 /AP << /N 24 0 R >> {extra} >>",
            b[0], b[1], b[2], b[3]
        )
        .into_bytes()
    };
    let objects = vec![
        b"<< /Type /OCG /Name (Off) >>".to_vec(),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
             /Resources << >>",
            b"0 g 0 0 2 2 re f",
        ),
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray \
           /Coords [0 0 60 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [1] \
           /N 1 >> >> >>"
            .to_vec(),
        form(group, run.to_owned()),
        form(group, cover.to_owned()),
        form(group, format!("{run} {cover}")),
        form(
            "/Group << /S /Transparency /K true >>",
            format!("{run} /GSh gs {cover}"),
        ),
        image(gray, &[255; 4]),
        image(&format!("{gray} /SMask 19 0 R"), &[255; 4]),
        image(gray, &[128; 4]),
        image("/ImageMask true /BitsPerComponent 1", &[0, 0]),
        mask("[0 45 60 60]"),
        mask("[0 0 60 60]"),
        annot(""),
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{} {} {} {}]",
                b[0], b[1], b[2], b[3]
            ),
            cover.as_bytes(),
        ),
        annot("/CA 0.4"),
        stream(
            &format!(
                "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 60 60] /XStep 100 \
                 /YStep 100 /Resources {resources}"
            ),
            format!("BT /F 12 Tf 8 45 Td (H) Tj ET /Fc Do {} f", re(b)).as_bytes(),
        ),
        form("", String::from("0 0 1 1 re f")),
        stream(
            &format!(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 60 60] /XStep 100 \
                 /YStep 100 /Resources {resources}"
            ),
            b"BT /F 12 Tf 8 45 Td (H) Tj ET",
        ),
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
           /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 30 0 R >> \
           /Encoding << /Differences [72 /a] >> /FirstChar 72 /LastChar 72 /Widths [1000] \
           /Resources << >> >>"
            .to_vec(),
        stream("", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
    ];
    (resources, objects)
}

fn t1_page(row: &Row, mode: &str) -> Document {
    let run = RUN.replace("{TR}", mode);
    let cover = row.cover.clone();
    let (_, quads) = base();
    let b = cover_box(&quads, 0, 2);
    let (resources, rest) = objects(&run, &cover, b);
    let content = row.content.replace("{RUN}", &run);
    let page = format!(
        "/MediaBox [0 0 60 60] /Resources {resources} {}",
        row.annots
    );
    let catalog = "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>";
    file(catalog, &page, &content, &rest)
}

/// The quads of the T1 run, from the run alone.
fn base() -> (PageText, Vec<Quad>) {
    let row = Row {
        name: "base",
        content: String::from("{RUN}"),
        mode: "",
        cover: String::new(),
        annots: "",
        expect: Vec::new(),
        shows: Box::new(|_| true),
    };
    let run = RUN.replace("{TR}", "");
    let (resources, rest) = objects(&run, "", [0.0, 0.0, 1.0, 1.0]);
    let page = format!("/MediaBox [0 0 60 60] /Resources {resources}");
    let doc = file("", &page, &row.content.replace("{RUN}", &run), &rest);
    let list = call(&doc, &Options::default()).expect("a list");
    let quads = list.runs[0]
        .glyphs
        .iter()
        .map(|glyph| glyph.quad.expect("a quad"))
        .collect();
    (list, quads)
}

/// The box around glyphs `from` to `to`, grown by 3 pt.
fn cover_box(quads: &[Quad], from: usize, to: usize) -> [f64; 4] {
    let (a, z) = (quad_box(&quads[from]), quad_box(&quads[to]));
    [
        a[0] - 3.0,
        a[1].min(z[1]) - 3.0,
        z[2] + 3.0,
        a[3].max(z[3]) + 3.0,
    ]
}

fn rows() -> Vec<Row> {
    let (_, quads) = base();
    let g: Vec<[f64; 4]> = quads.iter().map(quad_box).collect();
    let all = cover_box(&quads, 0, 2);
    let white = |b: [f64; 4]| format!("q 1 g {} f Q", re(b));
    let ones = |unsure: bool| vec![vec![X::Share(1.0, unsure); 3]];
    let zeros = || vec![vec![X::Share(0.0, false); 3]];
    let always = || -> Box<dyn Fn([f64; 2]) -> bool> { Box::new(|_| true) };
    let row = |name, content: String, mode, expect| Row {
        name,
        content,
        mode,
        cover: white(all),
        annots: "",
        expect,
        shows: always(),
    };
    let mut rows = Vec::new();
    rows.push(row("alone", String::from("{RUN}"), "0 Tr", ones(false)));
    rows.push(row(
        "mode 2, a tiling pattern fill",
        String::from("/Pattern cs /Pc scn 0 G {RUN}"),
        "2 Tr",
        ones(false),
    ));
    let half2 = (g[1][0] + g[1][2]) / 2.0;
    let left = [all[0], all[1], half2, all[3]];
    rows.push(Row {
        shows: Box::new(move |p| !in_box(left, p)),
        expect: vec![vec![
            X::Share(0.0, false),
            X::Sampled(false),
            X::Share(1.0, false),
        ]],
        ..row(
            "a white box after",
            format!("{{RUN}} {}", white(left)),
            "",
            vec![],
        )
    });
    rows.push(row(
        "the box before",
        format!("{} {{RUN}}", white(left)),
        "",
        ones(false),
    ));
    let lower = [all[0], all[1], all[2], (g[0][1] + g[0][3]) / 2.0];
    rows.push(Row {
        shows: Box::new(move |p| !in_box(lower, p)),
        expect: vec![vec![X::Sampled(false); 3]],
        ..row(
            "hidden and empty shows before",
            format!(
                "/OC /Off BDC BT /F 12 Tf 8 45 Td (HH) Tj ET EMC BT /F 12 Tf () Tj ET {{RUN}} {}",
                white(lower)
            ),
            "",
            vec![],
        )
    });
    let c1 = [(g[0][0] + g[0][2]) / 2.0, (g[0][1] + g[0][3]) / 2.0];
    let (box1, in1) = turned(c1, 10.0);
    rows.push(Row {
        shows: Box::new(move |p| !in1(p)),
        expect: vec![vec![
            X::Share(0.0, false),
            X::Sampled(false),
            X::Share(1.0, false),
        ]],
        ..row("a turned box", format!("{{RUN}} {box1}"), "", vec![])
    });
    let clip1 = [g[0][0] - 3.0, g[0][1] - 3.0, g[0][2] + 3.0, g[0][3] + 3.0];
    rows.push(row(
        "a rectangle clip",
        format!("q {} W n {{RUN}} Q", re(clip1)),
        "",
        vec![vec![
            X::Share(1.0, false),
            X::Share(0.0, false),
            X::Share(0.0, false),
        ]],
    ));
    let c2 = [g[1][2], (g[1][1] + g[1][3]) / 2.0];
    rows.push(Row {
        shows: Box::new(move |p| {
            let (dx, dy) = (p[0] - c2[0], p[1] - c2[1]);
            dx * dx + dy * dy <= 16.0
        }),
        expect: vec![vec![
            X::Share(0.0, false),
            X::Sampled(false),
            X::Share(0.0, false),
        ]],
        ..row(
            "a circle clip",
            format!("q {} W n {{RUN}} Q", circle(c2[0], c2[1], 4.0)),
            "",
            vec![],
        )
    });
    rows.push(row("mode 3", String::from("{RUN}"), "3 Tr", zeros()));
    rows.push(row("mode 7", String::from("q {RUN} Q"), "7 Tr", zeros()));
    rows.push(row(
        "mode 4",
        String::from("q {RUN} Q"),
        "4 Tr",
        ones(false),
    ));
    rows.push(row("ca 0", String::from("/GS0 gs {RUN}"), "", zeros()));
    rows.push(row(
        "CA 0 in mode 1",
        String::from("/GSS0 gs {RUN}"),
        "1 Tr",
        zeros(),
    ));
    rows.push(row(
        "mode 2 at ca 0",
        String::from("/GS0 gs {RUN}"),
        "2 Tr",
        ones(false),
    ));
    rows.push(row(
        "a group under ca 0",
        String::from("/GS0 gs /Fg Do"),
        "",
        zeros(),
    ));
    for (name, set, unsure) in [
        ("a cover at ca 0.5", "/GSh gs", false),
        ("a cover in Multiply", "/GSm gs", true),
        ("a cover under overprint", "/GSo gs", true),
        ("a cover in a shading pattern", "/Pattern cs /Psh scn", true),
        ("a cover under a soft mask", "/GSsm gs", true),
    ] {
        rows.push(row(
            name,
            format!("{{RUN}} q {set} {} f Q", re(all)),
            "",
            ones(unsure),
        ));
    }
    let mid = (all[1] + all[3]) / 2.0;
    rows.push(row(
        "a white stroke",
        format!(
            "{{RUN}} q 1 G 10 w {} {mid} m {} {mid} l S Q",
            all[0], all[2]
        ),
        "",
        ones(true),
    ));
    let place = format!(
        "{} 0 0 {} {} {} cm",
        all[2] - all[0],
        all[3] - all[1],
        all[0],
        all[1]
    );
    rows.push(row(
        "an opaque image",
        format!("{{RUN}} q {place} /Im Do Q"),
        "",
        zeros(),
    ));
    rows.push(row(
        "an image with /SMask",
        format!("{{RUN}} q {place} /ImS Do Q"),
        "",
        ones(true),
    ));
    rows.push(row(
        "an image mask",
        format!("{{RUN}} q 1 g {place} /Imk Do Q"),
        "",
        ones(true),
    ));
    rows.push(row(
        "a box in a group",
        String::from("{RUN} /Fb Do"),
        "",
        zeros(),
    ));
    rows.push(row(
        "a box in a group at ca 0.5",
        String::from("{RUN} /GSh gs /Fb Do"),
        "",
        ones(false),
    ));
    rows.push(row(
        "run and box in a group at ca 0.5",
        String::from("/GSh gs /Frb Do"),
        "",
        zeros(),
    ));
    rows.push(row(
        "a knockout group",
        String::from("/Fk Do"),
        "",
        ones(true),
    ));
    rows.push(row(
        "a mask away",
        String::from("/GSma gs {RUN}"),
        "",
        zeros(),
    ));
    rows.push(row(
        "a mask around",
        String::from("/GSmr gs {RUN}"),
        "",
        ones(true),
    ));
    rows.push(row(
        "a mask away with /TR",
        String::from("/GSmt gs {RUN}"),
        "",
        ones(true),
    ));
    rows.push(row(
        "a box on an OFF layer",
        format!("{{RUN}} /OC /Off BDC {} EMC", white(all)),
        "",
        ones(false),
    ));
    rows.push(Row {
        annots: "/Annots [23 0 R]",
        ..row("an annotation", String::from("{RUN}"), "", zeros())
    });
    rows.push(Row {
        annots: "/Annots [25 0 R]",
        ..row(
            "an annotation at /CA 0.4",
            String::from("{RUN}"),
            "",
            ones(true),
        )
    });
    rows.push(Row {
        expect: vec![vec![X::Share(1.0, false); 3], vec![X::Nil]],
        ..row(
            "an uncoloured cell",
            String::from("{RUN} /CSp cs 1 /Pu scn 0 50 60 10 re f"),
            "",
            vec![],
        )
    });
    rows.push(row(
        "own white under overprint",
        String::from("/GSop gs 0 0 0 0 k {RUN}"),
        "",
        ones(true),
    ));
    rows.push(row(
        "a Type 3 run and a cell run",
        String::from("{RUN} BT /T3 12 Tf 8 40 Td (H) Tj ET /Pattern cs /Ptc scn 0 50 60 10 re f"),
        "3 Tr",
        vec![vec![X::Share(0.0, false); 3], vec![X::Nil], vec![X::Nil]],
    ));
    rows
}

/// The judged run of a T1 page and what its glyphs show.
fn check(row: &Row, list: &PageText) {
    let name = row.name;
    assert_eq!(list.runs.len(), row.expect.len(), "{name}: runs");
    for (run, expect) in list.runs.iter().zip(&row.expect) {
        assert_eq!(run.glyphs.len(), expect.len(), "{name}: glyphs");
        for (glyph, x) in run.glyphs.iter().zip(expect) {
            let found = glyph.shown.map(|s| (f64::from(s.share), s.unsure));
            match *x {
                X::Nil => assert_eq!(found, None, "{name}"),
                X::Share(share, unsure) => {
                    let (got, sure) = found.unwrap_or_else(|| panic!("{name}: not judged"));
                    assert!(
                        (got - share).abs() < 1e-6,
                        "{name}: share {got}, not {share}"
                    );
                    assert_eq!(sure, unsure, "{name}: unsure");
                }
                X::Sampled(unsure) => {
                    let (got, sure) = found.unwrap_or_else(|| panic!("{name}: not judged"));
                    let quad = glyph.quad.expect("a quad");
                    let want = sampled(&quad, &*row.shows);
                    assert!(
                        (got - want).abs() <= 0.02,
                        "{name}: share {got}, sampled {want}"
                    );
                    assert_eq!(sure, unsure, "{name}: unsure");
                }
            }
        }
    }
}

#[test]
fn classes() {
    for row in rows() {
        let doc = t1_page(&row, row.mode);
        let list = call(&doc, &shown_on()).unwrap_or_else(|e| panic!("{}: {e}", row.name));
        check(&row, &list);
    }
}

/// The plates of a render at 72 ppi, and the matrix to its pixels.
fn render(doc: &Document) -> (Vec<Vec<u16>>, [f64; 6], [usize; 2]) {
    let page = doc.page(1).expect("page 1").expect("page");
    let options = ifpdf_render::Options::new(72);
    let device = ifpdf_render::geometry(&page, &options)
        .expect("geometry")
        .value
        .device;
    let plates = ifpdf_render::render(doc, &page, &options)
        .expect("a render")
        .plates;
    let planes = plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(v) => v.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(v) => v.clone(),
        })
        .collect();
    (
        planes,
        device,
        [plates.width as usize, plates.height as usize],
    )
}

#[test]
fn shown_agrees_with_render() {
    let mut rendered = 0;
    for row in rows() {
        let decided = row.expect.iter().flatten().all(|x| match x {
            X::Share(share, unsure) => !unsure && (*share == 0.0 || *share == 1.0),
            X::Nil => true,
            X::Sampled(_) => false,
        });
        if !decided || matches!(row.mode, "3 Tr" | "7 Tr") {
            continue;
        }
        let built = t1_page(&row, row.mode);
        let list = call(&built, &shown_on()).expect("a list");
        let off = if matches!(row.mode, "4 Tr" | "5 Tr" | "6 Tr") {
            "7 Tr"
        } else {
            "3 Tr"
        };
        let (a, device, [width, height]) = render(&built);
        let (b, _, _) = render(&t1_page(&row, off));
        rendered += 1;
        let differs = |p: usize| a.iter().zip(&b).any(|(x, y)| x.get(p) != y.get(p));
        for run in &list.runs {
            let judged: Vec<_> = run
                .glyphs
                .iter()
                .filter_map(|g| Some((g.shown?, g.quad?)))
                .collect();
            if judged.is_empty() {
                continue;
            }
            if judged.iter().all(|(s, _)| s.share == 0.0) {
                assert!(
                    (0..width * height).all(|p| !differs(p)),
                    "{}: hidden by the test, painted by the render",
                    row.name
                );
                continue;
            }
            for (s, quad) in judged.iter().filter(|(s, _)| s.share == 1.0) {
                let [a, b, c, d, e, f] = device;
                let corners = quad.map(|[x, y]| [a * x + c * y + e, b * x + d * y + f]);
                let bx = quad_box(&corners);
                let mut found = false;
                for y in (bx[1].max(0.0) as usize)..(bx[3].min(height as f64) as usize) {
                    for x in (bx[0].max(0.0) as usize)..(bx[2].min(width as f64) as usize) {
                        found |= differs(y * width + x);
                    }
                }
                assert!(
                    found,
                    "{}: shown by the test ({s:?}), not by the render",
                    row.name
                );
            }
        }
    }
    assert!(rendered >= 15, "{rendered} pages rendered");
}

/// A list without `shown`: what `shown` and `shown_work` add, taken out.
fn without_shown(mut list: PageText) -> PageText {
    for glyph in list.runs.iter_mut().flat_map(|run| run.glyphs.iter_mut()) {
        glyph.shown = None;
    }
    list.shown_work = 0;
    list
}

#[test]
fn flag_off_and_list_unchanged() {
    let mut docs: Vec<Document> = rows().iter().map(|row| t1_page(row, row.mode)).collect();
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Font << /F {HELVETICA} >> >>"
        ),
        b"BT /F 12 Tf 10 10 Td (Hi) Tj ET",
    );
    docs.push(simple("", "/X Do 1 0 0 1 50 50 cm /X Do", &[form]));
    let ap = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Font << /F {HELVETICA} >> >>"
        ),
        b"BT /F 12 Tf 10 10 Td (Note) Tj ET",
    );
    let annot = b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 12 0 R >> >>";
    docs.push(simple(
        "/Annots [11 0 R]",
        "",
        &[b"<< >>".to_vec(), annot.to_vec(), ap],
    ));
    // The next two pages are where the walks' `substitute_type1` and `font_matrix` answers differ.
    // They guard only: the list's origins and quads take the exact chain, so a leak of either
    // answer from the follower leaves the list as it is.
    docs.push(simple("", "BT /F 12 Tf 10 10 Td (Helvetica) Tj ET", &[]));
    let t1 = [
        b"<< /Type /Font /Subtype /Type1 /BaseFont /PdfeTestT1 /FirstChar 65 /LastChar 66 \
           /Widths [600 700] /FontDescriptor 11 0 R >>"
            .to_vec(),
        b"<< /Type /FontDescriptor /FontName /PdfeTestT1 /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile 12 0 R >>"
            .to_vec(),
        stream("", &fixture("t1-matrix.pfb")),
    ];
    let page = "/MediaBox [0 0 300 300] /Resources << /Font << /F 10 0 R >> >>";
    docs.push(file("", page, "BT /F 20 Tf 10 10 Td (ABAB) Tj ET", &t1));
    for (at, doc) in docs.iter().enumerate() {
        let plain = call(doc, &Options::default()).expect("a list");
        assert!(
            plain
                .runs
                .iter()
                .flat_map(|run| &run.glyphs)
                .all(|g| g.shown.is_none())
        );
        assert_eq!(plain.shown_work, 0);
        let judged = call(doc, &shown_on()).expect("a list");
        assert_eq!(without_shown(judged), plain, "page {at}");
    }
}

/// `n` one-glyph runs on a 600 × 600 page, each half under its own turned white box.
fn halves(n: usize) -> Document {
    let mut content = String::new();
    for k in 0..n {
        let (x, y) = (20.0 + 50.0 * (k % 10) as f64, 20.0 + 50.0 * (k / 10) as f64);
        content.push_str(&format!("BT /F 12 Tf {x} {y} Td (H) Tj ET\n"));
        let (cover, _) = turned([x + 4.0, y], 4.0);
        content.push_str(&cover);
        content.push('\n');
    }
    let page = format!("/MediaBox [0 0 600 600] /Resources << /Font << /F {HELVETICA} >> >>");
    file("", &page, &content, &[])
}

fn shown_warnings(list: &PageText) -> Vec<String> {
    list.warnings
        .iter()
        .filter(|w| w.code == "text.shown")
        .map(|w| w.text.clone())
        .collect()
}

#[test]
fn budget_prefix() {
    let doc = halves(50);
    let mut options = shown_on();
    options.limits.shown = u64::MAX;
    let whole = call(&doc, &options).expect("a list");
    let shares: Vec<_> = whole.runs.iter().map(|run| run.glyphs[0].shown).collect();
    assert!(shares.iter().all(Option::is_some));
    assert!(shown_warnings(&whole).is_empty());
    options.limits.shown = 1;
    let none = call(&doc, &options).expect("a list");
    assert!(none.runs.iter().all(|run| run.glyphs[0].shown.is_none()));
    assert_eq!(shown_warnings(&none).len(), 1);
    options.limits.shown = whole.shown_work / 2;
    let half = call(&doc, &options).expect("a list");
    let found: Vec<_> = half.runs.iter().map(|run| run.glyphs[0].shown).collect();
    let judged = found.iter().take_while(|s| s.is_some()).count();
    assert!(judged > 0 && judged < 50, "{judged} judged");
    assert_eq!(found[..judged], shares[..judged]);
    assert!(found[judged..].iter().all(Option::is_none));
    let warnings = shown_warnings(&half);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains(&format!("{} of 50 glyphs not judged", 50 - judged)),
        "{warnings:?}"
    );
}

#[test]
fn region() {
    let a: String = "H".repeat(20);
    let mut content =
        format!("BT /F 12 Tf 8 100 Td ({a}) Tj ET BT /F 12 Tf 6 Tc 200 100 Td (HHHH) Tj ET\n");
    let page = format!("/MediaBox [0 0 300 300] /Resources << /Font << /F {HELVETICA} >> >>");
    let quads = {
        let list = call(&file("", &page, &content, &[]), &Options::default()).expect("a list");
        let quads: Vec<Vec<Quad>> = list
            .runs
            .iter()
            .map(|run| run.glyphs.iter().map(|g| g.quad.expect("a quad")).collect())
            .collect();
        quads
    };
    for quad in &quads[0] {
        let b = quad_box(quad);
        let (cover, _) = turned([(b[0] + b[2]) / 2.0, b[1]], 4.0);
        content.push_str(&cover);
    }
    let g3 = quad_box(&quads[1][2]);
    let mid = (g3[0] + g3[2]) / 2.0;
    let cover3 = [mid, g3[1] - 3.0, g3[2] + 3.0, g3[3] + 3.0];
    content.push_str(&format!("q 1 g {} f Q", re(cover3)));
    let doc = file("", &page, &content, &[]);
    let whole = call(&doc, &shown_on()).expect("a list");
    let b1 = quad_box(&quads[1][0]);
    let r = Rect {
        left: b1[0] - 1.0,
        bottom: b1[1] - 1.0,
        right: cover3[0] - 2.0,
        top: b1[3] + 1.0,
    };
    let mut options = shown_on();
    options.shown_within = Some(r);
    let banded = call(&doc, &options).expect("a list");
    assert!(banded.runs[0].glyphs.iter().all(|g| g.shown.is_none()));
    assert!(banded.runs[1].glyphs[3].shown.is_none());
    for k in 0..3 {
        let (x, y) = (
            banded.runs[1].glyphs[k].shown,
            whole.runs[1].glyphs[k].shown,
        );
        let (x, y) = (x.expect("judged"), y.expect("judged"));
        assert!(
            (x.share - y.share).abs() <= 1e-6 && x.unsure == y.unsure,
            "glyph {k}"
        );
    }
    let want = sampled(&quads[1][2], &|p| !in_box(cover3, p));
    let got = f64::from(banded.runs[1].glyphs[2].shown.expect("judged").share);
    assert!(
        (got - want).abs() <= 0.02 && got < 1.0,
        "{got} against {want}"
    );
    assert!(shown_warnings(&banded).is_empty());
    assert!(
        banded.shown_work < whole.shown_work / 2,
        "{} {}",
        banded.shown_work,
        whole.shown_work
    );
    let top = (b1[0] + b1[2]) / 2.0;
    options.shown_within = Some(Rect {
        left: top,
        bottom: b1[3],
        right: top,
        top: b1[3],
    });
    let point = call(&doc, &options).expect("a list");
    let judged: Vec<_> = point
        .runs
        .iter()
        .flat_map(|run| &run.glyphs)
        .filter_map(|g| g.shown)
        .collect();
    assert_eq!(judged.len(), 1);
    assert_eq!(judged[0].share, 1.0);
    let swapped = Rect {
        left: r.right,
        right: r.left,
        ..r
    };
    options.shown_within = Some(swapped);
    assert_eq!(
        call(&doc, &options)
            .map(|_| ())
            .expect_err("swapped")
            .code(),
        "text.options"
    );
    options.shown_within = Some(Rect {
        left: f64::NAN,
        ..r
    });
    assert_eq!(
        call(&doc, &options).map(|_| ()).expect_err("NaN").code(),
        "text.options"
    );
    let mut off = Options::default();
    off.shown_within = Some(swapped);
    let list = call(&doc, &off).expect("the flag off reads no region");
    assert!(
        list.runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .all(|g| g.shown.is_none())
    );
}

/// The one `text.shown` warning of a list, which must name `code`.
fn one_warning(list: &PageText, code: &str) {
    let warnings = shown_warnings(list);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(code), "{warnings:?}");
}

/// The caller's geometry limits reach the test. A page of six paints under `objects` 2, and a
/// glyph under a circle clip, whose flattening makes more than one point, under `flattened` 1:
/// every glyph `None` and one `text.shown` warning naming `geometry.limit`. The default limits
/// judge both pages.
#[test]
fn caller_geometry_limits() {
    let doc = halves(3);
    let mut options = shown_on();
    let whole = call(&doc, &options).expect("a list");
    assert!(whole.runs.iter().all(|run| run.glyphs[0].shown.is_some()));
    options.limits.geometry.objects = 2;
    let cut = call(&doc, &options).expect("a list");
    assert!(cut.runs.iter().all(|run| run.glyphs[0].shown.is_none()));
    one_warning(&cut, "geometry.limit");

    let content = format!(
        "q {} W n BT /F 12 Tf 96 96 Td (H) Tj ET Q",
        circle(100.0, 100.0, 5.0)
    );
    let doc = simple("", &content, &[]);
    let mut options = shown_on();
    let whole = call(&doc, &options).expect("a list");
    assert!(whole.runs[0].glyphs[0].shown.is_some());
    assert!(shown_warnings(&whole).is_empty());
    options.limits.geometry.flattened = 1;
    let cut = call(&doc, &options).expect("a list");
    assert_eq!(cut.runs[0].glyphs[0].shown, None);
    one_warning(&cut, "geometry.limit");
}

/// Each glyph's scan of the covers is charged. One run of `N` glyphs, then a white 1 × 1 box in
/// each of the `N - 1` gaps between their quads: every box lies in the run's working box and
/// meets no glyph, so every share stays 1, and each glyph's scan visits every box: at least `N
/// (N - 1)` units. A budget of half that stops the test, with one `text.shown` warning naming
/// the budget.
#[test]
fn cover_scan_is_charged() {
    const N: usize = 100;
    let page = format!("/MediaBox [0 0 1600 100] /Resources << /Font << /F {HELVETICA} >> >>");
    let run = format!("BT /F 12 Tf 6 Tc 20 50 Td ({}) Tj ET\n", "H".repeat(N));
    let alone = call(&file("", &page, &run, &[]), &shown_on()).expect("a list");
    let boxes: Vec<[f64; 4]> = alone.runs[0]
        .glyphs
        .iter()
        .map(|glyph| quad_box(&glyph.quad.expect("a quad")))
        .collect();
    assert_eq!(boxes.len(), N);
    let mut content = run;
    for pair in boxes.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!(b[0] - a[2] > 2.0, "a gap of {}", b[0] - a[2]);
        let (x, y) = ((a[2] + b[0]) / 2.0, (a[1] + a[3]) / 2.0);
        content.push_str(&format!(
            "1 g {} f\n",
            re([x - 0.5, y - 0.5, x + 0.5, y + 0.5])
        ));
    }
    let doc = file("", &page, &content, &[]);
    let mut options = shown_on();
    options.limits.shown = u64::MAX;
    let whole = call(&doc, &options).expect("a list");
    let visits = (N * (N - 1)) as u64;
    assert!(whole.shown_work >= visits, "{} units", whole.shown_work);
    for glyph in &whole.runs[0].glyphs {
        let shown = glyph.shown.expect("judged");
        assert_eq!((shown.share, shown.unsure), (1.0, false));
    }
    options.limits.shown = visits / 2;
    let half = call(&doc, &options).expect("a list");
    assert!(
        half.runs[0]
            .glyphs
            .iter()
            .any(|glyph| glyph.shown.is_none())
    );
    one_warning(&half, "budget");
}

/// Each run's walk up its clip chain is charged. A chain of `D` rectangle clips, each holding
/// the page, then `R` one-glyph runs apart from each other: each run's region walks the whole
/// chain, so the work is at least `R D` units while every share stays 1. A budget of half that
/// stops the test, with one `text.shown` warning naming the budget.
#[test]
fn clip_chain_is_charged() {
    const D: usize = 1000;
    const R: usize = 100;
    let page = format!("/MediaBox [0 0 1000 1000] /Resources << /Font << /F {HELVETICA} >> >>");
    let mut content = String::new();
    for k in 0..D {
        content.push_str(&format!("{} 0 {} 1000 re W n\n", -(k as i64), 1000 + 2 * k));
    }
    for k in 0..R {
        let (x, y) = (20 + 90 * (k % 10), 20 + 90 * (k / 10));
        content.push_str(&format!("BT /F 12 Tf {x} {y} Td (H) Tj ET\n"));
    }
    let doc = file("", &page, &content, &[]);
    let mut options = shown_on();
    options.limits.shown = u64::MAX;
    let whole = call(&doc, &options).expect("a list");
    assert_eq!(whole.runs.len(), R);
    let walked = (R * D) as u64;
    assert!(whole.shown_work >= walked, "{} units", whole.shown_work);
    for run in &whole.runs {
        let shown = run.glyphs[0].shown.expect("judged");
        assert_eq!((shown.share, shown.unsure), (1.0, false));
    }
    options.limits.shown = walked / 2;
    let half = call(&doc, &options).expect("a list");
    assert!(half.runs.iter().any(|run| run.glyphs[0].shown.is_none()));
    one_warning(&half, "budget");
}

/// The group frames the test keeps are capped at `geometry.objects`. A coloured tiling cell,
/// which stores no form record, draws a group form ten times; the page then has two objects (the
/// patterned box and a run) and eleven group frames. Under `objects` 4 every glyph is `None`,
/// with one `text.shown` warning naming `geometry.limit`; under the default the run is judged.
///
#[test]
fn group_frames_capped() {
    let page = format!(
        "/MediaBox [0 0 300 300] /Resources << /Font << /F {HELVETICA} >> \
         /Pattern << /P 10 0 R >> >>"
    );
    let content = "/Pattern cs /P scn 200 200 40 40 re f BT /F 12 Tf 20 20 Td (H) Tj ET";
    let cell = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
         /Resources << /XObject << /G 11 0 R >> >>",
        "/G Do ".repeat(10).as_bytes(),
    );
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 4 4] /Group << /S /Transparency >>",
        b"0 0 1 1 re f",
    );
    let doc = file("", &page, content, &[cell, form]);
    let mut options = shown_on();
    let whole = call(&doc, &options).expect("a list");
    assert!(whole.runs[0].glyphs[0].shown.is_some());
    assert!(shown_warnings(&whole).is_empty());
    options.limits.geometry.objects = 4;
    let capped = call(&doc, &options).expect("a list");
    assert_eq!(capped.runs[0].glyphs[0].shown, None);
    one_warning(&capped, "geometry.limit");
}

/// A run, then `D` group forms holding a white page-size box drawn by the last: nested one in
/// the other when `nested`, else one after the other at the page's level.
fn chain_page(nested: bool) -> Document {
    const D: usize = 50;
    let form = |k: usize| {
        let (resources, content) = match (nested, k + 1 < D) {
            (_, false) => (String::new(), "1 g 0 0 300 300 re f"),
            (true, true) => (format!("/XObject << /G {} 0 R >>", 11 + k), "/G Do"),
            (false, true) => (String::new(), ""),
        };
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 300 300] \
                 /Group << /S /Transparency >> /Resources << {resources} >>"
            ),
            content.as_bytes(),
        )
    };
    let forms: Vec<Vec<u8>> = (0..D).map(form).collect();
    let run = "BT /F 12 Tf 20 20 Td (H) Tj ET";
    let (names, content) = if nested {
        (String::from("/G 10 0 R"), format!("{run} /G Do"))
    } else {
        let names = (0..D).map(|k| format!("/G{k} {} 0 R", 10 + k));
        let draws = (0..D).map(|k| format!("/G{k} Do"));
        (
            names.collect::<Vec<_>>().join(" "),
            format!("{run} {}", draws.collect::<Vec<_>>().join(" ")),
        )
    };
    let page = format!(
        "/MediaBox [0 0 300 300] /Resources << /Font << /F {HELVETICA} >> \
         /XObject << {names} >> >>"
    );
    file("", &page, &content, &forms)
}

/// The group-chain walk of a cover is charged. The same box, forms and run, with the box's
/// group 50 frames deep (nested) or one frame deep (siblings): the walk from the box's group
/// out to the glyph's costs at least one unit a frame, so the nested page takes at least 49
/// more units, and the siblings' work as budget stops it.
#[test]
fn group_chain_is_charged() {
    let mut options = shown_on();
    options.limits.shown = u64::MAX;
    let flat = call(&chain_page(false), &options).expect("a list");
    let deep = call(&chain_page(true), &options).expect("a list");
    let hidden = |list: &PageText| list.runs[0].glyphs[0].shown.map(|s| s.share);
    assert_eq!(hidden(&flat), Some(0.0));
    assert_eq!(hidden(&deep), Some(0.0));
    assert!(
        deep.shown_work >= flat.shown_work + 49,
        "{} against {}",
        deep.shown_work,
        flat.shown_work
    );
    options.limits.shown = flat.shown_work;
    assert_eq!(
        hidden(&call(&chain_page(false), &options).expect("a list")),
        Some(0.0)
    );
    let stopped = call(&chain_page(true), &options).expect("a list");
    assert_eq!(stopped.runs[0].glyphs[0].shown, None);
    one_warning(&stopped, "budget");
}

/// The box of the quad of a glyph `H` of Helvetica at 100 pt drawn at (20, 40) on a page of
/// 300 × 300, and the run that draws it.
fn big_glyph() -> ([f64; 4], &'static str) {
    let run = "BT /F 100 Tf 20 40 Td (H) Tj ET\n";
    let alone = call(&simple("", run, &[]), &shown_on()).expect("a list");
    (
        quad_box(&alone.runs[0].glyphs[0].quad.expect("a quad")),
        run,
    )
}

/// The crossings among the covers of a glyph are charged before the difference. Thirty white
/// horizontal and thirty white vertical bars 0.4 pt wide across a glyph, in one fill (`one`) or
/// in sixty: the same area, so the same share. In one fill the crossings among the bars are
/// counted by the fill's own normalisation; in sixty the union of the covers counts the same
/// crossings, and its input costs more, so the sixty fills take no less work. The one fill's work
/// as budget stops the test on the sixty.
#[test]
fn crossing_covers_are_charged() {
    const N: usize = 30;
    let (b, run) = big_glyph();
    let bars: Vec<[f64; 4]> = (0..N)
        .flat_map(|k| {
            let t = (k as f64 + 0.5) / N as f64;
            let (x, y) = (b[0] + t * (b[2] - b[0]), b[1] + t * (b[3] - b[1]));
            [
                [b[0] - 2.0, y - 0.2, b[2] + 2.0, y + 0.2],
                [x - 0.2, b[1] - 2.0, x + 0.2, b[3] + 2.0],
            ]
        })
        .collect();
    let page = |one: bool| {
        let fills: Vec<String> = bars.iter().map(|bar| re(*bar)).collect();
        let covers = if one {
            format!("1 g {} f", fills.join(" "))
        } else {
            fills.iter().map(|bar| format!("1 g {bar} f\n")).collect()
        };
        simple("", &format!("{run}{covers}"), &[])
    };
    let mut options = shown_on();
    options.limits.shown = u64::MAX;
    let one = call(&page(true), &options).expect("a list");
    let many = call(&page(false), &options).expect("a list");
    let share = |list: &PageText| list.runs[0].glyphs[0].shown.expect("judged").share;
    assert!((share(&one) - share(&many)).abs() < 1e-4);
    assert!(share(&one) > 0.0 && share(&one) < 1.0);
    assert!(
        many.shown_work >= one.shown_work,
        "{} against {}",
        many.shown_work,
        one.shown_work
    );
    options.limits.shown = one.shown_work;
    let stopped = call(&page(false), &options).expect("a list");
    assert_eq!(stopped.runs[0].glyphs[0].shown, None);
    one_warning(&stopped, "budget");
}

/// The covers of one glyph are capped: 4,097 white boxes of 0.2 pt, apart, within a glyph's
/// box stop the test without a budget, with one `text.shown` warning naming
/// `geometry.limit`.
#[test]
fn covers_per_glyph_capped() {
    const COVERS: usize = 4096 + 1;
    let (b, run) = big_glyph();
    let (columns, rows) = (65, 64);
    assert!(columns * rows >= COVERS);
    let mut content = String::from(run);
    content.push_str("1 g\n");
    for k in 0..COVERS {
        let x = b[0] + (b[2] - b[0]) * ((k % columns) as f64 + 0.5) / columns as f64;
        let y = b[1] + (b[3] - b[1]) * ((k / columns) as f64 + 0.5) / rows as f64;
        content.push_str(&format!("{} f\n", re([x - 0.1, y - 0.1, x + 0.1, y + 0.1])));
    }
    let mut options = shown_on();
    options.limits.shown = u64::MAX;
    let capped = call(&simple("", &content, &[]), &options).expect("a list");
    assert_eq!(capped.runs[0].glyphs[0].shown, None);
    one_warning(&capped, "geometry.limit");
    assert!(shown_warnings(&capped)[0].contains("covers of one glyph"));
}

/// Text in a font with an unknown `/Encoding` name and a `/ToUnicode` reads the same with `shown`
/// on, where the geometry walk follows. Catches the pair answering for its follower: the text of
/// the render's stand-in, Helvetica.
#[test]
fn unknown_cmap_reads_the_same_with_shown_on() {
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /T def \
                 /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange \
                 1 beginbfchar <4849> <0057> endbfchar endcmap end end";
    let font = b"<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding /Foo-H \
                 /ToUnicode 11 0 R /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 \
                 /BaseFont /PdfeTest /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) \
                 /Supplement 0 >> >>] >>";
    let doc = file(
        "",
        "/MediaBox [0 0 300 300] /Resources << /Font << /F 10 0 R >> >>",
        "BT /F 40 Tf 30 50 Td (HI) Tj ET",
        &[font.to_vec(), stream("", cmap)],
    );
    let read = |options: &Options| {
        let page = call(&doc, options).expect("the text");
        let runs: Vec<String> = page.runs.iter().map(|run| run.text.clone()).collect();
        let fonts: Vec<String> = page.fonts.iter().map(|font| format!("{font:?}")).collect();
        (runs, fonts)
    };
    assert_eq!(read(&shown_on()), read(&Options::default()));
}

/// A cover left out by name covers no glyph, and a show left out gives no glyph and still moves
/// the pen.
#[test]
fn left_out_paints_neither_cover_nor_read() {
    let text = "BT /F 12 Tf 10 10 Td (AB) Tj (CD) Tj ET";
    let doc = simple("", &format!("{text} 1 g 0 0 300 300 re f"), &[]);
    let names = names::Names::of(&doc);
    assert_eq!(names.len(), 3);
    let list = |left: &[ifpdf_content::PaintName]| {
        let mut options = shown_on();
        options.left_out = left.iter().cloned().collect();
        call(&doc, &options).expect("a list")
    };
    let shares = |list: &PageText| -> Vec<f32> {
        let glyphs = list.runs.iter().flat_map(|run| &run.glyphs);
        glyphs
            .map(|glyph| glyph.shown.expect("judged").share)
            .collect()
    };
    let all = list(&[]);
    assert_eq!(shares(&all), [0.0; 4]);
    let open = list(&names[2..]);
    assert_eq!(shares(&open), [1.0; 4]);
    assert_eq!(without_shown(open), without_shown(list(&[])));
    let rest = list(&names[..1]);
    assert_eq!(rest.runs.len(), 1);
    assert_eq!(rest.runs[0].glyphs, all.runs[1].glyphs);
}
