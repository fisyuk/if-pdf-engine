//
//
//

mod common;

use ifpdf_render::{Error, Rendered, Samples};

/// A scene of the `s173_p2.py` set.
fn scene(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/s173_p2/{name}.pdf",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn draw(pdf: &[u8], ppi: u32, gs_mode: bool) -> Result<Rendered, Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = common::gs_options(ppi);
    options.gs_mode = gs_mode;
    ifpdf_render::render(&doc, &page, &options)
}

fn drawn(name: &str, ppi: u32, gs_mode: bool) -> Rendered {
    draw(&scene(name), ppi, gs_mode)
        .unwrap_or_else(|e| panic!("{name}, {ppi} ppi, gs mode {gs_mode}: {e}"))
}

/// The `pdf.by_standard` records.
fn standard(r: &Rendered) -> Vec<String> {
    (r.warnings.iter())
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect()
}

/// Pixels with colourant on the plate `plate`.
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

/// 8-bit twins, 72 and 300 ppi.
const PPIS: [u32; 2] = [72, 300];

/// T1: the shading pattern Ph paints at the text the same area as solid cyan (ISO 32000-2 §9.3.6:
/// 'the same effects for a text object as they do for a path object'): fill `Tr` 0 (h1), stroke
/// `Tr` 1 (a5), 2 with a K fill per glyph (b3), 5 with a clip (c2), stroke with overprint (e3;
/// `OPM` does not apply to the shading pattern, so the magenta plate is different). Without `TK`
/// false; in the gs mode and outside it.
#[test]
fn shading_covers_like_solid() {
    let pairs: [(&str, &str, &[&[u8]]); 8] = [
        ("h1_fill_shade", "h1s_fill_plain", &[b"Cyan"]),
        // The compositor (step 2, T4): `CA` 0.5 for the path and the text, `Tr` 0 with `ca` 0.5.
        ("p2_path_shade_ca", "p1_path_plain_ca", &[b"Cyan"]),
        ("d3_shade_ca", "d1_plain_ca", &[b"Cyan"]),
        ("d5_fill_shade_ca", "d5s_fill_plain_ca", &[b"Cyan"]),
        ("a5_shade", "a1_plain", &[b"Cyan"]),
        ("b3_shade", "b1_plain", &[b"Cyan", b"Black"]),
        ("c2_clipsh", "c1s_clip_plain", &[b"Cyan", b"Magenta"]),
        ("e3_op_shade", "e1_op_plain", &[b"Cyan"]),
    ];
    for (name, twin, plates) in pairs {
        for ppi in PPIS {
            for gs_mode in [false, true] {
                let (a, b) = (drawn(name, ppi, gs_mode), drawn(twin, ppi, gs_mode));
                for &plate in plates {
                    let (x, y) = (inked(&a, plate), inked(&b, plate));
                    assert!(
                        x.iter().any(|&p| p),
                        "{name}, {ppi} ppi: plate {} is empty",
                        String::from_utf8_lossy(plate)
                    );
                    assert!(
                        x == y,
                        "{name} ≠ {twin}, {ppi} ppi, gs mode {gs_mode}, plate {}",
                        String::from_utf8_lossy(plate)
                    );
                }
            }
        }
    }
}

