//! Fill and stroke as one object with a pattern under transparency (brief S1-85): relations
//! without gs on the scenes of `docs/tasks/S1-85/method/s185_fs.py`, `s185_fs2.py`,
//! `s185_ops.py` (`tests/fixtures/s185/`). Case `<state>_<fill><stroke>`: C solid cyan,
//! h shading pattern (cyan, axial, C > 0 everywhere), t tiling pattern (solid cyan cell);
//! K solid black, h shading (black, K > 0 everywhere), t tiling (solid black cell). The
//! left half is the `B`, the right half its ISO 32000-2 §11.7.4.4 twin.

mod common;

use ifpdf_render::{Bits, Error, Rendered, Samples};

fn scene(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/s185/{name}.pdf",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Rendering options of a check: ppi, 16 bit, gs mode.
#[derive(Clone, Copy, Debug)]
struct How {
    ppi: u32,
    sixteen: bool,
    gs_mode: bool,
}

/// 8 and 16 bit, 72 and 300 ppi, standard and gs mode (check 1).
fn every_how() -> Vec<How> {
    let mut out = Vec::new();
    for ppi in [72, 300] {
        for sixteen in [false, true] {
            for gs_mode in [false, true] {
                out.push(How {
                    ppi,
                    sixteen,
                    gs_mode,
                });
            }
        }
    }
    out
}

fn options(how: How) -> ifpdf_render::Options {
    let mut options = common::gs_options(how.ppi);
    options.gs_mode = how.gs_mode;
    if how.sixteen {
        options.bits = Bits::Sixteen;
    }
    options
}

fn draw(pdf: &[u8], how: How) -> Result<Rendered, Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("page reads");
    ifpdf_render::render(&doc, &page, &options(how))
}

fn drawn(name: &str, how: How) -> Rendered {
    draw(&scene(name), how).unwrap_or_else(|e| panic!("{name}, {how:?}: {e}"))
}

/// Pixels with ink on the plate `plate`.
fn inked(r: &Rendered, plate: &[u8]) -> Vec<bool> {
    let plane = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == plate)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(plate)));
    match &plane.samples {
        Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    }
}

/// States of check 1b: the path cases where a shading part covers like the solid one.
const SHADING_STATES: [&str; 8] = ["A", "U", "M", "S", "SU", "SM", "G1", "G2"];

/// Check 1b: in a grouped `B` a shading part covers the pixels of the solid part (R1: the
/// group is the solid colour's group; R2: the part is the single shading object on the
/// part's area): the pixels with C > 0 and with K > 0 of hK, Ch and hh equal those of CK,
/// at 8 and 16 bit, 72 and 300 ppi, in the standard and in gs mode.
#[test]
fn shading_covers_like_solid() {
    for how in every_how() {
        for state in SHADING_STATES {
            let solid = drawn(&format!("{state}_CK"), how);
            let (cyan, black) = (inked(&solid, b"Cyan"), inked(&solid, b"Black"));
            for pair in ["hK", "Ch", "hh"] {
                let name = format!("{state}_{pair}");
                let r = drawn(&name, how);
                assert!(inked(&r, b"Cyan") == cyan, "{name}, {how:?}: C > 0 ≠ CK");
                assert!(inked(&r, b"Black") == black, "{name}, {how:?}: K > 0 ≠ CK");
            }
        }
    }
}

/// Check 1b, operators: `b` on an open polyline, `B*` on a self-overlapping subpath and `B`
/// with `2 J` under `ca` = `CA` = 0.5: hK covers like CK.
#[test]
fn shading_operators_cover_like_solid() {
    for how in every_how() {
        for op in ["opb", "opE", "opJ"] {
            let solid = drawn(&format!("{op}_CK"), how);
            let r = drawn(&format!("{op}_hK"), how);
            for plate in [&b"Cyan"[..], b"Black"] {
                assert!(
                    inked(&r, plate) == inked(&solid, plate),
                    "{op}_hK, {how:?}: {} ≠ CK",
                    String::from_utf8_lossy(plate)
                );
            }
        }
    }
}

