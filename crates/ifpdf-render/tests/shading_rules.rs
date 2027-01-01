//! The rules of shadings of types 2 and 3 without gs: relations, not numbers.
//!

#[allow(dead_code)]
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[allow(dead_code)]
#[path = "shading/meshes.rs"]
mod meshes;

use cases::{FL, pattern_page, sh_page, t2, t3};
use common::*;
use ifpdf_render::{ColorKind, Error, Options, Rendered, Samples, render};

const MB: &str = "0 0 100 100";

fn draw(pdf: &[u8], draft: bool) -> Result<Rendered, Error> {
    draw_kind(pdf, draft, None)
}

//
fn draw_kind(pdf: &[u8], draft: bool, kind: Option<ColorKind>) -> Result<Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = Options::new(72);
    o.draft = draft;
    if let Some(kind) = kind {
        o.color_gs = o.color_gs.with(kind);
    }
    render(&doc, &page, &o)
}

/// Pixels with colourant on the plate `name`.
fn covered(r: &Rendered, name: &[u8]) -> Vec<bool> {
    let plate = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(name)));
    match &plate.samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// §3.4: a shading pattern with `Extend` both ways and non-zero colours, a path fill: the same set
/// of pixels as a solid fill by the same path.
#[test]
fn pattern_covers_like_solid_fill() {
    let paths = [
        "10.3 12.7 60.6 50.2 re f",
        "10 10 m 90 15.5 l 45.25 88.8 l h f",
        "10 50 m 10 100 90 0 90 50 c 90 90 10 90 10 50 c f",
        "10 10 m 90 10 l 50 90 l h 30 30 m 70 30 l 50 70 l h f*",
    ];
    for (i, path) in paths.iter().enumerate() {
        for shading in [
            t2("/DeviceCMYK", "20 20 80 70", "true true", FL, ""),
            t3("/DeviceCMYK", "50 50 5 60 50 30", "true true", FL, ""),
        ] {
            let pattern = pattern_page(MB, &format!("/Pattern cs /P0 scn {path}"), "", &shading);
            let solid = Pdf::new(MB, &format!("1 0 0 0 k {path}")).bytes();
            let a = covered(&draw(&pattern, false).unwrap(), b"Cyan");
            let b = covered(&draw(&solid, false).unwrap(), b"Cyan");
            assert!(b.iter().any(|&x| x), "path {i} is empty");
            assert_eq!(a, b, "path {i}: the pattern coverage ≠ the solid fill");
        }
    }
}

/// The 'draft' (R9) does not discard a ready tile (the 'R9 tile' refusal for a path fill is gone):
/// a 'shading + tile' page is drawn without the 'draft' and in it identically, and the tile is the
/// same 16 squares 5 × 5 as a solid `re f` fill over the same shading (10 × 10 cells from the page
/// origin, the area 20…60).
#[test]
fn draft_keeps_ready_tiling() {
    let shading = t2("/DeviceCMYK", "10 0 90 0", "false false", FL, "");
    let squares: String = (0..4)
        .flat_map(|i| (0..4).map(move |j| format!("{} {} 5 5 re ", 20 + 10 * i, 20 + 10 * j)))
        .collect();
    let solid = sh_page(
        MB,
        &format!("/Sh0 sh 0 1 0 0 k {squares}f"),
        &shading,
        Vec::new(),
        "",
    );
    let mut with_tile = Pdf::new(MB, "/Sh0 sh /Pattern cs /T0 scn 20 20 40 40 re f");
    with_tile.resources = "/Shading << /Sh0 5 0 R >> /Pattern << /T0 6 0 R >>".into();
    with_tile.objects.push(shading.as_bytes().to_vec());
    with_tile.objects.push(stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
         /Resources << >>",
        b"0 1 0 0 k 0 0 5 5 re f",
    ));
    let with_tile = with_tile.bytes();
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    let plain = draw(&with_tile, false).expect("the tile is drawn without the 'draft'");
    let draft = draw(&with_tile, true).unwrap();
    let squares = draw(&solid, false).unwrap();
    assert_eq!(hash(&plain), hash(&squares), "the tile = 16 squares `re f`");
    assert_eq!(
        hash(&plain),
        hash(&draft),
        "the 'draft' does not discard the tile"
    );
}

/// R8: a gs complaint about a dictionary leaves the shading out with its record. The former R11
/// branch (b), a cubic table, is drawn by the former 'draft' path: the normal render equals the 'draft' one.
#[test]
fn refusals_and_cubic_branch() {
    // A function with 1 output on CMYK (case 8).
    let broken = t2(
        "/DeviceCMYK",
        "10 0 90 0",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
        "",
    );
    // The shading 'gs-repair' kind leaves its `sh` out with a `shading` record (ISO 32000-2
    // 8.7.4.3), the note drawn, the page drawn.
    match draw(&sh_page(MB, "", &broken, Vec::new(), ""), false) {
        Ok(rendered) => {
            let reasons: Vec<_> = rendered.omitted.list.iter().map(|o| o.reason).collect();
            assert_eq!(reasons, ["shading"], "{:?}", rendered.omitted);
            assert!(
                (rendered.repairs.iter()).any(|w| w.text.contains("shading")),
                "{:?}",
                rendered.repairs
            );
        }
        Err(other) => panic!("expected the page drawn, got {other}"),
    }
    // A cubic table function: the former R11 branch (b), kind 'Os3'.
    let cubic = t2("/DeviceCMYK", "10 0 90 0", "false false", "6 0 R", "");
    let page = sh_page(
        MB,
        "",
        &cubic,
        vec![table(&[5], 4, &bump(5, 4), " /Order 3")],
        "",
    );
    let drawn = drawn(&page);
    let drafted = draw(&page, true).unwrap();
    assert_eq!(hash_of(&drawn), hash_of(&drafted));
    assert_eq!(drawn.warnings, drafted.warnings);
    assert!(drawn.plates.planes.iter().any(|p| match &p.samples {
        Samples::U8(v) => v.iter().any(|&x| x != 0),
        Samples::U16(v) => v.iter().any(|&x| x != 0),
    }));
}

/// §7.6: the summands of §1.1 outside `fixed` (a CTM with large cancelling terms), the sum is on
/// the page. An axial without `Extend` paints the same pixels as the same shading without such a
/// CTM (the axis in the device is the same), and without `pdf.gs_limit` (division no deeper than
/// 32).
#[test]
fn huge_terms_cover_like_plain_axis() {
    let shading = t2("/DeviceCMYK", "0 50 0 150", "false false", FL, "");
    let far = sh_page(
        "0 0 200 200",
        "1000000 0 -1000000 1 0 0 cm /Sh0 sh",
        &shading,
        Vec::new(),
        "",
    );
    let plain = sh_page("0 0 200 200", "", &shading, Vec::new(), "");
    let a = draw(&far, false).unwrap();
    let b = draw(&plain, false).unwrap();
    assert!(
        !a.warnings.iter().any(|w| w.code == "pdf.gs_limit"),
        "{:?}",
        a.warnings
    );
    let (ca, cb) = (covered(&a, b"Cyan"), covered(&b, b"Cyan"));
    assert!(cb.iter().any(|&x| x));
    assert_eq!(ca, cb);
}

/// Under a clip whose lower box edge `R` is above 0, gs compares the box in fixed with the corners
/// in pixels and draws nothing. The own render draws by the standard: the same pixels as the same
/// shading without the huge CTM under the same clip, and writes `pdf.by_standard`; without a clip
/// (the box from 0, gs draws) it does not.
///
#[test]
fn huge_terms_under_clip_by_standard() {
    let shading = t2("/DeviceCMYK", "0 50 0 150", "false false", FL, "");
    let page = |content: &str| sh_page("0 0 200 200", content, &shading, Vec::new(), "");
    let far = draw(
        &page("20 30 100 120 re W n 1000000 0 -1000000 1 0 0 cm /Sh0 sh"),
        false,
    )
    .unwrap();
    let plain = draw(&page("20 30 100 120 re W n /Sh0 sh"), false).unwrap();
    let open = draw(&page("1000000 0 -1000000 1 0 0 cm /Sh0 sh"), false).unwrap();
    let by_standard =
        |r: &ifpdf_render::Rendered| r.warnings.iter().any(|w| w.code == "pdf.by_standard");
    assert!(by_standard(&far), "{:?}", far.warnings);
    assert!(!by_standard(&open), "{:?}", open.warnings);
    let (ca, cb) = (covered(&far, b"Cyan"), covered(&plain, b"Cyan"));
    assert!(cb.iter().any(|&x| x));
    assert_eq!(ca, cb);
}

/// The plate `name` as levels 0…255 (an empty one is zeros).
fn levels(r: &Rendered, name: &[u8]) -> Vec<u8> {
    let n = (r.plates.width * r.plates.height) as usize;
    let plate = r.plates.planes.iter().find(|p| p.name.as_bytes() == name);
    match plate.map(|p| &p.samples) {
        Some(Samples::U8(v)) if v.len() == n => v.clone(),
        Some(Samples::U16(v)) if v.len() == n => v.iter().map(|&x| (x >> 8) as u8).collect(),
        _ => vec![0; n],
    }
}