/// T1, T3, T4: a text stroke with the tiling pattern Ps (the cell is solid cyan) is byte for byte
/// equal to a stroke with cyan: `Tr` 1 (a2 = a1), 2 with a K fill per glyph (b2 = b1), 5 with a
/// clip and a magenta fill after it (c1 = c1s), under the compositor `CA` 0.5 (d2 = d1), `TK` true
/// with an overlap (f2 = f1) and `TK` false with one (f5 = f4). 8-bit, 72 and 300 ppi, in the gs
/// mode and outside it; the `pdf.by_standard` records are the same.
#[test]
fn tiling_stroke_equals_solid() {
    let pairs = [
        ("a2_tile", "a1_plain"),
        ("b2_tile", "b1_plain"),
        ("c1_clip", "c1s_clip_plain"),
        ("d2_tile_ca", "d1_plain_ca"),
        ("f2_tile_tk", "f1_plain_tk"),
        ("f5_tile_nk", "f4_plain_nk"),
    ];
    for (name, twin) in pairs {
        for ppi in PPIS {
            for gs_mode in [false, true] {
                let (a, b) = (drawn(name, ppi, gs_mode), drawn(twin, ppi, gs_mode));
                let at = format!("{name} ≠ {twin}, {ppi} ppi, gs mode {gs_mode}");
                assert!(inked(&a, b"Cyan").iter().any(|&p| p), "{at}: empty");
                assert_eq!(
                    common::plates_hash(&common::to_gsref(&a.plates)),
                    common::plates_hash(&common::to_gsref(&b.plates)),
                    "{at}"
                );
                assert_eq!(standard(&a), standard(&b), "{at}: pdf.by_standard");
            }
        }
    }
}

/// T1, T3, the 'one area' rule: showing a space `( ) Tj` (an empty outline) with `Tr` 1 and the
/// tiling pattern Ps, then a path `S` with the same Ps: tiles only in the area of the path: the
/// plates and the number of cell executions are as for one path; one show alone gives neither tiles
/// nor colourant.
#[test]
fn empty_show_takes_no_tiles_of_later_path() {
    let page = |content: &str| {
        let mut pdf = common::Pdf::new("0 0 100 100", content);
        pdf.resources = "/Pattern << /P 5 0 R >> /Font << /F << /Type /Font /Subtype /Type1 \
                         /BaseFont /Helvetica >> >>"
            .into();
        pdf.objects.push(common::stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources << >>",
            b"1 0 0 0 k 0 0 10 10 re f",
        ));
        pdf.bytes()
    };
    let show = "BT /F 60 Tf 1 Tr 10 20 Td ( ) Tj ET";
    let path = "10 10 m 90 90 l S";
    for ppi in PPIS {
        for gs_mode in [false, true] {
            let render = |content: String| {
                draw(&page(&content), ppi, gs_mode)
                    .unwrap_or_else(|e| panic!("{content}, {ppi} ppi: {e}"))
            };
            let both = render(format!("/Pattern CS /P SCN 3 w {show} {path}"));
            let alone = render(format!("/Pattern CS /P SCN 3 w {path}"));
            let empty = render(format!("/Pattern CS /P SCN 3 w {show}"));
            let at = format!("{ppi} ppi, gs mode {gs_mode}");
            assert!(alone.spent.tiles > 0, "{at}");
            assert_eq!(both.spent.tiles, alone.spent.tiles, "{at}");
            assert_eq!(
                common::plates_hash(&common::to_gsref(&both.plates)),
                common::plates_hash(&common::to_gsref(&alone.plates)),
                "{at}"
            );
            assert_eq!(empty.spent.tiles, 0, "{at}");
            assert!(!inked(&empty, b"Cyan").iter().any(|&p| p), "{at}");
        }
    }
}