/// Check 1b, text (R4): `Tr` 2 under `ca` = `CA` = 0.5 on the page of S1-73 d4 (`HH`,
/// `Tc` −25). With a shading stroke (d4) the pixels with C > 0 and with K > 0 equal those of
/// the solid stroke (t1); with a shading fill (d6) the pixels with C > 0 equal t1's K > 0
/// together with its C > 0.
#[test]
fn text_shading_covers_like_solid() {
    let s173 = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s173_p2/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let (d4, d6) = (s173("d4_shade_ca2"), s173("d6_shfill_ca"));
    for how in every_how() {
        let t1 = drawn("t1", how);
        let (cyan, black) = (inked(&t1, b"Cyan"), inked(&t1, b"Black"));
        let r = draw(&d4, how).unwrap_or_else(|e| panic!("d4, {how:?}: {e}"));
        assert!(inked(&r, b"Cyan") == cyan, "d4, {how:?}: C > 0 ≠ t1");
        assert!(inked(&r, b"Black") == black, "d4, {how:?}: K > 0 ≠ t1");
        let either: Vec<bool> = cyan.iter().zip(&black).map(|(c, k)| *c || *k).collect();
        let r = draw(&d6, how).unwrap_or_else(|e| panic!("d6, {how:?}: {e}"));
        assert!(
            inked(&r, b"Cyan") == either,
            "d6, {how:?}: C > 0 ≠ t1's K > 0 with C > 0"
        );
    }
}

/// Check 1c: the grouped pattern scenes rendered in passes at a small memory give the rows of the
/// whole page (as `bands.rs::passes_by_memory_give_same_rows`); the tiling and text ones hold the
/// group open across the cells (diff review P1, item 2).
#[test]
fn passes_give_same_rows() {
    let names = [
        "A_hK", "A_Ch", "A_hh", "SU_hh", "SM_Ch", "G1_hK", "O_hh", "opE_hK", "A_tt", "SM_tK",
        "opE_tK", "t2", "t3",
    ];
    for name in names {
        let pdf = scene(name);
        let doc = common::open(&pdf);
        let page = doc.page(1).expect("page").expect("page reads");
        let mut o = ifpdf_render::Options::new(72);
        // Small caches, as `bands.rs::small_a`.
        o.limits.image_cache = 1 << 10;
        o.limits.image_bytes = 1 << 10;
        o.limits.codec_memory = 1 << 10;
        o.fonts.cache = 1 << 10;
        // The text scenes keep the default font memory: at 1 KiB the font engine refuses
        // the substitute of Helvetica (`pdf.unsupported`).
        if !name.starts_with('t') {
            o.fonts.memory = 1 << 10;
        }
        o.color.cache = 1 << 10;
        o.limits.clip_cache = 1 << 10;
        let whole = ifpdf_render::render(&doc, &page, &o).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut most_passes = 0u32;
        for memory in (1..=40).map(|k| k * 10_000u64) {
            o.limits.memory = memory;
            let mut passes = 0u32;
            let (result, _, _) = {
                let mut count = |_: u32, _: ifpdf_render::Plates| {
                    passes += 1;
                    Ok(())
                };
                ifpdf_render::render_rows_measured(&doc, &page, &o, &mut count)
            };
            match result {
                Ok(_) => {
                    let (got, _, _) = common::rows_measured(&doc, &page, &o);
                    let got = got.unwrap_or_else(|e| panic!("{name}, {memory}: rows: {e}"));
                    assert!(
                        got.plates == whole.plates,
                        "{name}, {memory}: rows ≠ the page"
                    );
                    most_passes = most_passes.max(passes);
                }
                Err(Error::Limit { what: "memory", .. }) => assert_eq!(passes, 0),
                Err(e) => panic!("{name}, {memory}: {e}"),
            }
        }
        assert!(most_passes > 1, "{name}: at most {most_passes} pass");
    }
}