/// s76 is an axial with a huge CTM under the fallback path of §7.6. The render is compared with the
/// exact formula of ISO 32000-1 §8.7.4.5.3 (t is the projection of the point on the axis, `Extend`
/// is a clamp, Cyan = 0.2 + 0.6·t) to ±1 level in all pixels whose centre is farther than a pixel
/// from the clip edge and from the unclamped end of the axis; where there is no shading, 0. s76-003
/// and s76-004, where gs draws against the standard, are with `pdf.by_standard`; s76-001 (gs = the
/// formula ±1) is without it.
///
///
/// The full set in debug takes minutes (the fallback path divides into thousands of parts): here it
/// is `#[ignore]` and runs in release in the A checks, while `cargo test` runs the sample
/// [`far_terms_by_standard_formula_sample`].
///
#[test]
#[ignore]
fn far_terms_by_standard_formula() {
    let failures = far_formula(&["s76-001", "s76-003", "s76-004"], 72, false);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The sample [`far_terms_by_standard_formula`] for `cargo test` (≈ 6 s in debug): s76-001 (without
/// `pdf.by_standard`) and s76-004 (with it, under a clip) at 9 ppi; a pixel is 8 pt, and the colour
/// is compared with the formula over the whole pixel ±1. Trimming the parts of the fallback path as
/// gs does (the §20.6 rollback) gives 10 pixels off the formula for s76-004.
///
#[test]
fn far_terms_by_standard_formula_sample() {
    let failures = far_formula(&["s76-001", "s76-004"], 9, true);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A comparison of the s76 cases `names` at `ppi` with the formula (`whole_pixel` is a tolerance
/// over the whole pixel, not at the centre); the result is a list of differences.
fn far_formula(names: &[&str], ppi: u32, whole_pixel: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for case in cases::far() {
        let k = case.name.as_str();
        if !names.contains(&k) {
            continue; // s76-002 under a clip with a box above 0: `huge_terms_under_clip_by_standard`.
        }
        let (cm, axis, extend, clip): ([f64; 6], [f64; 4], [bool; 2], Option<[f64; 4]>) = match k {
            "s76-001" => (
                [1e6, 0.0, -1e6, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 200.0],
                [true, true],
                None,
            ),
            "s76-003" => (
                [1e6, 1e6, -1e6, -999_999.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 200.0],
                [true, true],
                None,
            ),
            _ => (
                [1e6, 1e6, -1e6, -999_999.0, 0.0, 0.0],
                [0.0, 20.0, 0.0, 180.0],
                [false, true],
                Some([35.5, 10.0, 155.5, 160.25]),
            ),
        };
        let r = {
            let doc = open(&case.pdf);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, &Options::new(ppi)).unwrap()
        };
        let cyan = levels(&r, b"Cyan");
        // A pixel in page units.
        let px = 72.0 / f64::from(ppi);
        let (w, h) = (r.plates.width as usize, r.plates.height as usize);
        let [a, b, c, d, e, f] = cm;
        let det = a * d - b * c;
        let [x0, y0, x1, y1] = axis;
        let len2 = (x1 - x0).powi(2) + (y1 - y0).powi(2);
        // t at a page point and its change per pixel (along the page x and y).
        let t_at = |x: f64, y: f64| {
            let u = (d * (x - e) - c * (y - f)) / det;
            let v = (-b * (x - e) + a * (y - f)) / det;
            ((u - x0) * (x1 - x0) + (v - y0) * (y1 - y0)) / len2
        };
        let (gx, gy) = (
            t_at(px, 0.0) - t_at(0.0, 0.0),
            t_at(0.0, px) - t_at(0.0, 0.0),
        );
        let step = gx.abs().max(gy.abs());
        // The spread of t over a pixel around the centre: with `whole_pixel` the colour of the
        // pixel is the formula at any of its points (a large pixel changes the level by more than
        // 1), otherwise at the centre.
        let half = if whole_pixel {
            (gx.abs() + gy.abs()) / 2.0
        } else {
            0.0
        };
        let level = |t: f64| (255.0 * (0.2 + 0.6 * t.clamp(0.0, 1.0))).round() as i32;
        let (mut checked, mut bad) = (0usize, Vec::new());
        for j in 0..h {
            for i in 0..w {
                let (x, y) = ((i as f64 + 0.5) * px, (h as f64 - (j as f64 + 0.5)) * px);
                if let Some([cx0, cy0, cx1, cy1]) = clip {
                    let margin = (x - cx0).min(cx1 - x).min(y - cy0).min(cy1 - y);
                    if margin.abs() < px {
                        continue;
                    }
                    if margin < 0.0 {
                        if cyan[j * w + i] != 0 {
                            bad.push((i, j, cyan[j * w + i], 0));
                        }
                        continue;
                    }
                }
                let t = t_at(x, y);
                let open = (t < 0.0 && !extend[0]) || (t > 1.0 && !extend[1]);
                if (!extend[0] && t.abs() < step) || (!extend[1] && (t - 1.0).abs() < step) {
                    continue;
                }
                let (lo, hi) = if open {
                    (0, 0)
                } else {
                    (level(t - half), level(t + half))
                };
                checked += 1;
                let got = i32::from(cyan[j * w + i]);
                let slack = i32::from(!open);
                if got < lo.min(hi) - slack || got > lo.max(hi) + slack {
                    bad.push((i, j, cyan[j * w + i], level(t)));
                }
            }
        }
        // At least 1 000 checked pixels at 72 ppi, converted to `ppi`.
        if checked * 72 * 72 <= 1000 * (ppi * ppi) as usize {
            failures.push(format!("{k}: checked {checked}"));
        }
        if !bad.is_empty() {
            failures.push(format!(
                "{k}: {} pixels not by the formula, the first: {:?}",
                bad.len(),
                &bad[..bad.len().min(8)]
            ));
        }
        let by_standard = r.warnings.iter().any(|w| w.code == "pdf.by_standard");
        if by_standard != (k != "s76-001") {
            failures.push(format!(
                "{k}: pdf.by_standard {by_standard}: {:?}",
                r.warnings
            ));
        }
    }
    failures
}

/// A shading with the transparency compositor on: `sh` and a fill with a shading pattern go to
/// the compositor's buffer. Without transparency of its own (`ca` in the resources turns the
/// compositor on, the drawing does not take it) the plates are the same as without the
/// compositor; with `ca 0.5` it is drawn (`Ok`, not 'step 5').
#[test]
fn shading_in_compositor_equals_plain() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    let gs = " /ExtGState << /G0 << /ca 0.5 >> >>";
    // A path fill with a shading pattern: the pattern is object 5, the shading is 6.
    let pattern = |content: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 200 200", content);
        pdf.resources = format!("/Pattern << /P0 5 0 R >>{ext}");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let fill = "/Pattern cs /P0 scn 10 10 180 180 re f";
    let pages = [
        (
            sh_page("0 0 200 200", "/Sh0 sh", &shading, Vec::new(), gs),
            sh_page("0 0 200 200", "/Sh0 sh", &shading, Vec::new(), ""),
            sh_page("0 0 200 200", "/G0 gs /Sh0 sh", &shading, Vec::new(), gs),
        ),
        (
            pattern(fill, gs),
            pattern(fill, ""),
            pattern(&format!("/G0 gs {fill}"), gs),
        ),
    ];
    for (k, (composed, plain, alpha)) in pages.iter().enumerate() {
        let composed = draw(composed, false).unwrap_or_else(|e| panic!("{k}: {e}"));
        let plain = draw(plain, false).unwrap_or_else(|e| panic!("{k}: {e}"));
        assert_eq!(
            plates_hash(&to_gsref(&composed.plates)),
            plates_hash(&to_gsref(&plain.plates)),
            "{k}"
        );
        assert!(draw(alpha, false).is_ok(), "{k}");
    }
}

/// The plates of a render by names, 8 bits; an unallocated plane is zeros.
fn planes8(r: &Rendered) -> Vec<(Vec<u8>, Vec<u8>)> {
    let area = r.plates.width as usize * r.plates.height as usize;
    r.plates
        .planes
        .iter()
        .map(|p| {
            let samples = match &p.samples {
                Samples::U8(v) if v.len() == area => v.clone(),
                Samples::U8(_) => vec![0; area],
                Samples::U16(_) => panic!("expected 8 bits"),
            };
            (p.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// Shadings of types 1, 4–7 with the compositor on (flattening with part 3): the segments of all
/// types go to its buffer. Without transparency of its own (`ca` in the resources turns the
/// compositor on, the drawing does not take it) the plates are the same as without the compositor;
/// with `ca 0.5` on white, half the sample without the compositor (±1 for rounding, Normal: B·(1 −
/// α) + S·α at B = 0), including where triangles and patches overlap: the knockout group of the
/// shading does not accumulate alpha.
#[test]
fn mesh_in_compositor_equals_plain() {
    let page = |shading: &[u8], objects: &[Vec<u8>], content: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 200 200", content);
        pdf.resources = format!("/Shading << /Sh0 5 0 R >>{ext}");
        pdf.objects.push(shading.to_vec());
        pdf.objects.extend(objects.iter().cloned());
        pdf.bytes()
    };
    let cm = meshes::cm;
    // Type 1: a function of two inputs (§17, 74).
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 2 copy mul 3 1 roll pop 0 0 }",
    );
    let t1 = b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
               /Matrix [180 0 0 180 10 10] /Function 6 0 R >>"
        .to_vec();
    // Type 4: two overlapping triangles with different vertex colours (§17, 80, 88).
    let t4 = meshes::Mesh::cmyk(4).stream(&meshes::triangles(&[
        [
            ((20.0, 20.0), cm(0.0, 1.0)),
            ((180.0, 30.0), cm(1.0, 0.2)),
            ((100.0, 180.0), cm(0.5, 0.0)),
        ],
        [
            ((20.0, 180.0), cm(0.8, 0.1)),
            ((180.0, 170.0), cm(0.1, 0.9)),
            ((100.0, 20.0), cm(0.4, 0.4)),
        ],
    ]));
    // Type 5: a 3 × 3 grid (§17, 97).
    let lattice: Vec<meshes::Record> = (0..3)
        .map(|j| meshes::Record {
            flag: None,
            points: (0..3)
                .map(|i| (20.0 + 80.0 * f64::from(i), 20.0 + 80.0 * f64::from(j)))
                .collect(),
            colors: (0..3)
                .map(|i| {
                    cm(
                        f64::from((7 * i + 3 * j) % 5) / 4.0,
                        f64::from((3 * i + 5 * j) % 4) / 3.0,
                    )
                })
                .collect(),
        })
        .collect();
    let t5 = meshes::Mesh {
        extra: " /VerticesPerRow 3".into(),
        ..meshes::Mesh::cmyk(5)
    }
    .stream(&lattice);
    // Types 6, 7: two overlapping patches, the second on top (§17, 99, 109).
    let patches = |kind: u8| {
        let patch = |x0: f64, y0: f64, x1: f64, y1: f64, colors: Vec<Vec<f64>>| {
            let mut points = meshes::rect_points(x0, y0, x1, y1);
            if kind == 7 {
                points.extend(meshes::rect_inner(x0, y0, x1, y1));
            }
            meshes::Record {
                flag: Some(0),
                points,
                colors,
            }
        };
        meshes::Mesh::cmyk(kind).stream(&[
            patch(
                20.0,
                20.0,
                140.0,
                140.0,
                vec![cm(0.0, 0.0), cm(1.0, 0.0), cm(1.0, 1.0), cm(0.0, 1.0)],
            ),
            patch(
                60.0,
                60.0,
                180.0,
                180.0,
                vec![cm(0.2, 0.9), cm(0.9, 0.2), cm(0.5, 0.5), cm(0.1, 0.1)],
            ),
        ])
    };
    let shadings: [(u8, Vec<u8>, Vec<Vec<u8>>); 5] = [
        (1, t1, vec![function]),
        (4, t4, Vec::new()),
        (5, t5, Vec::new()),
        (6, patches(6), Vec::new()),
        (7, patches(7), Vec::new()),
    ];
    let gs = " /ExtGState << /G0 << /ca 0.5 >> >>";
    for (kind, shading, objects) in &shadings {
        let render = |content: &str, ext: &str| {
            draw(&page(shading, objects, content, ext), false)
                .unwrap_or_else(|e| panic!("type {kind}: {e}"))
        };
        let plain = render("/Sh0 sh", "");
        let composed = render("/Sh0 sh", gs);
        assert_eq!(
            plates_hash(&to_gsref(&composed.plates)),
            plates_hash(&to_gsref(&plain.plates)),
            "type {kind}"
        );
        let half = render("/G0 gs /Sh0 sh", gs);
        let (plain, half) = (planes8(&plain), planes8(&half));
        assert_eq!(plain.len(), half.len(), "type {kind}");
        let mut inked = 0usize;
        for ((name, full), (_, part)) in plain.iter().zip(&half) {
            for (i, (&f, &p)) in full.iter().zip(part).enumerate() {
                inked += usize::from(f != 0);
                assert!(
                    (i32::from(p) - i32::from(f) / 2).abs() <= 1,
                    "type {kind}, {}, sample {i}: without a compositor {f}, at ca 0.5 {p}",
                    String::from_utf8_lossy(name)
                );
            }
        }
        assert!(inked > 1000, "type {kind}: almost no colourant ({inked})");
    }
}

/// A text stroke with a shading pattern under the compositor: it is drawn by the shading object
/// without a refusal (before P2: 'R10'), as a solid colour; `Tr` 2 in the implicit group §11.7.4.4
/// (`ca` 0.5) draws too.
#[test]
fn text_stroke_by_shading_in_compositor_draws() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    // The font is objects 5, 6 (`dots_pdf`); the pattern is 7, its shading is 8.
    let page = |content: &str| {
        let mut pdf = dots_pdf("0 0 200 200", content);
        pdf.resources
            .push_str(" /Pattern << /P0 7 0 R >> /ExtGState << /G0 << /ca 0.5 >> >>");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 8 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let text = |pre: &str, stroke: &str, mode: u8| {
        page(&format!(
            "{pre} {stroke} 2 w BT /F1 100 Tf {mode} Tr 20 50 Td (A) Tj ET"
        ))
    };
    // Coverage is as for a solid colour: scenes d3 = d1 (`text_pattern.rs`); here without a refusal
    // (the glyph of `dots.ttf` at `Tr` 1 marks no pixels with a solid colour either).
    for mode in [1, 2] {
        if let Err(e) = draw(&text("", "/Pattern CS /P0 SCN", mode), false) {
            panic!("Tr {mode}: {e}");
        }
        assert!(
            draw(&text("", "0 0 0 1 K", mode), false).is_ok(),
            "Tr {mode}"
        );
    }
    for stroke in ["/Pattern CS /P0 SCN", "0 0 0 1 K"] {
        if let Err(e) = draw(&text("/G0 gs", stroke, 2), false) {
            panic!("Tr 2, ca 0.5, {stroke}: {e}");
        }
    }
}

/// `/SM` in the pattern's `/ExtGState` outside [0, 1] gives `pdf.content`, as `/SM` in the `gs`
/// operator; within [0, 1] it does not.
#[test]
fn pattern_smoothness_outside_unit_warns() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    let page = |sm: &str| {
        pattern_page(
            "0 0 200 200",
            "/Pattern cs /P0 scn 10 10 180 180 re f",
            &format!(" /ExtGState << /SM {sm} >>"),
            &shading,
        )
    };
    let content = |sm: &str| {
        draw(&page(sm), false)
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("/SM"))
    };
    assert!(content("2"));
    assert!(content("-0.5"));
    assert!(!content("0.5"));
}

/// A shading in the file profile under a group with its own space: the colours go through the
/// group's link, only the linearity check takes a link into the plates. The number of links on the
/// page is the same with 200 `sh` as with two (before the fix, a new link for every `sh` and
/// `Limit` `links` after 128).
#[test]
fn shading_file_link_once_under_group() {
    // The sRGB of the fixture with another creation-date byte: the file's profile, not the set's
    // 'own' profile.
    let mut icc = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-color/profiles/sRGB.icc"
    ))
    .unwrap();
    icc[24] ^= 1;
    let shading = t3(
        "[/ICCBased 6 0 R]",
        "20 20 0 30 30 40",
        "false false",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0.5 1] /N 1 >>",
        "",
    );
    let page = |n: usize| {
        let content: String = (0..n)
            .map(|i| {
                format!(
                    "q 1 0 0 1 {} {} cm /Sh0 sh Q\n",
                    (i % 10) * 55,
                    (i / 10) * 40
                )
            })
            .collect();
        let mut pdf = Pdf::new("0 0 595 842", &content);
        pdf.page += " /Group << /S /Transparency /CS /DeviceRGB >>";
        pdf.resources = "/Shading << /Sh0 5 0 R >> /ExtGState << /G0 << /ca 0.5 >> >>".into();
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.objects.push(stream("/N 3", &icc));
        pdf.bytes()
    };
    let few = draw(&page(2), false).unwrap();
    let many = draw(&page(200), false).unwrap_or_else(|e| panic!("{e}"));
    assert!(few.spent.color.links > 0);
    assert_eq!(few.spent.color.links, many.spent.color.links);
}

/// The hash of the plates of a render of a mesh page (normal mode, 72 ppi).
fn mesh_hash(pdf: &[u8]) -> String {
    let r = draw(pdf, false).expect("render of the mesh");
    plates_hash(&to_gsref(&r.plates))
}

/// A type 4 triangle (§17, 80) with the vertex colours `colors`.
fn tri(colors: [Vec<f64>; 3]) -> Vec<meshes::Record> {
    let [a, b, c] = colors;
    meshes::triangles(&[[((20.0, 20.0), a), ((180.0, 30.0), b), ((100.0, 180.0), c)]])
}

/// An Indexed index of a mesh vertex and of a `/Background` is rounded to the nearest integer, a
/// half up, and adjusted into 0 to `hival`: the render equals that of the whole index, the parts
/// after the vertex too, with one `pdf.by_standard` note, the twin without.
///
#[test]
fn mesh_indexed_index_by_standard() {
    // The codes step by 1/8 from −2, so every index below is exact in the data.
    let mesh = |kind: u8, extra: &str| meshes::Mesh {
        space: "[/Indexed /DeviceRGB 3 <FF0000 00FF00 0000FF 80C040>]".into(),
        cdec: vec![(-2.0, -2.0 + 65535.0 / 8.0)],
        extra: extra.into(),
        ..meshes::Mesh::cmyk(kind)
    };
    // Three parts from the left, the middle one with the index `index`.
    let parts = |kind: u8, index: f64| {
        let column = |x: f64, index: f64| {
            [30.0, 170.0].map(|y| meshes::Record {
                flag: None,
                points: vec![(x, y)],
                colors: vec![vec![index]],
            })
        };
        let records: Vec<_> = if kind == 5 {
            [(20.0, 1.0), (80.0, index), (120.0, index), (180.0, 2.0)]
                .iter()
                .flat_map(|&(x, index)| column(x, index))
                .collect()
        } else {
            let part = |x: f64, index: f64| {
                [(x, 30.0), (x + 50.0, 30.0), (x, 170.0)].map(|p| (p, vec![index]))
            };
            meshes::triangles(&[part(20.0, 1.0), part(75.0, index), part(130.0, 2.0)])
        };
        let extra = if kind == 5 { " /VerticesPerRow 2" } else { "" };
        meshes::sh_page(mesh(kind, extra).stream(&records), Vec::new())
    };
    let ground = |index: &str| {
        let mut pdf = Pdf::new("0 0 200 200", "/Pattern cs /P0 scn 5 5 190 190 re f");
        pdf.resources = "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>".into();
        let mesh = mesh(4, &format!(" /Background [{index}]"));
        pdf.objects = vec![mesh.stream(&tri([vec![1.0], vec![1.0], vec![2.0]]))];
        pdf.bytes()
    };
    // A patch with bent sides.
    let bent = |index: f64| {
        let mut points = meshes::rect_points(30.0, 30.0, 157.0, 157.0);
        points[1].0 -= 5.0;
        points[2].0 += 10.0;
        points[4].1 -= 5.0;
        let record = meshes::Record {
            flag: Some(0),
            points,
            colors: vec![vec![0.0], vec![index], vec![1.0], vec![3.0]],
        };
        meshes::sh_page(mesh(6, "").stream(&[record]), Vec::new())
    };
    let count = |r: &Rendered, text: &str| {
        notes(r)
            .iter()
            .filter(|(code, note)| code == "pdf.by_standard" && note.contains(text))
            .count()
    };
    let mut pairs = Vec::new();
    for kind in [4, 5] {
        for (index, whole) in [(1.75, 2.0), (0.5, 1.0), (5.0, 3.0), (-2.0, 0.0)] {
            pairs.push((
                format!("type {kind}, {index}"),
                parts(kind, index),
                parts(kind, whole),
            ));
        }
    }
    pairs.push(("background".into(), ground("1.7"), ground("2")));
    pairs.push(("bent".into(), bent(1.75), bent(2.0)));
    for (name, own, twin) in pairs {
        let (own, twin) = (drawn(&own), drawn(&twin));
        assert_eq!(hash_of(&own), hash_of(&twin), "{name}");
        for (r, index) in [(&own, 1), (&twin, 0)] {
            let got = count(r, "an Indexed index is rounded");
            assert_eq!(got, index, "{name}: {:?}", r.warnings);
        }
        assert!(own.repairs.is_empty(), "{name}: {:?}", own.repairs);
    }
}