/// A page of 300 × 100 pt with the content `content`; `/P`: a tiling pattern whose cell of 10 × 10 pt
/// is solid cyan, `/Q`: one whose cell is filled by `/P`, `/A`: one whose cell has `/ca` 0.5, `/G`:
/// one whose cell of the whole page has a show of 40 glyphs by `/P`, `/B`: one whose cell has a show
/// by a pattern without a step. `/H` halves the alpha of the state, `/M` has a soft mask, `/N` and
/// `/K` set `/TK` off and on.
fn overlap_page(content: &str) -> Vec<u8> {
    let mut pdf = common::Pdf::new("0 0 300 100", content);
    let half = "/ExtGState << /H << /ca 0.5 /CA 0.5 >> >>";
    pdf.resources =
        "/Pattern << /P 5 0 R /Q 6 0 R /A 7 0 R /G 9 0 R /B 10 0 R >> /Font << /F << /Type /Font \
                     /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << \
                     /H << /ca 0.5 /CA 0.5 >> /N << /TK false >> /K << /TK true >> \
                     /M << /SMask << /S /Luminosity /G 8 0 R >> >> >>"
            .into();
    let cell = |resources: &str, content: &str| {
        let keys = format!(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
             /Resources << {resources} >>"
        );
        common::stream(&keys, content.as_bytes())
    };
    pdf.objects = vec![
        cell("", "1 0 0 0 k 0 0 10 10 re f"),
        cell(
            "/Pattern << /P 5 0 R >>",
            "/Pattern cs /P scn 0 0 10 10 re f",
        ),
        cell(half, "/H gs 1 0 0 0 k 0 0 10 10 re f"),
        common::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 100] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"0.6 g 0 0 300 100 re f",
        ),
        common::stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 300 100] /XStep 300 /YStep 100 \
             /Resources << /Pattern << /P 5 0 R >> /Font << /F << /Type /Font /Subtype /Type1 \
             /BaseFont /Helvetica >> >> /ExtGState << /N << /ca 0.5 /TK false >> >> >>",
            format!("/N gs /Pattern cs /P scn {}", glyph_show(0, 40, 0.0, false)).as_bytes(),
        ),
        cell(
            "/Pattern << /Z 11 0 R >> /Font << /F << /Type /Font /Subtype /Type1 \
             /BaseFont /Helvetica >> >> /ExtGState << /N << /ca 0.5 /TK false >> >>",
            "/N gs /Pattern cs /Z scn BT /F 8 Tf 1 1 Td [(H) 722 (H) 722 (H)] TJ ET",
        ),
        common::stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 0 /YStep 10 \
             /Resources << >>",
            b"0 0 10 10 re f",
        ),
    ];
    pdf.bytes()
}

/// A show of `count` glyphs, each `step` pt after the one before, in the mode `mode`; `tall`: in a
/// font whose em is over 1,024 rows, as wide on the page as the other.
fn glyph_show(mode: u8, count: usize, step: f64, tall: bool) -> String {
    let (size, scale) = if tall { (1100.0, 0.04) } else { (44.0, 1.0) };
    let back = 1000.0 * (0.722 - step / (size * scale));
    let glyphs = vec!["(H)"; count].join(&format!(" {back} "));
    format!("BT /F {size} Tf {mode} Tr {scale} 0 0 1 5 20 Tm [{glyphs}] TJ ET")
}

/// At `/TK false` the cell runs again only where glyphs overlap. Three glyphs that overlap only
/// their neighbours are two deep: one more run for the whole show, not one for each glyph.
///
#[test]
fn tiled_text_runs_again_for_overlaps_alone() {
    for tall in [false, true] {
        let tiles = |knockout: &str, step: f64| {
            let show = glyph_show(0, 3, step, tall);
            let page = format!("/H gs /{knockout} gs /Pattern cs /P scn 2 w {show}");
            let drawn = draw(&overlap_page(&page), 72, false).expect("the page");
            assert!(inked(&drawn, b"Cyan").iter().any(|&p| p), "{page}");
            drawn.spent.tiles
        };
        let (apart, close) = (32.0, 22.0);
        assert_eq!(tiles("N", apart), tiles("K", apart), "tall {tall}");
        let (once, twice) = (tiles("K", close), tiles("N", close));
        assert!(
            once < twice && twice <= 2 * once,
            "tall {tall}: {twice}, {once}"
        );
    }
}