/// Check 1e (R5): with `/BM /CompatibleOverprint` a `B` by a shading pattern is drawn as the
/// solid `B` of the same state, the fill, then the stroke (ISO 32000-2 11.6.3; S1-263 P4-5):
/// equal plates, notes (the 11.6.3 one among them) and records.
#[test]
fn compatible_overprint_drawn_as_solid() {
    let shading = "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
                   /Coords [10 0 60 0] /Extend [true true] /Function << /FunctionType 2 \
                   /Domain [0 1] /C0 [0.2 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>";
    let content = |fill: &str| format!("/G gs {fill} 0 0 0 1 K 10 w 20 30 30 40 re B");
    let page = |fill: &str| {
        let mut pdf = common::Pdf::new("0 0 100 100", &content(fill));
        pdf.resources = format!(
            "/ExtGState << /G << /BM /CompatibleOverprint /ca 0.5 /CA 0.5 >> >> \
             /Pattern << /Sh {shading} >>"
        );
        pdf.bytes()
    };
    let how = How {
        ppi: 72,
        sixteen: false,
        gs_mode: false,
    };
    let (solid_fill, shaded_fill) = ("1 0 0 0 k", "/Pattern cs /Sh scn");
    let solid = draw(&page(solid_fill), how).expect("the solid page renders");
    let shaded = draw(&page(shaded_fill), how).expect("the shaded page renders");
    assert_eq!(shaded.plates, solid.plates);
    let notes = |r: &Rendered| {
        r.warnings
            .iter()
            .chain(&r.repairs)
            .map(|w| (w.code, w.text.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(notes(&shaded), notes(&solid));
    let compatible = notes(&solid)
        .iter()
        .filter(|(code, text)| *code == "pdf.content" && text.contains("11.6.3"))
        .count();
    assert_eq!(compatible, 1, "{:#?}", notes(&solid));
    assert_eq!(shaded.omitted, solid.omitted);
}

/// `pdf.by_standard` records of a page.
fn standard(r: &Rendered) -> Vec<String> {
    r.warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect()
}

/// `a` and `b` give the same plates and the same `pdf.by_standard` records.
fn assert_same(a: &Rendered, b: &Rendered, at: &str) {
    assert_within(a, b, 0, at);
}

/// `a` and `b` give the same plates up to `tol` per sample (names, sizes and the rest of the
/// plates equal) and the same `pdf.by_standard` records.
fn assert_within(a: &Rendered, b: &Rendered, tol: i64, at: &str) {
    let mut near = a.plates.clone();
    for (pa, pb) in near.planes.iter_mut().zip(&b.plates.planes) {
        match (&mut pa.samples, &pb.samples) {
            (Samples::U8(x), Samples::U8(y)) if x.len() == y.len() => {
                for (v, w) in x.iter_mut().zip(y) {
                    if (i64::from(*v) - i64::from(*w)).abs() <= tol {
                        *v = *w;
                    }
                }
            }
            (Samples::U16(x), Samples::U16(y)) if x.len() == y.len() => {
                for (v, w) in x.iter_mut().zip(y) {
                    if (i64::from(*v) - i64::from(*w)).abs() <= tol {
                        *v = *w;
                    }
                }
            }
            _ => {}
        }
    }
    if near != b.plates {
        let mut report = Vec::new();
        for (pa, pb) in near.planes.iter().zip(&b.plates.planes) {
            let (va, vb): (Vec<i64>, Vec<i64>) = match (&pa.samples, &pb.samples) {
                (Samples::U8(x), Samples::U8(y)) => (
                    x.iter().map(|&v| i64::from(v)).collect(),
                    y.iter().map(|&v| i64::from(v)).collect(),
                ),
                (Samples::U16(x), Samples::U16(y)) => (
                    x.iter().map(|&v| i64::from(v)).collect(),
                    y.iter().map(|&v| i64::from(v)).collect(),
                ),
                _ => (Vec::new(), Vec::new()),
            };
            let diff: Vec<(usize, i64, i64)> = va
                .iter()
                .zip(&vb)
                .enumerate()
                .filter(|(_, (x, y))| x != y)
                .map(|(i, (x, y))| (i, *x, *y))
                .collect();
            report.push(format!(
                "{}: {} differ, first {:?}",
                String::from_utf8_lossy(pa.name.as_bytes()),
                diff.len(),
                diff.iter().take(4).collect::<Vec<_>>()
            ));
        }
        panic!("{at}: plates differ beyond {tol}: {report:?}");
    }
    assert_eq!(standard(a), standard(b), "{at}: pdf.by_standard");
}

/// Check 1a (R1–R3, R6): a tiling part with a solid cell paints as the solid part. The pairs
/// tK, Ct and tt equal CK, plates and `pdf.by_standard` records, in states A, M, S, SM, G1,
/// G2 and in the operator cases; in U and SU (a tiling at alpha 0.3: C 76 against the solid
/// 77 at 8 bit, brief "Measurement") only at 16 bit; not in O (the cell paints without
/// `op`). Byte-equal at 8 bit and, at 16 bit, in S, SM, G1; at 16 bit in A, M, G2, U, SU and
/// the operator cases (the tiles group nested in the non-isolated knockout implicit group)
/// |Δ| ≤ [`QUANT16`] per sample, records equal (coordinator ruling 2026-12-07, `review.md`).
#[test]
fn tiling_paints_like_solid() {
    for how in every_how() {
        let mut states = vec!["A", "M", "S", "SM", "G1", "G2"];
        if how.sixteen {
            states.extend(["U", "SU"]);
        }
        let tol = |state: &str| match (how.sixteen, state) {
            (false, _) | (true, "S" | "SM" | "G1") => 0,
            (true, _) => QUANT16,
        };
        for state in states {
            let solid = drawn(&format!("{state}_CK"), how);
            for pair in ["tK", "Ct", "tt"] {
                let name = format!("{state}_{pair}");
                let at = format!("{name}, {how:?}");
                assert_within(&drawn(&name, how), &solid, tol(state), &at);
            }
        }
        for op in ["opb", "opE", "opJ"] {
            let solid = drawn(&format!("{op}_CK"), how);
            let name = format!("{op}_tK");
            let at = format!("{name}, {how:?}");
            assert_within(&drawn(&name, how), &solid, tol(op), &at);
        }
    }
}

/// 16-bit tolerance of check 1a where a tiles group is nested in the non-isolated knockout
/// implicit group: S1-49's `Quant16` of the coloured tiles group (brief R6).
const QUANT16: i64 = 2;

/// Check 1a, text (R4): `Tr` 2 under `ca` = `CA` = 0.5 with a tiling stroke (t2) or a tiling
/// fill (t3) paints as the solid t1; `Tr` 6 (t4) as t4s; under a soft mask with `ca` 0.5,
/// `CA` 1 (t5) as t5s.
#[test]
fn text_tiling_paints_like_solid() {
    for how in every_how() {
        for (name, twin) in [("t2", "t1"), ("t3", "t1"), ("t4", "t4s"), ("t5", "t5s")] {
            let at = format!("{name} ≠ {twin}, {how:?}");
            assert_same(&drawn(name, how), &drawn(twin, how), &at);
        }
    }
}

/// S1-243: text of `Tr` 2, 6 at `ca` 1 and `CA` 0.4 (`/S`; `/N` the same with `TK` false), a tiling
/// fill with a solid cell against the solid fill. The stroke alone asks for the `TK` group of the
/// text; opened at the late stroke, inside the implicit group of the fill and the stroke, it was an
/// error of the page.
#[test]
fn text_tiling_fill_under_transparent_stroke() {
    let cells = [("PC", "1 0 0 0 k"), ("PK", "0 0 0 1 k")];
    let page = |fill: &str, stroke: &str, text: &str, place: &str| {
        let body = format!("{fill} {stroke} 4 w BT /F 44 Tf 8 12 Td {text} ET");
        let mut pdf = common::Pdf::new("0 0 100 60", "");
        pdf.objects = vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()];
        for (_, paint) in cells {
            let cell = format!("{paint} 0 0 5 5 re f");
            pdf.objects.push(
                format!(
                    "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 \
                     /Resources << >> /Length {} >>\nstream\n{cell}\nendstream",
                    cell.len()
                )
                .into_bytes(),
            );
        }
        let names = "/Font << /F 5 0 R >> /Pattern << /PC 6 0 R /PK 7 0 R /In 8 0 R >> \
                     /ExtGState << /S << /CA 0.4 >> /N << /CA 0.4 /TK false >> >>";
        pdf.resources = format!("{names} /XObject << /In 8 0 R >>");
        let head = match place {
            "group" => {
                "/Type /XObject /Subtype /Form /BBox [0 0 100 60] /Group << /S /Transparency >>"
            }
            _ => "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 48 60] /XStep 48 /YStep 60",
        };
        pdf.objects.push(
            format!(
                "<< {head} /Resources << {names} >> /Length {} >>\nstream\n{body}\nendstream",
                body.len()
            )
            .into_bytes(),
        );
        pdf.content = match place {
            "page" => body,
            "group" => "/In Do".into(),
            _ => "/Pattern cs /In scn 0 0 100 60 re f".into(),
        }
        .into_bytes();
        pdf.bytes()
    };
    let scenes = [
        ("/S gs 2 Tr (H) Tj", "page"),
        ("/S gs -14 Tc (H) Tj 2 Tr (HE) Tj", "page"),
        ("/S gs 6 Tr (H) Tj 0 4 Td (E) Tj", "group"),
        ("/S gs 2 Tr (H) Tj", "cell"),
        ("/N gs 2 Tr (H) Tj", "page"),
    ];
    for how in every_how() {
        for (text, place) in scenes {
            let drawn = |fill: &str, stroke: &str| {
                let at = format!("{text}, {place}, {fill}, {stroke}, {how:?}");
                let r = draw(&page(fill, stroke, text, place), how);
                (r.unwrap_or_else(|e| panic!("{at}: {e}")), at)
            };
            let (solid, _) = drawn("1 0 0 0 k", "0 0 0 1 K");
            let tol = if how.sixteen { QUANT16 } else { 0 };
            for stroke in ["0 0 0 1 K", "/Pattern CS /PK SCN"] {
                let (tiled, at) = drawn("/Pattern cs /PC scn", stroke);
                assert_within(&tiled, &solid, tol, &at);
            }
        }
    }
}

/// A page of check 1d: `body` with tiling patterns `/PC` (cyan cell), `/PK` (black cell),
/// `/PE` (a cell of zero tiles: `BBox` outside the page's cells), `/T` (a cell painting
/// `cell`), states `/H` (`ca` = `CA` = 0.5) and an opaque magenta `f` after `body`.
fn balance_page(body: &str, cell: &str) -> Vec<u8> {
    let tile = |paint: &str, bbox: &str| {
        format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [{bbox}] /XStep 5 /YStep 5 \
             /Resources << >> /Length {} >>\nstream\n{paint}\nendstream",
            paint.len()
        )
    };
    let mut pdf = common::Pdf::new(
        "0 0 100 100",
        &format!("q {body} Q 0 1 0 0 k 60 60 30 30 re f"),
    );
    pdf.objects = vec![
        tile("1 0 0 0 k 0 0 5 5 re f", "0 0 5 5").into_bytes(),
        tile("0 0 0 1 k 0 0 5 5 re f", "0 0 5 5").into_bytes(),
        tile("1 0 0 0 k 0 0 5 5 re f", "1000 1000 1005 1005").into_bytes(),
        format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
             /YStep 100 /Resources << /Pattern << /PC 5 0 R /PK 6 0 R /PE 7 0 R >> \
             /ExtGState << /H << /ca 0.5 /CA 0.5 >> >> >> /Length {} >>\nstream\n{cell}\n\
             endstream",
            cell.len()
        )
        .into_bytes(),
    ];
    pdf.resources = "/Pattern << /PC 5 0 R /PK 6 0 R /PE 7 0 R /T 8 0 R >> \
                     /ExtGState << /H << /ca 0.5 /CA 0.5 >> >>"
        .into();
    pdf.bytes()
}

/// Check 1d (R3): the implicit group of a tiling `B` closes exactly once on every path.
#[test]
fn tiling_group_closes_once() {
    let b = |fill: &str, stroke: &str, clip: &str| {
        format!(
            "/H gs {clip} /Pattern cs /{fill} scn /Pattern CS /{stroke} SCN 6 w \
             20 20 50 40 re B"
        )
    };
    let solid_stroke = "/H gs /Pattern cs /PE scn 0 0 0 1 K 6 w 20 20 50 40 re B";
    let clipped = "0 0 1 1 re W n";
    let empty = balance_page("", "");
    for how in every_how() {
        let page = |body: &str| draw(&balance_page(body, ""), how).expect("page draws");
        let at = |what: &str| format!("{what}, {how:?}");
        let blank = draw(&empty, how).expect("page draws");
        // Clipped away, or both cells of zero tiles: as without the `B`.
        let pixels = |a: &Rendered, b: &Rendered, what: &str| {
            assert!(a.plates == b.plates, "{}: plates differ", at(what));
        };
        pixels(&page(&b("PC", "PK", clipped)), &blank, "clipped");
        pixels(&page(&b("PE", "PE", "")), &blank, "zero tiles");
        // Only the fill cell of zero tiles: as a solid stroke in the same group.
        let fill_empty = page(&b("PE", "PK", ""));
        assert_same(&fill_empty, &page(solid_stroke), &at("empty fill"));
        // The same inside a tiling cell.
        let inner = |body: &str| {
            draw(
                &balance_page("/Pattern cs /T scn 0 0 100 100 re f", body),
                how,
            )
            .expect("page draws")
        };
        assert_same(
            &inner(&b("PE", "PK", "")),
            &inner(solid_stroke),
            &at("in a cell"),
        );
        pixels(&inner(&b("PE", "PE", "")), &inner(""), "in a cell, zero");
    }
    // The tile limit in the fill cell: the limit error.
    let mut o = options(How {
        ppi: 72,
        sixteen: false,
        gs_mode: false,
    });
    o.limits.tiles = 3;
    let pdf = balance_page(&b("PC", "PK", ""), "");
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("page").expect("page reads");
    match ifpdf_render::render(&doc, &page, &o) {
        Err(Error::Limit { what: "tiles", .. }) => {}
        other => panic!("expected the tiles limit: {:?}", other.map(|_| ())),
    }
}

/// Diff review P1, item 1: the watch's glyphs of a show painted for a tiling part (`Tr` 2, `ca` =
/// `CA` = 0.5) leave the memory count at the end of the show, so the memory peak of many such shows
/// is that of one.
#[test]
fn tiling_text_memory_does_not_grow_with_shows() {
    let page = |paint: &str, shows: usize| {
        let show = "BT /F 10 Tf 10 50 Td (IIIIIIII) Tj ET ";
        let mut pdf = common::Pdf::new(
            "0 0 100 100",
            &format!("/H gs 2 Tr 6 Tc {paint} {}", show.repeat(shows)),
        );
        let cell = "1 0 0 0 k 0 0 5 5 re f";
        pdf.objects = vec![
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!(
                "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 \
                 /YStep 5 /Resources << >> /Length {} >>\nstream\n{cell}\nendstream",
                cell.len()
            )
            .into_bytes(),
        ];
        pdf.resources = "/Font << /F 5 0 R >> /Pattern << /P 6 0 R >> \
                         /ExtGState << /H << /ca 0.5 /CA 0.5 >> >>"
            .into();
        pdf.bytes()
    };
    let how = How {
        ppi: 72,
        sixteen: false,
        gs_mode: false,
    };
    for paint in [
        "0 0 0 1 k /Pattern CS /P SCN",
        "/Pattern cs /P scn 0 0 0 1 K",
    ] {
        let memory = |shows: usize| {
            draw(&page(paint, shows), how)
                .unwrap_or_else(|e| panic!("{paint}, {shows} shows: {e}"))
                .spent
                .memory
        };
        assert_eq!(memory(1_000), memory(1), "{paint}");
    }
}