/// A mesh `Decode` shorter by a pair (measurement Z2): a component without a pair is 0, as in
/// gs; data K ≠ 0 with a `Decode` without a pair for K are drawn as K = 0.
///
#[test]
fn mesh_decode_without_pair_is_zero() {
    let m = meshes::Mesh::cmyk(4);
    let with_k = m.stream(&tri([
        vec![0.2, 0.6, 0.4, 0.8],
        vec![1.0, 0.2, 0.6, 0.8],
        vec![0.5, 0.0, 0.2, 0.8],
    ]));
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let full = b"0 1 0 1 0 1 0 1]";
    let at = find(&with_k, full).expect("Decode");
    let mut short = with_k[..at].to_vec();
    short.extend_from_slice(b"0 1 0 1 0 1]");
    short.extend_from_slice(&with_k[at + full.len()..]);
    let without_k = m.stream(&tri([
        vec![0.2, 0.6, 0.4, 0.0],
        vec![1.0, 0.2, 0.6, 0.0],
        vec![0.5, 0.0, 0.2, 0.0],
    ]));
    assert_eq!(
        mesh_hash(&meshes::sh_page(short, Vec::new())),
        mesh_hash(&meshes::sh_page(without_k, Vec::new()))
    );
}

/// A text stroke with a shading pattern (`Tr` 1 and 2) is drawn (before P2 a refusal 'R9 text
/// stroke'): the same area as for a solid stroke colour; a path stroke with the same pattern
/// too.
#[test]
fn text_stroke_by_shading_draws() {
    let shading = t2("/DeviceCMYK", "0 0 200 0", "true true", FL, "");
    // The font is objects 5, 6 (`dots_pdf`); the pattern is 7, its shading is 8.
    let page = |content: &str| {
        let mut pdf = dots_pdf("0 0 200 200", content);
        pdf.resources.push_str(" /Pattern << /P0 7 0 R >>");
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 8 0 R >>".to_vec());
        pdf.objects.push(shading.as_bytes().to_vec());
        pdf.bytes()
    };
    let text = |stroke: &str, mode: u8| {
        page(&format!(
            "{stroke} 2 w BT /F1 100 Tf {mode} Tr 20 50 Td (A) Tj ET"
        ))
    };
    for mode in [1, 2] {
        let shaded = draw(&text("/Pattern CS /P0 SCN", mode), false)
            .unwrap_or_else(|e| panic!("Tr {mode}: {e}"));
        let solid = draw(&text("1 0 0 0 K", mode), false).expect("solid");
        // The glyph of `dots.ttf` has one-point contours: coverage is compared on the scenes of
        // `tests/text_pattern.rs`, here the drawing and the equality of the areas.
        let cyan = covered(&shaded, b"Cyan");
        assert!(
            cyan == covered(&solid, b"Cyan"),
            "Tr {mode}: the area ≠ solid"
        );
    }
    assert!(draw(&page("/Pattern CS /P0 SCN 10 w 20 20 m 180 180 l S"), false).is_ok());
}

/// A table function `size`, samples `samples` (8 bits), `outputs` outputs, `/Range [0 1 …]`, the
/// other keys are `extra`.
fn table(size: &[u32], outputs: usize, samples: &[u8], extra: &str) -> Vec<u8> {
    let domain = vec!["0 1"; size.len()].join(" ");
    let range = vec!["0 1"; outputs].join(" ");
    let size: Vec<String> = size.iter().map(u32::to_string).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{}] /BitsPerSample 8{extra}",
            size.join(" ")
        ),
        samples,
    )
}

/// The samples of `n` nodes × `outputs`: a hump on the first output.
fn bump(n: usize, outputs: usize) -> Vec<u8> {
    (0..n)
        .flat_map(|k| {
            (0..outputs).map(move |j| {
                if j == 0 {
                    [0u8, 200, 90, 255, 30][k % 5]
                } else {
                    0
                }
            })
        })
        .collect()
}

/// A normal render that draws (no refusal).
fn drawn(pdf: &[u8]) -> Rendered {
    draw(pdf, false).unwrap_or_else(|e| panic!("render: {e}"))
}

/// Whether a normal render draws with the `pdf.by_standard` note of a cubic table (it must draw).
fn by_standard(pdf: &[u8]) -> bool {
    drawn(pdf)
        .warnings
        .iter()
        .any(|w| w.code == "pdf.by_standard" && w.text.contains("/Order 3"))
}

/// Type 1 is drawn with any table: plain, with `/Encode`, in a pattern and with 9 outputs.
///
///
///
///
#[test]
fn lattice_kinds() {
    let axial = |function: &str, objects: Vec<Vec<u8>>| {
        sh_page(
            MB,
            "",
            &t2("/DeviceCMYK", "10 0 90 0", "false false", function, ""),
            objects,
            "",
        )
    };
    let cubic = table(&[5], 4, &bump(5, 4), " /Order 3");
    assert!(!by_standard(&axial("6 0 R", vec![cubic.clone()])));
    // Inside a stitched one.
    let stitched = "<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] /Bounds [0.5] \
                    /Encode [0 1 0 1] >>";
    assert!(!by_standard(&axial(stitched, vec![cubic.clone()])));
    // In an array: one of four.
    let one = table(&[5], 1, &bump(5, 1), " /Order 3");
    let flat = table(&[2], 1, &[0, 0], "");
    assert!(!by_standard(&axial(
        "[6 0 R 7 0 R 7 0 R 7 0 R]",
        vec![one.clone(), flat.clone()]
    )));
    // A non-default `Encode`.
    let encoded = table(&[5], 4, &bump(5, 4), " /Order 3 /Encode [0 3]");
    assert!(by_standard(&axial("6 0 R", vec![encoded])));
    // A pattern.
    let mut pdf = Pdf::new(MB, "/Pattern cs /P0 scn 0 0 100 100 re f");
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
    pdf.objects
        .push(t2("/DeviceCMYK", "10 0 90 0", "false false", "7 0 R", "").into_bytes());
    pdf.objects.push(cubic.clone());
    assert!(!by_standard(&pdf.bytes()));
    // Type 1: two inputs `Order 3` is drawn, as `Order 1` (F1).
    let type1_in = |space: &str, function: &str| {
        format!(
            "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] \
             /Matrix [100 0 0 100 0 0] /Function {function} >>"
        )
    };
    let type1 = |f: Vec<u8>| sh_page(MB, "", &type1_in("/DeviceCMYK", "6 0 R"), vec![f], "");
    let grid = bump(16, 4);
    let cubic44 = table(&[4, 4], 4, &grid, " /Order 3");
    drawn(&type1(cubic44.clone()));
    drawn(&type1(table(&[4, 4], 4, &grid, "")));
    // A cubic on one input of two (`Size [5 2]`, the second input has `Size` < 4).
    drawn(&type1(table(&[5, 2], 4, &bump(10, 4), " /Order 3")));
    // A cubic with a non-default `Encode`.
    drawn(&type1(table(
        &[4, 4],
        4,
        &grid,
        " /Order 3 /Encode [0 2 0 3]",
    )));
    // The type 1 shading as a shading pattern filling a rectangle.
    let mut pdf = Pdf::new(MB, "/Pattern cs /P0 scn 0 0 100 100 re f");
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
    pdf.objects
        .push(type1_in("/DeviceCMYK", "7 0 R").into_bytes());
    pdf.objects.push(cubic44);
    drawn(&pdf.bytes());
    // Mesh 4 with a function `Order 3` (S3, kind C3).
    let mesh = meshes::Mesh::with_function(4, "6 0 R");
    let records = meshes::triangles(&[[
        ((10.0, 10.0), vec![0.0]),
        ((90.0, 10.0), vec![1.0]),
        ((50.0, 90.0), vec![0.5]),
    ]]);
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(mesh.stream(&records));
    pdf.objects.push(cubic.clone());
    assert!(!by_standard(&pdf.bytes()));
    // Mesh 6 with a function `Order 3` (also C3).
    let patch = [meshes::Record {
        flag: Some(0),
        points: meshes::rect_points(10.0, 10.0, 90.0, 90.0),
        colors: vec![vec![0.0], vec![0.4], vec![1.0], vec![0.7]],
    }];
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects
        .push(meshes::Mesh::with_function(6, "6 0 R").stream(&patch));
    pdf.objects.push(cubic.clone());
    assert!(!by_standard(&pdf.bytes()));
    // DeviceN with 9 colourants: `Order 3` (Ts9-3) and `Order 1` (Ts9).
    let names: Vec<String> = (0..9).map(|j| format!("/N9x{j}")).collect();
    let alternate = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1] \
         /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop pop pop pop pop pop pop 0 0 0 0 }",
    );
    let devicen = |extra: &str| {
        sh_page(
            MB,
            "",
            &t2(
                &format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" ")),
                "10 0 90 0",
                "false false",
                "6 0 R",
                "",
            ),
            vec![table(&[5], 9, &bump(5, 9), extra), alternate.clone()],
            "",
        )
    };
    assert!(!by_standard(&devicen(" /Order 3")));
    drawn(&devicen(""));
    // Type 1 in the same 9-ink DeviceN with a 2-in 9-out cubic.
    let type1_nine = sh_page(
        MB,
        "",
        &type1_in(
            &format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" ")),
            "6 0 R",
        ),
        vec![table(&[4, 4], 9, &bump(16, 9), " /Order 3"), alternate],
        "",
    );
    drawn(&type1_nine);
}

/// The own render of a page with an axial shading `space` and a type 2 function with the ends `c0`,
/// `c1` and the keys `extra`.
fn axial_in(space: &str, c0: &str, c1: &str, extra: &str, objects: Vec<Vec<u8>>) -> Rendered {
    axial_kind(space, c0, c1, extra, objects, None)
}

//
fn axial_kind(
    space: &str,
    c0: &str,
    c1: &str,
    extra: &str,
    objects: Vec<Vec<u8>>,
    kind: Option<ColorKind>,
) -> Rendered {
    let function = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1{extra} >>");
    let shading = t2(space, "10 0 90 0", "false false", &function, "");
    draw_kind(&sh_page(MB, "", &shading, objects, ""), false, kind).unwrap()
}

fn gs_limit(r: &Rendered) -> bool {
    r.warnings.iter().any(|w| w.code == "pdf.gs_limit")
}

/// Lab with `Range` of a, b wider than [−128, 127]: a limit to [−128, 127] with `pdf.gs_limit`, the
/// normalization is by the dictionary's `Range`. The render = the render of a page where the
/// function itself is limited by `/Range` to [−128, 127] (the twin, gs does not wrap it), the twin
/// has no warning; with the dictionary's `Range` [−100, 100] the limit is by it, silently.
///
///
/// White D65 with the kind Ts2 in the set (Lab as D50, the gs rule) is as before; by the standard
/// (Bradford to D50 after clamping to `Range`) the own render and the twin still share a clamp
/// after the adaptation to the lcms encoding, and the limit by the dictionary's `Range` is still an
/// extra warning of the own render, the renders are equal.
#[test]
fn lab_wide_range_clamps_like_twin() {
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    let limits = |r: &Rendered| -> std::collections::BTreeSet<String> {
        r.warnings
            .iter()
            .filter(|w| w.code == "pdf.gs_limit")
            .map(|w| w.text.to_string())
            .collect()
    };
    for kind in [Some(ColorKind::LabWhite), None] {
        let wide = lab("-200 200 -200 200");
        let own = axial_kind(&wide, "50 -150 0", "50 150 0", "", Vec::new(), kind);
        let twin = axial_kind(
            &wide,
            "50 -150 0",
            "50 150 0",
            " /Range [0 100 -128 127 -128 127]",
            Vec::new(),
            kind,
        );
        assert_eq!(hash(&own), hash(&twin), "{kind:?}");
        assert!(gs_limit(&own), "{kind:?}: {:?}", own.warnings);
        assert_eq!(
            limits(&own).difference(&limits(&twin)).count(),
            1,
            "{kind:?}: {:?} / {:?}",
            own.warnings,
            twin.warnings
        );
        if kind.is_some() {
            assert!(!gs_limit(&twin), "{:?}", twin.warnings);
        }
        let narrow = lab("-100 100 -100 100");
        let own = axial_kind(&narrow, "50 -150 0", "50 150 0", "", Vec::new(), kind);
        let twin = axial_kind(
            &narrow,
            "50 -150 0",
            "50 150 0",
            " /Range [0 100 -100 100 -100 100]",
            Vec::new(),
            kind,
        );
        assert_eq!(hash(&own), hash(&twin), "{kind:?}");
        assert_eq!(limits(&own), limits(&twin), "{kind:?}");
        if kind.is_some() {
            assert!(!gs_limit(&own), "{:?}", own.warnings);
        }
    }
}