/// A show by a tiling pattern whose glyphs overlap at `/TK false` is the show in a solid colour,
/// where each glyph is an object of its own (ISO 32000-2, 9.3.8): the plates and the
/// `pdf.by_standard` records. In gs mode under a soft mask it is itself at `/TK true`: what a solid
/// colour does there has no rule of gs. One resolution: nothing branches on it.
#[test]
fn tiled_text_builds_up_as_solid() {
    let three = |mode| glyph_show(mode, 3, 8.0, false);
    let tall = |mode| glyph_show(mode, 3, 8.0, true);
    // The second glyph over the first, the last over both, the others far from them.
    let many = {
        let crowd = ["(H)"; 67].join(" 654 ");
        format!("BT /F 44 Tf 5 20 Td [(H) 540 (H) -346 {crowd} 6108 (H)] TJ ET")
    };
    let (half, tk) = ("/H gs /N gs", "/H gs /K gs");
    for (name, state, pattern, solid_state, show) in [
        ("mode 0", half, "P", half, three(0)),
        ("mode 4", half, "P", half, three(4)),
        ("mode 5", half, "P", half, three(5)),
        (
            "mode 0, a mask",
            "/M gs /N gs",
            "P",
            "/M gs /N gs",
            three(0),
        ),
        (
            "mode 1, a mask",
            "/M gs /N gs",
            "P",
            "/M gs /N gs",
            three(1),
        ),
        ("mode 1, the cell's alpha", "/N gs", "A", half, three(1)),
        ("the cell's alpha, TK true", "/K gs", "A", tk, three(0)),
        ("70 glyphs", half, "P", half, many),
        ("a pattern in the cell", half, "Q", half, three(0)),
        ("a tall fill", half, "P", half, tall(0)),
        ("a tall stroke", half, "P", half, tall(1)),
    ] {
        let tiled = format!("/Pattern cs /Pattern CS /{pattern} scn /{pattern} SCN 2 w {show}");
        for gs_mode in [false, true] {
            let (twin_state, twin) = match gs_mode && name.contains("mask") {
                true => ("/M gs /K gs", tiled.clone()),
                false => (solid_state, format!("1 0 0 0 k 1 0 0 0 K 2 w {show}")),
            };
            let [a, b] = [(state, &tiled), (twin_state, &twin)].map(|(state, painted)| {
                draw(&overlap_page(&format!("{state} {painted}")), 72, gs_mode)
                    .unwrap_or_else(|e| panic!("{name}: {e}"))
            });
            let at = format!("{name}, gs mode {gs_mode}");
            assert!(inked(&a, b"Cyan").iter().any(|&p| p), "{at}: empty");
            assert_eq!(
                common::plates_hash(&common::to_gsref(&a.plates)),
                common::plates_hash(&common::to_gsref(&b.plates)),
                "{at}"
            );
            assert_eq!(standard(&a), standard(&b), "{at}: pdf.by_standard");
        }
    }
}

/// The areas of a show that wait for their tiles are in the memory of the page. 20 glyphs on one
/// another make 20 areas at `/TK false` and one at `/TK true`, all of the same pixels, and the show
/// of 40 in the cell takes the most, with 19 of them waiting: each holds 30 rows or more, of 4
/// bytes, and a segment or more in each, of 8. The least limit that the page is drawn under is
/// higher by as much.
#[test]
fn areas_that_wait_are_in_the_memory() {
    let least = |knockout: &str| {
        let show = glyph_show(0, 20, 0.0, false);
        let page = format!("/H gs /{knockout} gs /Pattern cs /G scn {show}");
        let pdf = overlap_page(&page);
        let doc = common::open(&pdf);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let fits = |memory: u64| {
            let mut options = common::gs_options(72);
            options.gs_mode = false;
            options.limits.memory = memory;
            match ifpdf_render::render(&doc, &page, &options) {
                Ok(drawn) => Some(drawn.spent.memory),
                Err(Error::Limit { what: "memory", .. }) => None,
                Err(other) => panic!("{other}"),
            }
        };
        let (mut refused, mut enough) = (0, fits(1 << 30).expect("the page"));
        while enough - refused > 1 {
            let middle = refused + (enough - refused) / 2;
            match fits(middle) {
                Some(_) => enough = middle,
                None => refused = middle,
            }
        }
        enough
    };
    let (one, many) = (least("K"), least("N"));
    eprintln!("the least limits: {one}, {many}");
    assert!(many >= one + 19 * 30 * (4 + 8), "{one}, {many}");
}