/// ICCBased not on Lab with `Range` wider than [0, 1]: a limit to [0, 1] with `pdf.gs_limit`
/// (`Range` ≠ the profile's: silently), the normalization is by the dictionary's `Range`: the
/// render = the render of the twin with `/Range [0 1 …]` on the function; without going beyond
/// [0, 1], without a warning.
#[test]
fn icc_wide_range_clamps_like_twin() {
    let profile = || vec![stream("/N 3 /Range [0 2 0 2 0 2]", SRGB)];
    let space = "[/ICCBased 6 0 R]";
    let own = axial_in(space, "0 0 0", "2 2 2", "", profile());
    let twin = axial_in(space, "0 0 0", "2 2 2", " /Range [0 1 0 1 0 1]", profile());
    let hash = |r: &Rendered| plates_hash(&to_gsref(&r.plates));
    assert_eq!(hash(&own), hash(&twin));
    assert!(gs_limit(&own), "{:?}", own.warnings);
    assert!(!gs_limit(&twin), "{:?}", twin.warnings);
    let inside = axial_in(space, "0 0 0", "1 1 1", "", profile());
    assert!(!gs_limit(&inside), "{:?}", inside.warnings);
}

/// Of an ICCBased `/Range` of 2·n + 1 numbers the first 2·n are read, as the converter reads them:
/// the render and its notes are those of the twin without the last one.
#[test]
fn icc_range_with_a_number_over() {
    let page = |range: &str| {
        let profile = stream(&format!("/N 3 /Range [{range}]"), SRGB);
        axial_in(
            "[/ICCBased 6 0 R]",
            "-0.5 0 1.5",
            "1.5 1 -0.5",
            "",
            vec![profile],
        )
    };
    let twin = page("-0.5 1.5 -0.5 1.5 -0.5 1.5");
    let own = page("-0.5 1.5 -0.5 1.5 -0.5 1.5 7");
    assert!(gs_limit(&twin), "{:?}", twin.warnings);
    assert_eq!((hash_of(&own), notes(&own)), (hash_of(&twin), notes(&twin)));
}

/// The limit to [0, 1] acts not only on the colour of the vertices but also on the division. At
/// `/SM 0.2` a piece through v = 1 with the limit is a kink of the function within the tolerance,
/// as with the twin that has `/Range [0 1 …]` on the function; without the limit the space check
/// sees a 16-bit code beyond 65535 and divides differently. The render = the render of the twin at
/// 72 and 300 ppi, the dictionary's `Range` [0 2] and [−0.5 1.5].
///
#[test]
fn icc_wide_range_clamp_drives_division() {
    let at = |range: &str, c0: &str, c1: &str, extra: &str, ppi: u32| {
        let function =
            format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1{extra} >>");
        let shading = t2(
            "[/ICCBased 6 0 R]",
            "10 0 90 0",
            "false false",
            &function,
            "",
        );
        let profile = stream(&format!("/N 3 /Range [{range}]"), SRGB);
        let pdf = sh_page(
            MB,
            "/S1 gs",
            &shading,
            vec![profile],
            " /ExtGState << /S1 << /SM 0.2 >> >>",
        );
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &Options::new(ppi)).unwrap()
    };
    let twin = " /Range [0 1 0 1 0 1]";
    for (range, c0, c1) in [
        ("0 2 0 2 0 2", "0 0.2 0.4", "2 1.6 1.2"),
        ("-0.5 1.5 -0.5 1.5 -0.5 1.5", "-0.5 0 1.5", "1.5 1 -0.5"),
    ] {
        for ppi in [72, 300] {
            let own = at(range, c0, c1, "", ppi);
            let tw = at(range, c0, c1, twin, ppi);
            assert_eq!(
                hash_of(&own),
                hash_of(&tw),
                "Range [{range}], {ppi} ppi: render ≠ twin"
            );
            assert!(gs_limit(&own), "{:?}", own.warnings);
            assert!(!gs_limit(&tw), "{:?}", tw.warnings);
        }
    }
}

/// A page: a shading pattern (an axial CMYK, a function with `N 3`, non-linear) with the keys `ext`
/// in the pattern's `/ExtGState` (empty: without it); `before` and `after` are the operators before
/// and after `scn` (`/S1` is the state's `/SM 0.2`).
fn pattern_with(ext: &str, before: &str, after: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(
        MB,
        &format!("{before} /Pattern cs /P0 scn {after} 0 0 100 100 re f"),
    );
    pdf.resources = "/Pattern << /P0 5 0 R >> /ExtGState << /S1 << /SM 0.2 >> >>".into();
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(" /ExtGState << {ext} >>")
    };
    pdf.objects
        .push(format!("<< /PatternType 2 /Shading 6 0 R{ext} >>").into_bytes());
    pdf.objects.push(
        t2(
            "/DeviceCMYK",
            "10 0 90 0",
            "false false",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 3 >>",
            "",
        )
        .into_bytes(),
    );
    pdf.bytes()
}

fn hash_of(r: &Rendered) -> String {
    plates_hash(&to_gsref(&r.plates))
}

/// A page 40 × 40 with the axial DeviceRGB shading `6 0 R` of `p3_pages.py` from `c0` to `c1`
/// (`/Coords [5 0 35 0]`, extended both ways): the pattern `/P0` with the keys `ext` in its `/ExtGState` (empty: without it) and the content
/// `content`; `/B0` is the state's `/UseBlackPtComp /OFF`, `/Sh0` the shading.
fn rgb_pattern(ext: &str, c0: &str, c1: &str, content: &str) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 40 40", content);
    pdf.resources = "/Pattern << /P0 5 0 R >> /Shading << /Sh0 6 0 R >> \
        /ExtGState << /B0 << /UseBlackPtComp /OFF >> >>"
        .into();
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(" /ExtGState << {ext} >>")
    };
    pdf.objects
        .push(format!("<< /PatternType 2 /Shading 6 0 R{ext} >>").into_bytes());
    let function = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>");
    pdf.objects
        .push(t2("/DeviceRGB", "5 0 35 0", "true true", &function, "").into_bytes());
    pdf.bytes()
}

/// The codes and texts of the warnings.
fn notes(r: &Rendered) -> Vec<(String, String)> {
    r.warnings
        .iter()
        .map(|w| (w.code.to_string(), w.text.clone()))
        .collect()
}

/// The samples of every plate in the rows `rows`.
fn rows(r: &Rendered, rows: std::ops::Range<u32>) -> Vec<u16> {
    let width = r.plates.width as usize;
    let (from, to) = (rows.start as usize * width, rows.end as usize * width);
    let mut out = Vec::new();
    for plane in &r.plates.planes {
        match &plane.samples {
            Samples::U8(v) => out.extend(v[from..to].iter().map(|&x| u16::from(x))),
            Samples::U16(v) => out.extend_from_slice(&v[from..to]),
        }
    }
    out
}

/// The pattern's `/ExtGState` by class, no key refuses. Not used: every path, text, device and
/// unknown key and `/AIS` in one dictionary give the render without `/ExtGState` and no note.
/// `/TR`, `/TR2` as a function or an array: the same with the page's `pdf.by_standard` note; `/TR
/// /Default` with `pdf.content`. `/RI /Saturation` (`pd_ri_sh`): differs from without and equals
/// `sh` under `/Saturation ri` in the same clip. `/UseBlackPtComp /OFF` (`pd_bpc_off`): differs
/// from without and equals the fill after the page's `/UseBlackPtComp /OFF` as the first
/// operator, each with the C11 note; a fill after the pattern keeps its own black point; `/ON`
/// equals without.
#[test]
fn pattern_ext_gstate_by_class() {
    let plain = draw(&pattern_with("", "", ""), false).unwrap();
    let f = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2 >>";
    let nothing = format!(
        "/Type /ExtGState /FL 1 /LW 2 /LC 1 /LJ 1 /ML 5 /D [[3] 0] /SA true /Font [7 0 R 12] \
         /TK false /AIS true /Xyz 1 /BG {f} /BG2 /Default /UCR {f} /UCR2 /Default /HT /Default \
         /HTO [1 2] /TR /Identity /TR2 /Default /BM /Normal /CA 1 /ca 1 /SMask /None"
    );
    let r = draw(&pattern_with(&nothing, "", ""), false).unwrap();
    assert_eq!(hash_of(&r), hash_of(&plain));
    assert_eq!(notes(&r), notes(&plain));
    let transfer = "by the standard (ISO 32000-2 3.15, 10.5: /TR and /TR2 are deprecated and ignored): the default transfer stays";
    for ext in [
        format!("/TR {f}"),
        format!("/TR [{f} {f} {f} {f}]"),
        format!("/TR2 {f}"),
        format!("/TR2 [{f} {f} {f} {f}]"),
    ] {
        let r = draw(&pattern_with(&ext, "", ""), false).unwrap();
        assert_eq!(hash_of(&r), hash_of(&plain), "{ext}");
        let said: Vec<_> = r.warnings.iter().filter(|w| w.text == transfer).collect();
        assert_eq!(said.len(), 1, "{ext}: {:?}", r.warnings);
        assert_eq!(said[0].code, "pdf.by_standard", "{ext}");
    }
    let r = draw(&pattern_with("/TR /Default", "", ""), false).unwrap();
    assert_eq!(hash_of(&r), hash_of(&plain));
    assert!(
        r.warnings.iter().any(|w| w.code == "pdf.content"),
        "{:?}",
        r.warnings
    );
    // `/RI`: `pe_ri`'s axial.
    let fill = "/Pattern cs /P0 scn 5 5 30 30 re f";
    let ri = |ext: &str, content: &str| {
        hash_of(&draw(&rgb_pattern(ext, "1 0 0", "0 0.3 1", content), false).unwrap())
    };
    let saturated = ri("/RI /Saturation", fill);
    assert_ne!(saturated, ri("", fill));
    assert_eq!(saturated, ri("", "/Saturation ri 5 5 30 30 re W n /Sh0 sh"));
    // `/UseBlackPtComp`: `pb_bpc`'s axial, a dark fill after the pattern in the upper half.
    let (c0, c1) = ("0 0 0", "0.15 0.1 0.05");
    let after = "/Pattern cs /P0 scn 5 5 30 15 re f 0.05 0.03 0.02 rg 5 20 30 15 re f";
    // Black point compensation on where the state has no key, as the command line renders:
    // `/ON` is the default.
    let bpc = |ext: &str, content: &str| {
        let doc = open(&rgb_pattern(ext, c0, c1, content));
        let page = doc.page(1).unwrap().unwrap();
        let mut o = Options::new(72);
        o.bpc = true;
        render(&doc, &page, &o).unwrap()
    };
    let c11 = |r: &Rendered| {
        r.warnings.iter().any(|w| {
            w.code == "pdf.by_standard"
                && w.text
                    .contains("/UseBlackPtComp ON and OFF decide black point compensation")
        })
    };
    let without = bpc("", fill);
    let off = bpc("/UseBlackPtComp /OFF", fill);
    let page_off = bpc("", &format!("/B0 gs {fill}"));
    assert_ne!(hash_of(&off), hash_of(&without));
    assert_eq!(hash_of(&off), hash_of(&page_off));
    assert!(c11(&off), "{:?}", off.warnings);
    assert!(c11(&page_off), "{:?}", page_off.warnings);
    assert!(!c11(&without), "{:?}", without.warnings);
    let (off_after, without_after) = (bpc("/UseBlackPtComp /OFF", after), bpc("", after));
    assert_eq!(rows(&off_after, 5..20), rows(&without_after, 5..20));
    assert_ne!(rows(&off_after, 20..35), rows(&without_after, 20..35));
    let on = bpc("/UseBlackPtComp /ON", fill);
    assert_eq!(hash_of(&on), hash_of(&without));
}

/// For a shading pattern only the `/SM` of its `/ExtGState` acts (S11 differs from the default);
/// the page state's `/SM 0.2` does not act, neither before `scn` (S12) nor after it (S14).
///
#[test]
fn pattern_ignores_state_smoothness() {
    let hash = |pdf: Vec<u8>| hash_of(&draw(&pdf, false).unwrap());
    let plain = hash(pattern_with("", "", ""));
    assert_ne!(hash(pattern_with("/SM 0.2", "", "")), plain, "S11");
    assert_eq!(hash(pattern_with("", "/S1 gs", "")), plain, "S12");
    assert_eq!(hash(pattern_with("", "", "/S1 gs")), plain, "S14");
}

/// Lab with a `/Range` that is not 4 numbers (and not an array of numbers): the input is broken
/// (ISO 32000-2 §8.6.5.4). The space does not parse: gs draws nothing and stops on it under
/// `-dPDFSTOPONERROR`, so the render is the empty page with a drawn `pdf.gs_repair`, in the
/// 'draft' too; a valid `/Range` draws.
///
#[test]
fn lab_broken_range_refused() {
    let page = |range: &str| {
        let space = format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
        let function = "<< /FunctionType 2 /Domain [0 1] /C0 [40 -60 40] /C1 [80 60 -40] /N 1 >>";
        sh_page(
            MB,
            "",
            &t2(&space, "10 0 90 0", "false false", function, ""),
            Vec::new(),
            "",
        )
    };
    let empty = hash_of(&draw(&Pdf::new(MB, "").bytes(), false).unwrap());
    assert_ne!(
        hash_of(&draw(&page(" /Range [-50 50 -50 50]"), false).unwrap()),
        empty
    );
    for bad in [
        " /Range [-50 50]",
        " /Range [-50 50 -50 50 0]",
        " /Range 5",
        " /Range [-50 50 /a 50]",
    ] {
        for draft in [false, true] {
            let drawn = draw(&page(bad), draft).unwrap();
            assert_eq!(hash_of(&drawn), empty, "{bad}, draft {draft}");
            assert!(
                drawn.repairs.iter().any(|w| w.code == "pdf.gs_repair"
                    && w.text.contains("Lab /Range is not an array of 4 numbers")),
                "{bad}: {:?}",
                drawn.repairs
            );
        }
    }
}

/// Indexed in a mesh (type 4, two solid triangles). A Lab base is by the standard (ISO 32000-1
/// §8.6.6.3: the byte in the base's `/Range`): the render = the render of the same colours
/// directly in Lab, with `pdf.by_standard` (the twin without). A `/Range` that does not cover [0,
/// 1] is the same: gs does not limit the record; a clamp left in the raw entry path breaks the
/// twin equality.
///
///
///
///
/// A Lab D65 base with the kind Ts2 in the set as before; by the standard both renders also have
/// the Ts2 record (count > 0), while the record of the Indexed rule is only in the own one.
///
#[test]
fn mesh_indexed_bases() {
    let warned = |r: &Rendered, code: &str| r.warnings.iter().any(|w| w.code == code);
    // The converter has a `pdf.content` note of its own on the `/Range`.
    let raw_entry = |r: &Rendered| {
        (r.warnings.iter()).any(|w| w.code == "pdf.content" && w.text.contains("for a mesh"))
    };
    let not_lab = |r: &Rendered| {
        r.warnings.iter().any(|w| {
            w.code == "pdf.by_standard" && !w.text.starts_with(ifpdf_render::LAB_BY_STANDARD)
        })
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
    for kind in [Some(ColorKind::LabWhite), None] {
        for (range, a) in [
            ("", (-100.0, 100.0)),
            (" /Range [-128 127 -128 127]", (-128.0, 127.0)),
        ] {
            let (indexed, twin) =
                meshes::indexed_pair(&lab(range), &lab(range), &[(0.0, 100.0), a, a]);
            let own = draw_kind(&meshes::sh_page(indexed, Vec::new()), false, kind).unwrap();
            let twin = draw_kind(&meshes::sh_page(twin, Vec::new()), false, kind).unwrap();
            assert_eq!(hash_of(&own), hash_of(&twin), "Lab{range} {kind:?}");
            assert!(not_lab(&own), "Lab{range} {kind:?}: {:?}", own.warnings);
            assert!(!not_lab(&twin), "{kind:?}: {:?}", twin.warnings);
            if kind.is_some() {
                assert!(!warned(&twin, "pdf.by_standard"), "{:?}", twin.warnings);
            } else {
                for r in [&own, &twin] {
                    let lab_white = r.spent.color_gs_differs[ColorKind::LabWhite.index()];
                    assert!(lab_white > 0, "Lab{range}: {:?}", r.spent.color_gs_differs);
                }
            }
        }
    }
    let plain = "[/ICCBased 7 0 R]";
    let unit = [(0.0, 1.0); 3];
    let profiles = |range: &str| {
        vec![
            stream(&format!("/N 3 /Range [{range}]"), SRGB),
            stream("/N 3", SRGB),
        ]
    };
    for range in [
        "0.2 0.8 0.2 0.8 0.2 0.8",
        "0 2 0 0.5 0 1",
        "0 2 0 2 0 2",
        "-0.5 1.5 0 1 0 3",
    ] {
        let (indexed, twin) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
        let own = draw(&meshes::sh_page(indexed, profiles(range)), false).unwrap();
        let twin = draw(&meshes::sh_page(twin, profiles(range)), false).unwrap();
        assert_eq!(hash_of(&own), hash_of(&twin), "ICC {range}");
        assert!(raw_entry(&own), "ICC {range}: {:?}", own.warnings);
        assert!(
            !warned(&own, "pdf.gs_limit"),
            "ICC {range}: {:?}",
            own.warnings
        );
    }
    let (indexed, _) = meshes::indexed_pair("[/ICCBased 6 0 R]", plain, &unit);
    let own = draw(&meshes::sh_page(indexed, vec![stream("/N 3", SRGB)]), false).unwrap();
    assert!(own.warnings.is_empty(), "{:?}", own.warnings);
}

/// In a soft mask (`/S /Luminosity`, group `/CS /DeviceGray`) Lab is drawn (including `/Range`
/// wider than ±128); ICCBased not on Lab with `/Range` beyond [0, 1] is drawn as outside a mask:
/// restricted into [0, 1], so the render equals the same space with the `/Range [0 1 0 1 0 1]`;
/// with `/Range` inside [0, 1] it is drawn.
///
#[test]
fn shading_in_soft_mask_kinds() {
    let masked = |space: &str, c0: &str, c1: &str, profile: Option<Vec<u8>>| {
        let mut pdf = Pdf::new(MB, "/M0 gs 0 0 0 1 k 0 0 100 100 re f");
        pdf.resources =
            "/ExtGState << /M0 << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
             /CS /DeviceGray >> /Resources << /Shading << /Sh0 6 0 R >> >>",
            b"/Sh0 sh",
        ));
        let f = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>");
        pdf.objects
            .push(t2(space, "10 0 90 0", "false false", &f, "").into_bytes());
        pdf.objects.extend(profile);
        pdf.bytes()
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{range}] >>]");
    drawn(&masked(
        &lab("-100 100 -100 100"),
        "90 -60 40",
        "30 60 -40",
        None,
    ));
    drawn(&masked(
        &lab("-200 200 -200 200"),
        "50 -150 0",
        "50 150 0",
        None,
    ));
    let icc = |range: &str| Some(stream(&format!("/N 3 /Range [{range}]"), SRGB));
    let unit = hash_of(&drawn(&masked(
        "[/ICCBased 7 0 R]",
        "0 0.2 0.8",
        "0.9 0.9 0",
        icc("0 1 0 1 0 1"),
    )));
    for range in ["0 2 0 2 0 2", "-0.5 1 0 1 0 1"] {
        let wide = drawn(&masked(
            "[/ICCBased 7 0 R]",
            "0 0.2 0.8",
            "0.9 0.9 0",
            icc(range),
        ));
        assert_eq!(hash_of(&wide), unit, "{range}");
    }
    drawn(&masked(
        "[/ICCBased 7 0 R]",
        "0.3 0.2 0.8",
        "0.6 0.5 0.4",
        icc("0.2 0.8 0.2 0.8 0.2 0.8"),
    ));
}

/// The value of the function at a vertex of a type 5 mesh outside [0, 1] is limited by the
/// standard (ISO 32000-1 Table 83); `pdf.by_standard` is for DeviceCMYK (gs does not limit the
/// value and wraps it), not for DeviceGray and DeviceRGB (the conversion to the device clamps by
/// itself, no difference from gs).
#[test]
fn mesh_vertex_limit_warns_where_visible() {
    for (space, c1, warn) in [
        ("/DeviceCMYK", "1.5 0 0 0", true),
        ("/DeviceRGB", "1.5 0 0", false),
        ("/DeviceGray", "1.5", false),
    ] {
        let zeros = vec!["0"; c1.split(' ').count()].join(" ");
        let f = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{zeros}] /C1 [{c1}] /N 1 >>");
        let mut m = meshes::Mesh::with_function(5, &f);
        m.space = space.into();
        m.extra = " /VerticesPerRow 2".into();
        let row = |y: f64, a: f64, b: f64| meshes::Record {
            flag: None,
            points: vec![(20.0, y), (180.0, y)],
            colors: vec![vec![a], vec![b]],
        };
        let pdf = meshes::sh_page(
            m.stream(&[row(20.0, 0.0, 0.5), row(180.0, 0.7, 1.0)]),
            Vec::new(),
        );
        let r = draw(&pdf, false).unwrap();
        // The records of kind Ts1 (the DeviceGray of a shading is K = 1 − g, an event by the
        // function table) are not about the vertex limit: not counted here.
        let gray = |t: &str| {
            t.starts_with(ifpdf_render::GRAY_BY_STANDARD)
                || t.starts_with(ifpdf_render::GRAY_PROFILE_BY_STANDARD)
                || t.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
        };
        assert_eq!(
            r.warnings
                .iter()
                .any(|w| w.code == "pdf.by_standard" && !gray(&w.text)),
            warn,
            "{space}: {:?}",
            r.warnings
        );
    }
}

/// The type 1 page of T1: a turned, unevenly scaled `/Matrix` (90 × 60 pt turned by 30°), `/Domain
/// [0.25 0.875 0.125 0.75]` on the steps of the function `x y → ⌊8x⌋/8 ⌊8y⌋/8 0 0` (its own
/// `/Domain [0 1 0 1]`); beside it, the anchor square (4…20 pt) of a constant type 2 shading `0.25
/// 0.375 0 0`.
const T1_MATRIX: [f64; 6] = [
    77.942_286_340_599_5,
    45.0,
    -30.0,
    51.961_524_227_066_3,
    30.0,
    10.0,
];

fn t1_page() -> Vec<u8> {
    let [a, b, c, d, e, f] = T1_MATRIX;
    let shading = format!(
        "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0.25 0.875 0.125 0.75] \
         /Matrix [{a} {b} {c} {d} {e} {f}] /Function 7 0 R >>"
    );
    let anchor = "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 1 0] /Extend [true true] \
                  /Function << /FunctionType 2 /Domain [0 1] /C0 [0.25 0.375 0 0] \
                  /C1 [0.25 0.375 0 0] /N 1 >> >>";
    let mut pdf = Pdf::new("0 0 100 100", "/Sh0 sh q 4 4 16 16 re W n /Sh1 sh Q");
    pdf.resources = "/Shading << /Sh0 5 0 R /Sh1 6 0 R >>".into();
    pdf.objects.push(shading.into_bytes());
    pdf.objects.push(anchor.as_bytes().to_vec());
    pdf.objects.push(stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ exch 8 mul floor 8 div exch 8 mul floor 8 div 0 0 }",
    ));
    pdf.bytes()
}

/// The parameters `(x, y)` of the centre of the device pixel `(i, j)` at 72 ppi on the 100 pt page,
/// unclamped: the page matrix `[1 0 0 −1 0 100]`, then the inverse of `/Matrix`, in `f64`.
fn t1_params(i: usize, j: usize) -> (f64, f64) {
    let (px, py) = (i as f64 + 0.5, 100.0 - (j as f64 + 0.5));
    let [a, b, c, d, e, f] = T1_MATRIX;
    let det = a * d - b * c;
    let (u, v) = (px - e, py - f);
    ((d * u - c * v) / det, (a * v - b * u) / det)
}

/// The class `(⌊8x⌋, ⌊8y⌋)` of D1 after the clamp to `/Domain`; `None` when an unclamped `x` or
/// `y` inside the domain lies within 10⁻⁴ of a step. The flag: both lie inside the domain.
fn t1_class(i: usize, j: usize) -> Option<((i64, i64), bool)> {
    let (x, y) = t1_params(i, j);
    let near = |v: f64, lo: f64, hi: f64| {
        (lo..=hi).contains(&v) && ((8.0 * v) - (8.0 * v).round()).abs() < 8e-4
    };
    if near(x, 0.25, 0.875) || near(y, 0.125, 0.75) {
        return None;
    }
    let inside = (0.25..=0.875).contains(&x) && (0.125..=0.75).contains(&y);
    let (x, y) = (x.clamp(0.25, 0.875), y.clamp(0.125, 0.75));
    Some((((8.0 * x).floor() as i64, (8.0 * y).floor() as i64), inside))
}

/// A type 1 pixel takes the function value at its centre (ISO 32000-2 8.7.4.5.2), the centre
/// through `/Matrix` × CTM in `f64`, clamped to `/Domain`. On `tiffsep` (the planes writer) all
/// pixels of a class have one value, C depends only on ⌊8x⌋ and M only on ⌊8y⌋, each growing with
/// its index; on `png16m` (the compositor writer) the class (2, 3) equals the anchor `0.25 0.375
/// 0 0` within 1 level per channel.
#[test]
fn type1_pixel_takes_centre_value() {
    let pdf = t1_page();
    let r = draw(&pdf, false).unwrap();
    let (w, h) = (r.plates.width as usize, r.plates.height as usize);
    let (cyan, magenta) = (levels(&r, b"Cyan"), levels(&r, b"Magenta"));
    let anchor = |i: usize, j: usize| i < 24 && j > 76;
    let mut by_class = std::collections::BTreeMap::new();
    for j in 0..h {
        for i in 0..w {
            let at = j * w + i;
            if cyan[at] == 0 || anchor(i, j) {
                continue;
            }
            let Some((class, _)) = t1_class(i, j) else {
                continue;
            };
            let value = (cyan[at], magenta[at]);
            let first = *by_class.entry(class).or_insert(value);
            assert_eq!(first, value, "class {class:?} at ({i}, {j})");
        }
    }
    let mut c_of = std::collections::BTreeMap::new();
    let mut m_of = std::collections::BTreeMap::new();
    for (&(gx, gy), &(c, m)) in &by_class {
        assert_eq!(
            *c_of.entry(gx).or_insert(c),
            c,
            "C of ⌊8x⌋ = {gx} depends on y"
        );
        assert_eq!(
            *m_of.entry(gy).or_insert(m),
            m,
            "M of ⌊8y⌋ = {gy} depends on x"
        );
    }
    assert_eq!(
        c_of.keys().copied().collect::<Vec<_>>(),
        (2..=7).collect::<Vec<_>>()
    );
    assert_eq!(
        m_of.keys().copied().collect::<Vec<_>>(),
        (1..=6).collect::<Vec<_>>()
    );
    for values in [c_of.values().collect::<Vec<_>>(), m_of.values().collect()] {
        assert!(values.windows(2).all(|p| p[0] < p[1]), "{values:?}");
    }

    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = Options::new(72);
    let profile = |bytes: &'static [u8]| std::sync::Arc::from(bytes);
    o.profiles = ifpdf_render::Profiles::new(
        profile(include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")),
        profile(include_bytes!("../../ifpdf-color/profiles/sRGB.icc")),
        profile(include_bytes!(
            "../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
        )),
        profile(include_bytes!("../../ifpdf-color/profiles/sRGB.icc")),
    );
    o.process = ifpdf_render::Process::Rgb;
    let r = render(&doc, &page, &o).unwrap();
    let rgb: Vec<Vec<u8>> = r
        .plates
        .planes
        .iter()
        .map(|p| match &p.samples {
            Samples::U8(v) => v.clone(),
            Samples::U16(v) => v.iter().map(|&x| (x >> 8) as u8).collect(),
        })
        .collect();
    assert_eq!(rgb.len(), 3);
    let pixel = |i: usize, j: usize| rgb.iter().map(|p| p[j * w + i]).collect::<Vec<u8>>();
    let want = pixel(12, 88);
    let mut seen = 0;
    for j in 0..h {
        for i in 0..w {
            if let Some(((2, 3), true)) = t1_class(i, j) {
                let got = pixel(i, j);
                let close = got.iter().zip(&want).all(|(&a, &b)| a.abs_diff(b) <= 1);
                assert!(close, "({i}, {j}): {got:?} ≠ the anchor {want:?}");
                seen += 1;
            }
        }
    }
    assert!(seen > 0, "no pixel of the class (2, 3)");
}

/// The page of [`tiles_follow_lattice`]: a shading on the square 5…45 of a 50 × 50 cell, with its
/// function as object 6, the content `sh` of a tiling pattern with the pattern matrix `pattern`,
/// filled over the whole 200 pt page; `direct`: the same `sh` under `pattern` as the CTM, the tile
/// of the lattice index (0, 0). `nest`: the pattern, with the step 1000 (one tile per cell), fills
/// the 100 × 100 cell of an outer pattern of the matrix `[1 0 0 1 7 9]`, which fills the page.
fn tile_page(
    [shading, function]: &[Vec<u8>; 2],
    pattern: [f64; 6],
    nest: bool,
    direct: bool,
) -> Vec<u8> {
    let [a, b, c, d, e, f] = pattern;
    let (outer, step, name) = if nest {
        ("1 0 0 1 7 9 cm ", 1000, "T1")
    } else {
        ("", 50, "T0")
    };
    let content = if direct {
        format!("q {outer}{a} {b} {c} {d} {e} {f} cm /Sh0 sh Q")
    } else {
        format!("/Pattern cs /{name} scn 0 0 200 200 re f")
    };
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = "/Shading << /Sh0 5 0 R >> /Pattern << /T0 7 0 R /T1 8 0 R >>".into();
    pdf.objects.extend([shading.clone(), function.clone()]);
    pdf.objects.push(stream(
        &format!(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 50 50] /XStep {step} \
             /YStep {step} /Matrix [{a} {b} {c} {d} {e} {f}] \
             /Resources << /Shading << /Sh0 5 0 R >> >>"
        ),
        b"/Sh0 sh",
    ));
    pdf.objects.push(stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100 \
         /Matrix [1 0 0 1 7 9] /Resources << /Pattern << /T0 7 0 R >> >>",
        b"/Pattern cs /T0 scn 0 0 100 100 re f",
    ));
    pdf.bytes()
}