/// The areas that no tile takes leave the memory with the tile they were painted in. The cell of
/// `/B` has a show of three areas by a pattern without a step, which has no tiles; the peak of 20
/// fills by it is that of one.
#[test]
fn areas_without_tiles_leave_the_memory() {
    let peak = |fills: usize| {
        let fills = "0 0 30 10 re f ".repeat(fills);
        let page = overlap_page(&format!("/H gs /Pattern cs /B scn {fills}"));
        draw(&page, 72, false).expect("the page").spent.memory
    };
    assert_eq!(peak(20), peak(1));
}

/// T1, T2: `Tr` 2 with fill Ph and a cyan stroke (b5): the fill is drawn (before P2 it was empty
/// without a failure): the cyan of b5 = (cyan ∪ black) of the twin b1 with a K fill, no black.
#[test]
fn shading_fill_of_fill_stroke_text_draws() {
    for ppi in PPIS {
        for gs_mode in [false, true] {
            let (a, b) = (
                drawn("b5_shfill", ppi, gs_mode),
                drawn("b1_plain", ppi, gs_mode),
            );
            let union: Vec<bool> = inked(&b, b"Cyan")
                .iter()
                .zip(inked(&b, b"Black"))
                .map(|(&c, k)| c || k)
                .collect();
            assert!(
                inked(&a, b"Cyan") == union,
                "b5, {ppi} ppi, gs mode {gs_mode}"
            );
            assert!(!inked(&a, b"Black").iter().any(|&k| k), "b5: no black");
        }
    }
}

/// An 8 x 8 checker image mask painted with a CMYK axial shading pattern (ISO 32000-2 §8.9.6.2:
/// an image mask is painted with the current fill colour, a pattern included) equals its twin,
/// the same pattern filling as `re` rectangles the 32 cells the mask paints (sample 0 paints,
/// the default `/Decode` [0 1]; row 0 at the top), within 1 on every plate. A region of the
/// whole image rectangle, or the mask read with the other `/Decode`, misses it.
#[test]
fn stencil_by_shading_equals_its_cells() {
    let pattern = b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>";
    let rows = [0xAAu8, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55];
    let mut stencil = common::Pdf::new(
        "0 0 100 100",
        "/Pattern cs /P scn q 80 0 0 80 10 10 cm /M Do Q",
    );
    stencil.resources = "/Pattern << /P 5 0 R >> /XObject << /M 6 0 R >>".into();
    stencil.objects.push(pattern.to_vec());
    stencil.objects.push(common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &rows,
    ));
    // The cells of sample 0, a cell 10 pt: row j from the top, column i from the left.
    let mut cells = String::from("/Pattern cs /P scn");
    for (j, row) in rows.iter().enumerate() {
        for i in 0..8 {
            if row & (0x80 >> i) == 0 {
                cells += &format!(" {} {} 10 10 re", 10 + 10 * i, 80 - 10 * j);
            }
        }
    }
    cells += " f";
    let mut twin = common::Pdf::new("0 0 100 100", &cells);
    twin.resources = "/Pattern << /P 5 0 R >>".into();
    twin.objects.push(pattern.to_vec());
    let (a, b) = (
        draw(&stencil.bytes(), 72, false).expect("the stencil is drawn"),
        draw(&twin.bytes(), 72, false).expect("the twin is drawn"),
    );
    assert_eq!(cells.matches(" re").count(), 32);
    assert_eq!(a.plates.planes.len(), b.plates.planes.len());
    for (x, y) in a.plates.planes.iter().zip(&b.plates.planes) {
        assert_eq!(x.name, y.name);
        let (Samples::U8(x_samples), Samples::U8(y_samples)) = (&x.samples, &y.samples) else {
            panic!("8-bit plates");
        };
        let off = x_samples
            .iter()
            .zip(y_samples)
            .filter(|(p, q)| p.abs_diff(**q) > 1)
            .count();
        let plate = String::from_utf8_lossy(x.name.as_bytes());
        assert_eq!(off, 0, "plate {plate}: {off} pixels differ by more than 1");
    }
    assert!(inked(&a, b"Cyan").iter().any(|&c| c), "the stencil marks");
}