/// A shading of type 1 (D1: the tile shift of `func::chain` and the cell raster shift of the paint
/// pass) and of type 6 (the shift of the pixels asked of the cells) in a tiling pattern. A tile is
/// the shading of the lattice index (0, 0) moved by its lattice offset (ISO 32000-2 8.7.3.1): a
/// pixel painted by the direct `sh` under the pattern matrix and the pixel one or more lattice
/// steps away on the pattern page, when painted, carry the same C and M within 1 level. The steps
/// are whole device pixels at 72 ppi: (50·0.6, −50·0.8) and (−50·0.8, −50·0.6) for the turned
/// lattice (the path without the cell raster), (50, 0) and (0, −50) for the axis-aligned one (the
/// cell raster), (100, 0) and (0, −100) for the turned pattern in the cell of an axis-aligned one
/// (a non-zero tile shift without the cell raster).
///
#[test]
fn tiles_follow_lattice() {
    let function = |domain: &str, code: &[u8]| {
        stream(
            &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
            code,
        )
    };
    // `x y → x y 0 1` over the square; `t → t 1−t 0 1` over the same square as a patch.
    let type1 = [
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Matrix [40 0 0 40 5 5] /Function 6 0 R >>"
            .to_vec(),
        function("0 1 0 1", b"{ 0 1 }"),
    ];
    let (zero, side) = ([0.0; 4], [5.0, 55.0 / 3.0, 95.0 / 3.0, 45.0]);
    let square = sum_of((side, zero), (zero, side));
    let type6 = [
        patch_shading(6, &[(square, [0.03, 0.62, 0.97, 0.4])], 0, [0.0, 60.0]),
        function("0 1", b"{ dup 1 exch sub 0 1 }"),
    ];
    let lattices = [
        (
            [0.6, 0.8, -0.8, 0.6, 100.0, 60.0],
            false,
            [(30, -40), (-40, -30)],
        ),
        ([1.0, 0.0, 0.0, 1.0, 7.0, 9.0], false, [(50, 0), (0, -50)]),
        (
            [0.6, 0.8, -0.8, 0.6, 50.0, 20.0],
            true,
            [(100, 0), (0, -100)],
        ),
    ];
    let cases = [(1, &type1), (6, &type6)]
        .into_iter()
        .flat_map(|(kind, shading)| lattices.map(|lattice| (kind, shading, lattice)));
    for (kind, shading, (pattern, nest, [(ax, ay), (bx, by)])) in cases {
        let one = draw(&tile_page(shading, pattern, nest, true), false).unwrap();
        let many = draw(&tile_page(shading, pattern, nest, false), false).unwrap();
        let (w, h) = (i64::from(one.plates.width), i64::from(one.plates.height));
        let plates = |r: &Rendered| [&b"Cyan"[..], b"Magenta", b"Black"].map(|n| levels(r, n));
        let (one, many) = (plates(&one), plates(&many));
        let mut tiles = std::collections::BTreeSet::new();
        for j in 0..h {
            for i in 0..w {
                let at = usize::try_from(j * w + i).unwrap();
                if one[2][at] == 0 {
                    continue;
                }
                for m in -6..=6 {
                    for n in -6..=6 {
                        let (x, y) = (i + m * ax + n * bx, j + m * ay + n * by);
                        if (m, n) == (0, 0) || !(0..w).contains(&x) || !(0..h).contains(&y) {
                            continue;
                        }
                        let to = usize::try_from(y * w + x).unwrap();
                        if many[2][to] == 0 {
                            continue;
                        }
                        for p in 0..2 {
                            assert!(
                                one[p][at].abs_diff(many[p][to]) <= 1,
                                "type {kind}, {pattern:?}: plate {p}, ({i}, {j}) {} ≠ tile \
                                 ({m}, {n}) at ({x}, {y}) {}",
                                one[p][at],
                                many[p][to]
                            );
                        }
                        tiles.insert((m, n));
                    }
                }
            }
        }
        assert!(
            tiles.len() >= 3,
            "type {kind}, {pattern:?}: tiles compared {tiles:?}"
        );
    }
}

/// Every type 1 pixel charges one call of its function to `function_ops` before it evaluates; the
/// limit trips at a pixel with `need` = what was spent + the cost of one call. The cost of one call
/// is the first need under a limit of nothing; the pixels are the calls, and [`computed_pixels`]
/// holds `Spent::pixels` to them.
#[test]
fn type1_charges_each_pixel() {
    let ops = |doc: &ifpdf_model::Document, limit: u64| {
        let page = doc.page(1).unwrap().unwrap();
        let mut o = Options::new(72);
        o.color.function_ops = limit;
        let (result, spent, _) = ifpdf_render::render_measured(doc, &page, &o);
        match result {
            Err(Error::Limit {
                what: "function_ops",
                need,
                ..
            }) => need - spent.color.function_ops,
            other => panic!("expected the function_ops limit, got {:?}", other.err()),
        }
    };
    let mut program = String::from("{ ");
    for _ in 0..500 {
        program.push_str("dup pop ");
    }
    program.push_str("pop }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
        program.as_bytes(),
    );
    let shading = "<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [0 1 0 1] \
                   /Matrix [100 0 0 100 0 0] /Function 6 0 R >>";
    let pdf = sh_page(MB, "/Sh0 sh", shading, vec![function], "");
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let (ok, spent, _) = ifpdf_render::render_measured(&doc, &page, &Options::new(72));
    ok.unwrap();
    let cost = ops(&doc, 0);
    assert!(computed_pixels(&spent, cost) > 0);
    assert_eq!(ops(&doc, 1_000_000), cost);
}

/// The pixels of a page of one shading that computes each of them, from the calls of its function at
/// `cost`: `Spent::pixels` counts 65 for each and 64 for each segment.
fn computed_pixels(spent: &ifpdf_render::Spent, cost: u64) -> u64 {
    assert_eq!(spent.color.function_ops % cost, 0, "{spent:?}");
    let n = spent.color.function_ops / cost;
    let segments = spent.pixels.checked_sub(65 * n);
    assert!(
        segments.is_some_and(|rest| rest > 0 && rest % 64 == 0),
        "{n} pixels: {spent:?}"
    );
    n
}

/// A type 1 shading faults for the pixels of the middle of the page's top half, by its function,
/// by the tint transform of its space, and by its function in a pattern with a `/Background`. The
/// render equals its twin, the function without a fault under a clip of the rest (over the
/// background): the pixels right of a fault and below it are painted in place. The fault is noted
/// once.
#[test]
fn type1_fault_pixels() {
    // The rest of the page: its bottom half and the two sides of the top one.
    const REST: &str = "0 0 100 50 re 0 50 20 50 re 70 50 30 50 re W n";
    const FAULTS: &str = "2 copy 0.5 gt exch dup 0.2 gt exch 0.7 lt and and";
    let four = "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]";
    let cmyk = |fault: &str| {
        let program = format!("{{ {fault} 2 copy mul 0.2 }}");
        ("/DeviceCMYK", vec![stream(four, program.as_bytes())])
    };
    let spot = |fault: &str| {
        let program = format!("{{ {fault} mul 0.4 mul }}");
        let tint = "{ dup 0.5 gt { -1 sqrt pop } if dup 0.5 mul 0 0 }";
        let objects = vec![
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
                program.as_bytes(),
            ),
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                tint.as_bytes(),
            ),
        ];
        ("[/Separation /Spot /DeviceCMYK 7 0 R]", objects)
    };
    let page = |content: &str, (space, functions): (&str, Vec<Vec<u8>>), background: &str| {
        let mut pdf = Pdf::new(MB, content);
        pdf.resources = "/Shading << /Sh0 5 0 R >> /Pattern << /P0 << /PatternType 2 \
                         /Shading 5 0 R >> >>"
            .into();
        pdf.objects = vec![
            format!(
                "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] \
                 /Matrix [100 0 0 100 0 0]{background} /Function 6 0 R >>"
            )
            .into_bytes(),
        ];
        pdf.objects.extend(functions);
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut o = Options::new(72);
        o.draft = true;
        o.unavailable = vec![b"Spot".to_vec()];
        render(&doc, &page, &o).unwrap()
    };
    let fault = format!("{FAULTS} {{ -1 sqrt pop }} if");
    let beyond = format!("{FAULTS} {{ pop pop 5 1 }} if");
    let fill = "/Pattern cs /P0 scn 0 0 100 100 re f";
    let shaded = format!("{REST} /Sh0 sh");
    let filled = format!("0 0.6 0 0 k 0 0 100 100 re f {REST} {fill}");
    let ground = " /Background [0 0.6 0 0]";
    for (name, own, twin) in [
        (
            "function",
            page("/Sh0 sh", cmyk(&fault), ""),
            page(&shaded, cmyk(""), ""),
        ),
        (
            "tint",
            page("/Sh0 sh", spot(&beyond), ""),
            page(&shaded, spot(""), ""),
        ),
        (
            "background",
            page(fill, cmyk(&fault), ground),
            page(&filled, cmyk(""), ""),
        ),
    ] {
        assert_eq!(hash_of(&own), hash_of(&twin), "{name}");
        let repairs = |r: &Rendered| {
            r.repairs
                .iter()
                .filter(|w| w.code == "pdf.gs_repair")
                .map(|w| w.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(repairs(&own).len(), 1, "{name}: {:?}", repairs(&own));
        assert!(repairs(&twin).is_empty(), "{name}: {:?}", repairs(&twin));
    }
}

/// A type 4 mesh with 16-bit coordinates over 0 to 100 and 16-bit `t`; `records`: the flag, the
/// point and `t` of each vertex. The page draws it by `sh`.
fn flagged_page(records: &[(u8, [f64; 2], f64)], function: &str) -> Vec<u8> {
    let mut data = Vec::new();
    for &(flag, point, t) in records {
        data.push(flag);
        for v in [point[0] / 100.0, point[1] / 100.0, t] {
            data.extend(((v * 65535.0).round() as u16).to_be_bytes());
        }
    }
    let head = "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 /BitsPerComponent 16 \
                /BitsPerFlag 8 /Decode [0 100 0 100 0 1] /Function 6 0 R";
    let mut pdf = Pdf::new(MB, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects = vec![stream(head, &data), function.as_bytes().to_vec()];
    pdf.bytes()
}

/// A function of 8 steps of `t`, each of one cyan: a tenth more than the step before.
fn eight_steps() -> String {
    let step = |k: usize| {
        format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{0} 0 0 0] /C1 [{0} 0 0 0] /N 1 >>",
            (k + 1) as f64 / 10.0
        )
    };
    format!(
        "<< /FunctionType 3 /Domain [0 1] /Bounds [.125 .25 .375 .5 .625 .75 .875] \
         /Encode [{}] /Functions [{}] >>",
        "0 1 ".repeat(8),
        (0..8).map(step).collect::<String>()
    )
}

/// Each pixel of a type 4 mesh, a turned triangle and one joined to it by flag 1, has the value of
/// the function at its centre (ISO 32000-2 8.7.4.5.5): with a stitched function of 8 steps the
/// colour of the step of `t` there, computed here from the vertices.
#[test]
fn mesh_pixel_takes_centre_value() {
    let function = eight_steps();
    let corners = [
        ([12.0, 20.0], 0.02),
        ([83.0, 9.0], 0.98),
        ([31.0, 88.0], 0.4),
        ([95.0, 93.0], 0.9),
    ];
    let flags = [0, 0, 0, 1];
    let records: Vec<_> = (flags.iter().zip(corners))
        .map(|(&f, (p, t))| (f, p, t))
        .collect();
    let r = draw(&flagged_page(&records, &function), false).unwrap();
    let cyan = levels(&r, b"Cyan");
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut seen = [0; 8];
    for j in 0..100usize {
        for i in 0..100usize {
            let p = [i as f64 + 0.5, 99.5 - j as f64];
            let [_, (b, _), (c, _), _] = corners;
            let shared = cross(b, c, p).abs() / (b[0] - c[0]).hypot(b[1] - c[1]);
            for k in [0, 1] {
                let [(a, ta), (b, tb), (c, tc)] = [corners[k], corners[k + 1], corners[k + 2]];
                let area = cross(a, b, c);
                let (wb, wc) = (cross(a, p, c) / area, cross(a, b, p) / area);
                if wb < 0.0 || wc < 0.0 || wb + wc > 1.0 || shared <= 1.0 {
                    continue;
                }
                let t = 8.0 * (ta + wb * (tb - ta) + wc * (tc - ta));
                // The vertices are 16-bit numbers.
                if (t - t.round()).abs() < 1e-3 {
                    continue;
                }
                let step = t as usize;
                let want = 25.5 * (step + 1) as f64;
                let got = cyan[j * 100 + i];
                assert!(
                    (f64::from(got) - want).abs() <= 1.0,
                    "({i}, {j}): {got}, {want}"
                );
                seen[step] += 1;
            }
        }
    }
    assert!(seen.iter().all(|&n| n > 50), "{seen:?}");
}