/// T2, scenes with gs: b3 (`Tr` 2, stroke Ph), b5 (`Tr` 2, fill Ph), b2, b4 (`Tr` 2, stroke Ps,
/// fill K or Py; step 4) and p5 (b3 under the compositor) outside the gs mode: by the standard,
/// fill and stroke per glyph; f6 (`TK` false, overlap, `CA` 0.5): the glyphs are composed with each
/// other (§9.3.8, T6). The rows of `shading.tsv` are with the size `std`; in the gs mode (a show as
/// a fill, then a stroke, as one object) byte for byte = gs at 72 and 300 ppi, `tiffsep` and
/// `psdcmyk16` (the recipe of the `shading.tsv` set); outside the gs mode ≠ gs and writes
/// `pdf.by_standard`.
#[test]
fn fill_stroke_gs_mode_is_gs() {
    if !common::gs_ready("fill_stroke_gs_mode_is_gs") {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s173p2-fill-stroke");
    for name in [
        "b3_shade",
        "b5_shfill",
        "p5_text_shade_cmp",
        "f6_shade_nk",
        "b2_tile",
        "b4_tiles",
        // `Tr` 2 in the implicit group with a pattern part: d4, d6 (shading), t2 (tiling
        // stroke), t3 (tiling fill) of `tests/fixtures/s185/`.
        "d4_shade_ca2",
        "d6_shfill_ca",
        "s185/t2",
        "s185/t3",
    ] {
        let pdf = match name.split_once('/') {
            Some((dir, file)) => {
                let path = format!(
                    "{}/tests/fixtures/{dir}/{file}.pdf",
                    env!("CARGO_MANIFEST_DIR")
                );
                std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
            }
            None => scene(name),
        };
        let name = name.replace('/', "-");
        let name = name.as_str();
        let input = common::input(&dir.0, name, &pdf);
        for ppi in PPIS {
            for (device, bits) in [
                (gsref::Device::Tiffsep, ifpdf_render::Bits::Eight),
                (gsref::Device::Psdcmyk16, ifpdf_render::Bits::Sixteen),
            ] {
                let mut recipe = gsref::Recipe::new(device, ppi);
                recipe.profiles = Some(common::Set::Gsref.recipe());
                let (reference, _) =
                    gsref::reference(&cache, &input, 1, &recipe).expect("gs reference");
                let gs = common::plates_hash(&reference);
                let own = |gs_mode: bool| {
                    let doc = common::open(&pdf);
                    let page = doc.page(1).expect("page").expect("the page can be read");
                    let mut options = common::gs_options(ppi);
                    options.bits = bits;
                    options.gs_mode = gs_mode;
                    ifpdf_render::render(&doc, &page, &options)
                        .unwrap_or_else(|e| panic!("{name}, {ppi} ppi: {e}"))
                };
                let at = format!("{name}, {ppi} ppi, {device:?}");
                let gs_mode = own(true);
                assert_eq!(
                    common::plates_hash(&common::to_gsref(&gs_mode.plates)),
                    gs,
                    "{at}: gs mode ≠ gs"
                );
                let standard = own(false);
                assert_ne!(
                    common::plates_hash(&common::to_gsref(&standard.plates)),
                    gs,
                    "{at}: by the standard = gs"
                );
                assert!(
                    standard
                        .warnings
                        .iter()
                        .any(|w| w.code == ifpdf_content::BY_STANDARD),
                    "{at}: no pdf.by_standard: {:?}",
                    standard.warnings
                );
            }
        }
    }
}