/// A patch by its poles `P[v][u]`, by rows of `v`.
type Poles = [[[f64; 2]; 4]; 4];

/// The poles of the map whose x and y are a polynomial of `u` and one of `v` in Bézier form.
fn sum_of(x: ([f64; 4], [f64; 4]), y: ([f64; 4], [f64; 4])) -> Poles {
    [0, 1, 2, 3].map(|v| [0, 1, 2, 3].map(|u| [x.0[u] + x.1[v], y.0[u] + y.1[v]]))
}

/// A shading of patches of type 6 or 7 in DeviceCMYK, its function object 6, with 16-bit coordinates
/// over `lo` to `hi` and 16-bit `t` of the corners (u, v) = (0, 0), (0, 1), (1, 1), (1, 0), each with
/// the flag.
fn patch_shading(kind: u8, patches: &[(Poles, [f64; 4])], flag: u8, [lo, hi]: [f64; 2]) -> Vec<u8> {
    let border = [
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
    let inner = [(1, 1), (2, 1), (2, 2), (1, 2)];
    let mut data = Vec::new();
    for (p, t) in patches {
        data.push(flag);
        let inner = inner.iter().filter(|_| kind == 7);
        let points = border.iter().chain(inner).flat_map(|&(v, u)| p[v][u]);
        for v in points.map(|v| (v - lo) / (hi - lo)).chain(*t) {
            data.extend(((v * 65535.0).round() as u16).to_be_bytes());
        }
    }
    let head = format!(
        "/ShadingType {kind} /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 /BitsPerComponent 16 \
         /BitsPerFlag 8 /Decode [{lo} {hi} {lo} {hi} 0 1] /Function 6 0 R"
    );
    stream(&head, &data)
}

/// A page of the patches of [`patch_shading`], drawn by `sh`.
fn patch_page(
    kind: u8,
    patches: &[(Poles, [f64; 4])],
    flag: u8,
    function: &str,
    (media, range): (&str, [f64; 2]),
) -> Vec<u8> {
    let mut pdf = Pdf::new(media, "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects = vec![
        patch_shading(kind, patches, flag, range),
        function.as_bytes().to_vec(),
    ];
    pdf.bytes()
}

/// Each pixel of a patch has the value of the function at the `(u, v)` of its centre (ISO 32000-2
/// 8.7.4.5.7, 8.7.4.5.8), where the patch folds at the largest `v`, then the largest `u`: the
/// colour of the step of `t` there, computed here by the inverse of the map. A pixel within 0.1
/// pixel of a step, of the border or of the fold is not asked.
#[test]
fn patch_pixel_takes_exact_value() {
    let function = eight_steps();
    let (x0, y0, w, h) = (10.0, 8.0, 70.0, 84.0);
    let line = |a: f64, w: f64| [a, a + w / 3.0, a + 2.0 * w / 3.0, a + w];
    // 4w·t(1 − t).
    let arch = |a: f64, w: f64| [a, a + 4.0 * w / 3.0, a + 4.0 * w / 3.0, a];
    let zero = [0.0; 4];
    // 40·v(1 − v).
    let bend = [0.0, 40.0 / 3.0, 40.0 / 3.0, 0.0];
    let inside = |t: f64| (0.0..=1.0).contains(&t).then_some(t);
    let upper = |t: f64| inside(t).map(|t| (1.0 + (1.0 - t).sqrt()) / 2.0);
    let bent = move |[x, y]: [f64; 2]| {
        let v = inside((y - y0) / h)?;
        Some((inside((x - x0 - 40.0 * v * (1.0 - v)) / w)?, v))
    };
    let fold_v = move |[x, y]: [f64; 2]| Some((inside((x - x0) / w)?, upper((y - y0) / h)?));
    let fold_u = move |[x, y]: [f64; 2]| Some((upper((x - x0) / w)?, inside((y - y0) / h)?));
    type Back<'a> = &'a dyn Fn([f64; 2]) -> Option<(f64, f64)>;
    let cases: [(&str, u8, Poles, Back); 4] = [
        (
            "bent",
            7,
            sum_of((line(x0, w), bend), (zero, line(y0, h))),
            &bent,
        ),
        (
            "bent",
            6,
            sum_of((line(x0, w), bend), (zero, line(y0, h))),
            &bent,
        ),
        (
            "folded in v",
            7,
            sum_of((line(x0, w), zero), (zero, arch(y0, h))),
            &fold_v,
        ),
        (
            "folded in u",
            7,
            sum_of((arch(x0, w), zero), (zero, line(y0, h))),
            &fold_u,
        ),
    ];
    let [t00, t01, t11, t10] = [0.03, 0.62, 0.97, 0.4];
    for (name, kind, poles, back) in cases {
        let pdf = patch_page(
            kind,
            &[(poles, [t00, t01, t11, t10])],
            0,
            &function,
            (MB, [-100.0, 300.0]),
        );
        let cyan = levels(&draw(&pdf, false).unwrap(), b"Cyan");
        let step = |p: [f64; 2]| {
            let (u, v) = back(p)?;
            let t = (1.0 - v) * ((1.0 - u) * t00 + u * t10) + v * ((1.0 - u) * t01 + u * t11);
            Some((8.0 * t) as usize)
        };
        let mut seen = 0;
        for j in 0..100usize {
            for i in 0..100usize {
                let (x, y) = (i as f64 + 0.5, 99.5 - j as f64);
                let Some(own) = step([x, y]) else { continue };
                let around = (0..16).map(|k| f64::from(k) * std::f64::consts::TAU / 16.0);
                if !(around.map(|z| step([x + 0.1 * z.cos(), y + 0.1 * z.sin()])))
                    .all(|near| near == Some(own))
                {
                    continue;
                }
                let want = 25.5 * (own + 1) as f64;
                let got = cyan[j * 100 + i];
                assert!(
                    (f64::from(got) - want).abs() <= 1.0,
                    "type {kind}, {name}, ({i}, {j}): {got}, {want}"
                );
                seen += 1;
            }
        }
        assert!(seen > 4500, "type {kind}, {name}: {seen}");
    }
}

/// Patches with a corner `t` outside the domain of the function give one note a shading that the
/// standard counts (ISO 32000-2 7.10.1, 8.7.4.5.7), the same patches over a domain that holds every
/// `t` none.
#[test]
fn patch_corner_outside_domain_notes_once() {
    let line = |a: f64| [a, a + 10.0, a + 20.0, a + 30.0];
    let zero = [0.0; 4];
    let patches = [10.0, 50.0].map(|x| {
        (
            sum_of((line(x), zero), (zero, line(20.0))),
            [0.1, 0.7, 0.9, 0.4],
        )
    });
    let noted = |domain: &str| {
        let function = FL.replace("/Domain [0 1]", domain);
        let page = patch_page(6, &patches, 0, &function, (MB, [0.0, 100.0]));
        let mut all = notes(&draw(&page, false).unwrap());
        all.retain(|(code, text)| code == "pdf.by_standard" && text.contains("8.7.4.5.7"));
        all.len()
    };
    assert_eq!([noted("/Domain [0 .5]"), noted("/Domain [0 1]")], [1, 0]);
}

/// Of a flag of type 4 the two lowest bits alone count (ISO 32000-2 Table 81), with one note
/// against gs; the flags of the second and the third vertex are ignored (8.7.4.5.5) and give none.
///
#[test]
fn mesh_flag_high_bits() {
    let page = |flags: [u8; 5]| {
        let vertices = [
            ([10.0, 10.0], 0.1),
            ([50.0, 15.0], 0.9),
            ([20.0, 60.0], 0.5),
            ([70.0, 65.0], 0.2),
            ([30.0, 95.0], 0.8),
        ];
        let records: Vec<_> = (flags.iter().zip(vertices))
            .map(|(&f, (p, t))| (f, p, t))
            .collect();
        draw(&flagged_page(&records, FL), false).unwrap()
    };
    let (high, plain) = (page([4, 0, 0, 5, 6]), page([0, 0xfc, 0x85, 1, 2]));
    assert_eq!(high.plates, plain.plates);
    assert!(levels(&high, b"Cyan").iter().filter(|&&v| v > 0).count() > 1500);
    let notes = |r: &Rendered| {
        let flags = r.warnings.iter().filter(|w| w.text.contains("edge flag"));
        flags.map(|w| w.code).collect::<Vec<_>>()
    };
    assert_eq!(notes(&high), ["pdf.by_standard"]);
    assert_eq!(notes(&plain), [""; 0]);
}

/// A mesh pays one call of its function a painted pixel, and paints the pixels of its elements
/// alone, each strip pixel once: a triangle its area, perimeter and 4 more. A limit in the middle
/// stops at one call, though the pixels are charged together. The second page is a lattice of cells
/// half a pixel wide: 2.12 pixels an element, since a strip is half a pixel longer at both ends; a
/// painted box is 2.24, strips counted twice 4.6. The third (P2, T5) is a folded patch of type 6
/// whose flag is 4, as good as 0 with no note: it pays one call a pixel too, not one a sheet.
///
#[test]
fn mesh_charges_each_pixel() {
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup dup mul exch dup 1 exch sub 0 }",
    );
    let function = String::from_utf8(function).unwrap();
    let triangle = flagged_page(
        &[
            (0, [0.0, 0.0], 0.0),
            (0, [99.0, 0.0], 0.5),
            (0, [0.0, 99.0], 1.0),
        ],
        &function,
    );
    let mut data = Vec::new();
    for k in 0..200 * 200u32 {
        data.extend([(k % 200) as u8, (k / 200) as u8, (k * 7) as u8]);
    }
    let mut lattice = Pdf::new(MB, "/Sh0 sh");
    lattice.resources = "/Shading << /Sh0 5 0 R >>".into();
    lattice.objects = vec![
        stream(
            "/ShadingType 5 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /VerticesPerRow 200 /Decode [0.1 127.6 0.2 127.7 0 1] /Function 6 0 R",
            &data,
        ),
        function.clone().into_bytes(),
    ];
    let area = 99.0 * 99.0 / 2.0;
    // y = 10 + 320·v(1 − v), one third of it in the poles.
    let arch = [10.0, 10.0 + 320.0 / 3.0, 10.0 + 320.0 / 3.0, 10.0];
    let across = [10.0, 10.0 + 70.0 / 3.0, 10.0 + 140.0 / 3.0, 80.0];
    let poles = sum_of((across, [0.0; 4]), ([0.0; 4], arch));
    let folded = [(poles, [0.1, 0.9, 0.3, 0.6])];
    let folded = patch_page(6, &folded, 4, &function, (MB, [-100.0, 300.0]));
    let own = draw(&folded, false).unwrap();
    assert!(!notes(&own).iter().any(|(_, text)| text.contains("flag")));
    let painted = |r: &Rendered| {
        let inks = [b"Cyan".as_slice(), b"Magenta", b"Yellow"].map(|name| covered(r, name));
        (0..inks[0].len())
            .filter(|&k| inks.iter().any(|ink| ink[k]))
            .count() as u64
    };
    let folded_pixels = painted(&own);
    for (pdf, bound) in [
        (triangle, area + 99.0 * (2.0 + 2f64.sqrt()) + 4.0),
        (lattice.bytes(), 2.2 * (2.0 * 199.0 * 199.0)),
        (folded.clone(), 70.0 * 80.0 + 2.0 * (70.0 + 80.0) + 4.0),
    ] {
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let run = |limit: Option<u64>| {
            let mut o = Options::new(72);
            if let Some(limit) = limit {
                o.color.function_ops = limit;
            }
            let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &o);
            let need = match result {
                Ok(_) => None,
                Err(Error::Limit {
                    what: "function_ops",
                    need,
                    ..
                }) => Some(need),
                Err(other) => panic!("{other}"),
            };
            (need, spent)
        };
        // The first call alone, over a limit of nothing.
        let cost = run(Some(0)).0.unwrap();
        let (need, spent) = run(None);
        assert_eq!(need, None);
        let n = computed_pixels(&spent, cost);
        assert!(
            cost > 1 && n > 4000 && n as f64 <= bound,
            "{n} pixels: {spent:?}"
        );
        if pdf == folded {
            assert_eq!(n, folded_pixels, "a call a pixel");
        }
        let half = n / 2 * cost;
        assert_eq!(run(Some(half)).0, Some(half + cost));
    }
}

/// The cells of a patch count in `shade_pieces`, one for 16, where they meet the drawing rectangle.
/// A hundred patches with 16 points on a line of 1,600 pixels paint two rows. Along each parameter
/// their second derivative is 6 · 1,600 pixels, so the cells stay within 1/16 pixel at 256 × 256 of
/// them: 4,096 a patch. A type 7 patch of 300 pixels, one corner at 10,000, has 65,536 blocks of 16
/// cells, of which the page of 100 pixels meets a part.
#[test]
fn patch_cells_have_a_price() {
    let function = eight_steps();
    let run = |pdf: &[u8], ppi: u32, limit: Option<u64>| {
        let doc = open(pdf);
        let page = doc.page(1).unwrap().unwrap();
        let mut o = Options::new(ppi);
        if let Some(limit) = limit {
            o.limits.shade_pieces = limit;
        }
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &o);
        (result.map(|_| ()), spent.shade_pieces)
    };
    let half = [0.0, 40.0, 0.0, 40.0];
    let line = sum_of(([10.0, 50.0, 10.0, 50.0], half), ([1.0; 4], [0.0; 4]));
    let line = patch_page(
        7,
        &vec![(line, [0.1, 0.9, 0.3, 0.6]); 100],
        0,
        &function,
        ("0 0 100 2", [0.0, 100.0]),
    );
    let cells = 100 * 256 * 256 / 16;
    let (result, pieces) = run(&line, 1440, None);
    assert!(result.is_ok() && pieces > cells, "{pieces}: {result:?}");
    let (result, _) = run(&line, 1440, Some(cells));
    assert!(
        matches!(
            result,
            Err(Error::Limit {
                what: "shade_pieces",
                ..
            })
        ),
        "{result:?}"
    );
    let side = [0.0, 100.0, 200.0, 300.0];
    let mut square = sum_of((side, [0.0; 4]), ([0.0; 4], side));
    square[3][3] = [10_000.0; 2];
    let far = [(square, [0.5; 4])];
    let far = patch_page(7, &far, 0, &function, (MB, [0.0, 10_000.0]));
    let (result, pieces) = run(&far, 72, None);
    assert!(
        result.is_ok() && (4_096..32_768).contains(&pieces),
        "{pieces}: {result:?}"
    );
}

/// A rectangle of 40 × 30 pixels by one type of each of the four writers of pixels. A pixel of
/// types 1, 5 and 6 is computed and counts 65, so the page is over 64 for each of the 1,200; one of
/// type 2 counts 1. A piece of each counts one in `shade_pieces`; the patch has one cell, which
/// counts nothing.
#[test]
fn a_computed_pixel_and_a_piece_of_a_patch_have_a_price() {
    const N: u64 = 40 * 30;
    let space = "/ColorSpace /DeviceGray";
    let mesh = "/BitsPerCoordinate 8 /BitsPerComponent 8 /Decode [0 255 0 255 0 1]";
    let two = "/FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1";
    let mut patch = vec![0u8];
    for (x, y) in [
        (10, 10),
        (10, 20),
        (10, 30),
        (10, 40),
        (23, 40),
        (37, 40),
        (50, 40),
        (50, 30),
        (50, 20),
        (50, 10),
        (37, 10),
        (23, 10),
    ] {
        patch.extend([x, y]);
    }
    patch.extend([100; 4]);
    let lattice = [[10, 10, 0], [50, 10, 80], [10, 40, 160], [50, 40, 240]];
    for (kind, shading, data, computed, pieces) in [
        (
            1,
            format!("<< /ShadingType 1 {space} /Domain [0 100 0 100] /Function 6 0 R >>")
                .into_bytes(),
            stream(
                "/FunctionType 4 /Domain [0 100 0 100] /Range [0 1]",
                b"{ add 200 div }",
            ),
            true,
            None,
        ),
        (
            2,
            format!("<< /ShadingType 2 {space} /Coords [0 0 100 0] /Function 6 0 R >>")
                .into_bytes(),
            format!("<< {two} >>").into_bytes(),
            false,
            None,
        ),
        (
            5,
            stream(
                &format!("/ShadingType 5 {space} {mesh} /VerticesPerRow 2"),
                &lattice.concat(),
            ),
            b"null".to_vec(),
            true,
            Some(8),
        ),
        (
            6,
            stream(
                &format!("/ShadingType 6 {space} {mesh} /BitsPerFlag 8"),
                &patch,
            ),
            b"null".to_vec(),
            true,
            Some(9),
        ),
    ] {
        let mut pdf = Pdf::new(MB, "10 10 40 30 re W n /Sh0 sh");
        pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
        pdf.objects = vec![shading, data];
        let spent = draw(&pdf.bytes(), false).unwrap().spent;
        assert_eq!(spent.pixels > 64 * N, computed, "type {kind}: {spent:?}");
        assert!(spent.pixels >= N, "type {kind}: {spent:?}");
        if let Some(pieces) = pieces {
            assert_eq!(spent.shade_pieces, pieces, "type {kind}");
        }
    }
}

/// `/ICCBased 5 0 R` has the stream `profile`.
///
///
///
fn rare_page(space: &str, c: &[f64], profile: Vec<u8>, table: Option<&[u8]>) -> Vec<u8> {
    let list = |c: &[f64]| c.iter().map(|v| format!("{v} ")).collect::<String>();
    let pairs = list(&c.iter().flat_map(|&v| [v, v]).collect::<Vec<_>>());
    let function = format!(
        "<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [{0}] /C1 [{0}] >>",
        list(c)
    );
    let mesh = |space: &str, decode: &str, n: usize| {
        let mut data = Vec::new();
        for (x, y) in [(40, 0), (60, 0), (40, 20), (60, 0), (40, 20), (60, 20)] {
            data.extend([0, x, y]);
            data.resize(data.len() + n, 0);
        }
        stream(
            &format!(
                "/ShadingType 4 /BitsPerFlag 8 /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /Decode [0 255 0 255 {decode}] /ColorSpace {space}"
            ),
            &data,
        )
    };
    let mut content = format!(
        "/C cs {} scn 0 0 20 20 re f q 20 0 20 20 re W n /A sh Q /M sh \
         /Pattern cs /P scn 100 0 20 20 re f",
        list(c)
    );
    let mut spaces = format!("/C {space}");
    let mut objects = vec![
        profile,
        t2(space, "20 0 40 0", "false false", &function, "").into_bytes(),
        mesh(space, &pairs, c.len()),
        format!(
            "<< /PatternType 2 /Shading {} >>",
            t2(
                space,
                "100 0 101 0",
                "false false",
                &function,
                &format!(" /Background [{}]", list(c))
            )
        )
        .into_bytes(),
    ];
    if let Some(table) = table {
        let hex: String = table.iter().map(|b| format!("{b:02X}")).collect();
        let indexed = format!("[/Indexed {space} 0 <{hex}>]");
        spaces += &format!(" /X {indexed}");
        objects.push(mesh(&indexed, "0 0", 1));
        content += " /X cs 0 scn 120 0 20 20 re f q 1 0 0 1 100 0 cm /N sh Q";
    }
    let mut pdf = Pdf::new("0 0 160 20", &content);
    pdf.resources = format!(
        "/ColorSpace << {spaces} >> /Shading << /A 6 0 R /M 7 0 R /N 9 0 R >> \
         /Pattern << /P 8 0 R >>"
    );
    pdf.objects = objects;
    pdf.bytes()
}

/// A shading colour is the fill colour of the same numbers (ISO 32000-2 Table 65, 8.6.5.4),
/// whatever the `/Range`: a reversed one, one of a profile that is not used, one over a Lab
/// `/Alternate`. The axial shading, the mesh and the `/Background` against the fill, the Indexed
/// mesh against the Indexed fill (8.6.6.3), within 1 of 255 on every plate; each is clamped on a
/// path of its own. The notes: a shading that leaves the fill's colour says so, and the entry of an
/// Indexed mesh is not said to be b/255 where the profile is not used.
#[test]
fn shading_of_a_rare_range_is_the_fill() {
    const BAD: &[u8] = b"not a profile";
    const ICC: &str = "[/ICCBased 5 0 R]";
    let lab =
        |white: &str, range: &str| format!("[/Lab << /WhitePoint [{white}] /Range [{range}] >>]");
    let (d50, d65) = ("0.9642 1 0.8249", "0.9505 1 1.089");
    let (rev, far) = ("20 -20 -20 20", "200 -200 -100 100");
    let alternate = lab(d50, "-100 100 -100 100");
    let rgb = |range: &str, data: &[u8]| stream(&format!("/N 3 /Range [{range}]"), data);
    let out = "20 -20 20 -20 20 -20";
    let over_lab = |range: &str| {
        let keys = format!("/N 3 /Range [{range}] /Alternate {alternate}");
        stream(&keys, BAD)
    };
    let spot = "/N 1 /Range [1 0] /Alternate [/Separation /Under /DeviceCMYK \
                << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 1 0 0] >>]";
    let index = "/N 1 /Range [0 3] /Alternate [/Indexed /DeviceRGB 3 <000000FF000000FF000000FF>]";
    let bytes = [153u8, 128, 128];
    let (axial, mesh, background) = ((30, 10), (44, 14), (115, 10));
    let (all, one) = (&[axial, mesh, background][..], &[background][..]);
    type Row<'a> = (
        &'a str,
        String,
        &'a [f64],
        Vec<u8>,
        Option<&'a [u8]>,
        &'a [(usize, usize)],
    );
    let rows: Vec<Row> = vec![
        (
            "r_bad_rev",
            ICC.into(),
            &[0.4, 0.8, 0.2],
            rgb("1 0 0 1 0 1", BAD),
            Some(&[102, 204, 51]),
            all,
        ),
        (
            "l_alt_dark",
            ICC.into(),
            &[60.0, 40.0, -30.0],
            over_lab("0 50 -100 100 -100 100"),
            Some(&[153, 178, 89]),
            all,
        ),
        (
            "r_good_out1",
            ICC.into(),
            &[1.0, 1.0, 1.0],
            rgb(out, SRGB),
            Some(&[102, 204, 51]),
            all,
        ),
        (
            "r_good_out",
            ICC.into(),
            &[0.4, 0.4, 0.4],
            rgb(out, SRGB),
            Some(&[102, 204, 51]),
            all,
        ),
        (
            "l_rev_50",
            lab(d50, rev),
            &[60.0, 0.0, 0.0],
            b"null".to_vec(),
            Some(&bytes),
            all,
        ),
        (
            "l_rev_65",
            lab(d65, rev),
            &[60.0, 0.0, 0.0],
            b"null".to_vec(),
            Some(&bytes),
            all,
        ),
        (
            "l_far_65",
            lab(d65, far),
            &[60.0, 0.0, 0.0],
            b"null".to_vec(),
            Some(&bytes),
            all,
        ),
        (
            "s_alt_rev",
            ICC.into(),
            &[0.4],
            stream(spot, BAD),
            None,
            all,
        ),
        ("x_alt", ICC.into(), &[2.0], stream(index, BAD), None, one),
    ];
    for (name, space, c, profile, table, cells) in rows {
        let r = drawn(&rare_page(&space, c, profile, table));
        let notes = notes(&r);
        match name {
            "r_bad_rev" | "l_alt_dark" => assert!(
                !notes.iter().any(|(_, text)| text.contains("for a mesh")),
                "{name}: {notes:?}"
            ),
            "x_alt" => assert!(
                notes.iter().any(|(code, _)| code == "pdf.gs_limit"),
                "{name}: {notes:?}"
            ),
            _ => {}
        }
        let names: Vec<&[u8]> = r.plates.planes.iter().map(|p| p.name.as_bytes()).collect();
        let at = |(x, y): (usize, usize)| -> Vec<u8> {
            let level = |name: &&[u8]| levels(&r, name)[y * r.plates.width as usize + x];
            names.iter().map(level).collect()
        };
        let mut pairs: Vec<_> = cells.iter().map(|&cell| (cell, (10, 10))).collect();
        if table.is_some() {
            pairs.push(((144, 14), (130, 10)));
        }
        for (cell, fill) in pairs {
            let (got, want) = (at(cell), at(fill));
            assert!(
                got.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 1),
                "{name}, the cell at {cell:?}: {got:?}, the fill {want:?}"
            );
        }
    }
    // The normalization of the subdivision too: a gradient over the Lab `/Alternate` is the one
    // straight in it.
    let gradient = |space: &str| {
        let profile = over_lab("0 100 -100 100 -100 100");
        axial_in(space, "20 -60 40", "80 50 -70", "", vec![profile])
    };
    let (own, twin) = (gradient("[/ICCBased 6 0 R]"), gradient(&alternate));
    assert_eq!(hash_of(&own), hash_of(&twin));
}

// A shading under a clip of many pieces ----------

/// A page of 700 × 300 whose clip is 300 bars with a gap: of the columns 310 to 410, or of the rows
/// 100 to 200; `more`: a further rectangle of it. Then `draw`.
fn gap_page(columns: bool, more: &str, draw: &str, shading: Vec<u8>, function: &str) -> Vec<u8> {
    let bars: String = (0..150)
        .flat_map(|k| [10 + 2 * k, 410 + 2 * k])
        .map(|x| match columns {
            true => format!("{x} 20 1 280 re "),
            false => format!("{x} 20 1 80 re {x} 200 1 100 re "),
        })
        .collect();
    let mut pdf = Pdf::new("0 0 700 300", &format!("{bars}{more} W n {draw}"));
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects = vec![shading, function.as_bytes().to_vec()];
    pdf.bytes()
}

/// A type 4 mesh of one triangle in the gap of [`gap_page`].
fn gap_triangle() -> Vec<u8> {
    let data: Vec<u8> = [(0u8, 30u8), (255, 30), (0, 220)]
        .iter()
        .flat_map(|&(x, y)| [0, x, y, 128])
        .collect();
    stream(
        "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [310 390 0 255 0 1] /Function 6 0 R",
        &data,
    )
}

/// A row of a shading that meets no segment of a complex region counts in `pixels`, in each way to
/// draw it: the searched row of a mesh and of a type 1, the drawn row of an axial and its column:
/// at least 100 of them in each, at 64, the price of a row with a segment. The error of the limit
/// counts them in its need.
#[test]
fn a_row_in_a_gap_of_the_clip_is_paid() {
    let axial = |coords: &str| t2("/DeviceCMYK", coords, "false false", FL, "").into_bytes();
    let function = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 9 >>\n\
                    stream\n{ 0 0 }   \nendstream";
    let patch = b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Matrix [80 0 0 200 310 50] \
                  /Function 6 0 R >>";
    for (name, columns, shading, function) in [
        ("a triangle", true, gap_triangle(), FL),
        ("a type 1", true, patch.to_vec(), function),
        ("an axial", false, axial("350 100 350 200"), FL),
        ("an axial, swapped", true, axial("310 50 390 50"), FL),
    ] {
        let pdf = gap_page(columns, "", "/Sh0 sh", shading, function);
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(72);
        let (drawn, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        let drawn = drawn.unwrap();
        assert!(drawn.omitted.list.is_empty(), "{name}: {:?}", drawn.omitted);
        assert!(spent.pixels >= 100 * 64, "{name}: {}", spent.pixels);
        options.limits.pixels = 100;
        match ifpdf_render::render_measured(&doc, &page, &options).0 {
            Err(Error::Limit {
                what: "pixels",
                need,
                limit: 100,
            }) => assert!(need > 100, "{name}: {need}"),
            other => panic!("{name}: {:?}", other.err()),
        }
    }
}

/// An axial beyond the fixed range with its parts in the gap of the clip alone draws nothing, so it
/// is not noted as drawn by the standard; with a piece of the clip there it is.
#[test]
fn far_parts_in_a_gap_are_not_noted() {
    let shading = || t2("/DeviceCMYK", "310 0 390 0", "false false", FL, "").into_bytes();
    let far = |more: &str| {
        let draw = "1 1000000 0 -1000000 0 0 cm /Sh0 sh";
        let warnings = drawn(&gap_page(true, more, draw, shading(), FL)).warnings;
        let noted = |w: &ifpdf_model::Warning| {
            w.code == "pdf.by_standard" && w.text.contains("outside fixed")
        };
        warnings.iter().any(noted)
    };
    assert!(far("350 20 1 200 re"));
    assert!(!far(""));
}
