//! Tiling patterns against gs. The hashes are in `tests/tiling.tsv` (the stand
//! `tests/r11/harness.rs`). The scenes are as the measurements of step 0.
//!
//!
//!
//! Catches: a tiling-pattern raster of the own render ≠ gs (cell, period, phase, cell colour);
//! axes: 72/300/600 ppi — the tiling period reads the scale (`src/tiling.rs`); `psdcmyk16` — 16-bit
//! samples.

mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
#[path = "r11/harness.rs"]
mod harness;

use harness::{Case, Expect, case};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tiling.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test tiling";
const TITLE: &str = "tiling patterns";

const C: &str = "1 0 0 0 k ";
const M: &str = "0 1 0 0 k ";
const K: &str = "0 0 0 1 k ";

// ---------------------------------------------------------------- PDF

/// A page `w` × `h` pt: objects 4… are `extra` (references `N 0 R`), the content is last.
fn pdf(content: &str, res: &str, extra: &[Vec<u8>], (w, h): (u32, u32)) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << {res} >> \
             /Contents {} 0 R >>",
            4 + extra.len()
        )
        .into_bytes(),
    ];
    objs.extend(extra.iter().cloned());
    objs.push(common::stream("", content.as_bytes()));
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// A tiling pattern.
#[derive(Clone)]
struct Pat {
    cell: String,
    tt: u8,
    paint: u8,
    bbox: String,
    step: (String, String),
    matrix: String,
    res: String,
}

fn pat(cell: &str) -> Pat {
    Pat {
        cell: cell.into(),
        tt: 1,
        paint: 1,
        bbox: "0 0 20 20".into(),
        step: ("20".into(), "20".into()),
        matrix: String::new(),
        res: String::new(),
    }
}

impl Pat {
    fn tt(mut self, tt: u8) -> Pat {
        self.tt = tt;
        self
    }
    fn bbox(mut self, bbox: &str) -> Pat {
        self.bbox = bbox.into();
        self
    }
    fn step(mut self, x: &str, y: &str) -> Pat {
        self.step = (x.into(), y.into());
        self
    }
    fn matrix(mut self, m: &str) -> Pat {
        self.matrix = format!("/Matrix [{m}]");
        self
    }
    fn res(mut self, res: &str) -> Pat {
        self.res = res.into();
        self
    }
    fn uncolored(mut self) -> Pat {
        self.paint = 2;
        self
    }
    fn object(&self) -> Vec<u8> {
        common::stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType {} /TilingType {} /BBox [{}] \
                 /XStep {} /YStep {} {} /Resources << {} >>",
                self.paint, self.tt, self.bbox, self.step.0, self.step.1, self.matrix, self.res
            ),
            self.cell.as_bytes(),
        )
    }
}

/// Fill of the area `area` with the pattern `p` (object 4, name `/P`) on a 200 × 100 pt page;
/// before it, `before`.
fn tiled(p: &Pat, before: &str, area: &str) -> Vec<u8> {
    pdf(
        &format!("{before}/Pattern cs /P scn {area}"),
        "/Pattern << /P 4 0 R >>",
        &[p.object()],
        (200, 100),
    )
}

fn fill(p: &Pat) -> Vec<u8> {
    tiled(p, "", "0 0 200 100 re f")
}

// ---------------------------------------------------------------- scenes

fn at(name: &str, pdf: Vec<u8>, ppis: &[u32]) -> Vec<Case> {
    ppis.iter()
        .map(|&ppi| case(format!("{name}@{ppi}"), pdf.clone()).at_ppi(ppi))
        .collect()
}

/// Axis-aligned scenes within the limits of table 75: 'matched' byte for byte.
///
fn axial() -> Vec<Case> {
    let mut out = Vec::new();
    let sq3 = format!("{C}0 0 3 3 re f");
    for tt in [1, 2, 3] {
        let grid = pat(&format!("{C}0 0 10 10 re f")).tt(tt);
        out.extend(at(&format!("grid_tt{tt}"), fill(&grid), &[72, 300]));
        let frac = pat(&sq3).tt(tt).bbox("0 0 10.3 10.3").step("10.3", "10.3");
        out.extend(at(&format!("frac_tt{tt}"), fill(&frac), &[72, 300, 600]));
        let fracm = frac.clone().matrix("1 0 0 1 0.37 0.61");
        out.extend(at(&format!("fracm_tt{tt}"), fill(&fracm), &[72, 300, 600]));
        let fracs = frac.clone().matrix("1.3 0 0 1.3 0 0");
        out.extend(at(&format!("fracs_tt{tt}"), fill(&fracs), &[72, 300]));
        let flip = frac.clone().matrix("-1 0 0 1 0.37 0.61");
        out.extend(at(&format!("flipx_tt{tt}"), fill(&flip), &[72, 300]));
        let flip = frac.clone().matrix("1 0 0 -1 0.37 0.61");
        out.extend(at(&format!("flipy_tt{tt}"), fill(&flip), &[72, 300]));
    }
    // Overlap (`BBox` 30, step 20): the order of rule 4; gaps (`BBox` 10, step 20, background K).
    let ovl = pat(&format!("{C}0 0 30 30 re f {M}22 0 6 30 re f")).bbox("0 0 30 30");
    out.extend(at("ovl_tt2", fill(&ovl.clone().tt(2)), &[72, 300]));
    let gap = pat(&format!("{C}0 0 10 10 re f")).bbox("0 0 10 10");
    out.extend(at(
        "gap",
        tiled(&gap, &format!("{K}0 0 200 100 re f "), "10 10 180 80 re f"),
        &[72],
    ));
    // A step smaller than a pixel at TT 1 and TT 2 (§6.3).
    let fine = pat(&format!("{C}0 0 0.2 0.2 re f"))
        .bbox("0 0 0.5 0.5")
        .step("0.5", "0.5");
    out.extend(at("fine_tt1", fill(&fine), &[72]));
    out.extend(at("fine_tt2", fill(&fine.tt(2)), &[72]));
    out
}

/// Clip, stroke, uncoloured pattern, nested pattern.
fn kinds() -> Vec<Case> {
    let mut out = Vec::new();
    let p = pat(&format!("{C}0 0 10 10 re f {M}10 10 10 10 re f"));
    out.extend(at(
        "clip",
        tiled(&p, "", "20 20 m 180 30 l 100 90 l h W n 0 0 200 100 re f"),
        &[72, 300],
    ));
    out.extend(at(
        "eo",
        tiled(&p, "", "10 10 180 80 re 50 30 100 40 re f*"),
        &[72],
    ));
    out.extend(at(
        "stroke",
        pdf(
            "/Pattern CS /P SCN 9 w 20 20 m 180 30 l 100 90 l h S",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (200, 100),
        ),
        &[72, 300],
    ));
    out.extend(at(
        "fill_stroke",
        pdf(
            "/Pattern cs /P scn 0 0 0 1 K 3 w 20 20 m 180 30 l 100 90 l h B",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (200, 100),
        ),
        &[72],
    ));
    let pt2 = pat("0 0 10 10 re f").uncolored();
    out.extend(at(
        "pt2_cmyk",
        pdf(
            "/CsP cs 0 0 0 1 /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceCMYK] >>",
            &[pt2.object()],
            (200, 100),
        ),
        &[72],
    ));
    out.extend(at(
        "pt2_sep",
        pdf(
            "/CsP cs 0.5 /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern [/Separation /SpotA \
             /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 \
             >>]] >>",
            &[pt2.object()],
            (200, 100),
        ),
        &[72],
    ));
    // A pattern in a pattern cell: the outer one has step 40, inside it the squares of the inner
    // one with step 7.
    let inner = pat(&format!("{M}0 0 3 3 re f"))
        .bbox("0 0 7 7")
        .step("7", "7");
    let outer = pat("/Pattern cs /Q scn 0 0 30 30 re f")
        .bbox("0 0 40 40")
        .step("40", "40")
        .res("/Pattern << /Q 5 0 R >>");
    out.extend(at(
        "nested",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[outer.object(), inner.object()],
            (200, 100),
        ),
        &[72, 300],
    ));
    out.extend(text_and_stencil());
    out
}

/// Text `Tr` 0, 2, 4, 6 and a stencil with a tiling pattern (the area is what an ordinary fill
/// would paint).
fn text_and_stencil() -> Vec<Case> {
    let mut out = Vec::new();
    let p = pat(&format!("{C}0 0 10 10 re f {M}10 10 10 10 re f"));
    let font = "/F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    // A text stroke at 300 ppi: at 72, a 2–3 pt stroke in black is already 'by the standard' at the
    // stroker (thin lines, `/SA`; not from the pattern).
    let text = |name: &str, body: &str, ppis: &[u32]| {
        at(
            name,
            pdf(
                body,
                &format!("/Pattern << /P 4 0 R >> /Font << {font} >>"),
                &[p.object()],
                (200, 100),
            ),
            ppis,
        )
    };
    out.extend(text(
        "text_tr0",
        "/Pattern cs /P scn BT /F1 70 Tf 10 20 Td (AWg) Tj ET",
        &[72, 300],
    ));
    out.extend(text(
        "text_tr2",
        "/Pattern cs /P scn 0 0 0 1 K 2 w BT 2 Tr /F1 70 Tf 10 20 Td (AWg) Tj ET",
        &[300],
    ));
    out.extend(text(
        "text_tr4",
        &format!("/Pattern cs /P scn BT 4 Tr /F1 70 Tf 10 20 Td (AWg) Tj ET {K}0 0 200 50 re f"),
        &[72],
    ));
    out.extend(text(
        "text_tr6",
        "/Pattern cs /P scn 0 0 0 1 K 3 w BT 6 Tr /F1 70 Tf 10 20 Td (AW) Tj ET \
         0 1 1 0 k 0 50 200 50 re f",
        &[300],
    ));
    // An 8 × 8 stencil (a checkerboard of 1 bit each) across almost the whole page.
    let mask = common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    );
    out.extend(at(
        "stencil",
        pdf(
            "/Pattern cs /P scn q 160 0 0 80 20 10 cm /M Do Q",
            "/Pattern << /P 4 0 R >> /XObject << /M 5 0 R >>",
            &[p.object(), mask],
            (200, 100),
        ),
        &[72, 300],
    ));
    out.extend(at(
        "stencil_inline",
        pdf(
            "/Pattern cs /P scn q 120 0 0 60 40 20 cm BI /W 4 /H 4 /IM true /BPC 1 ID P0P0 EI \
             Q",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (200, 100),
        ),
        &[72],
    ));
    out
}

/// An image in the cell lies by the pixel centres (ISO 32000-2, 10.7.4), in the gs mode by the rule
/// of the pattern accumulator (`Context::Pattern`: fitting of all sides of an orthogonal image to
/// the grid): 1 × 1 and 2 × 2, TT 1 in the constant-step mode with scale and TT 2 with a fractional
/// phase.
///
fn images() -> Vec<Case> {
    let mut out = Vec::new();
    let thin = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0],
    );
    let img = pat("q 15 0 0 15 2.3 2.7 cm /Im Do Q")
        .tt(2)
        .matrix("1 0 0 1 0.37 0.61")
        .res("/XObject << /Im 5 0 R >>");
    out.extend(at(
        "image_thin",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[img.object(), thin],
            (200, 100),
        ),
        &[72, 300],
    ));
    let image = common::stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0, 255, 128, 64],
    );
    // `BBox` 19.2 with step 19.3: the constant-step mode with scale at both 72 and 300 ppi (|b −
    // |s|| = 0.1 and 0.42 px).
    let img = pat("q 15 0 0 15 2 2 cm /Im Do Q")
        .bbox("0 0 19.2 19.2")
        .step("19.3", "19.3")
        .res("/XObject << /Im 5 0 R >>");
    out.extend(at(
        "image",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[img.object(), image.clone()],
            (200, 100),
        ),
        &[72, 300],
    ));
    let img = pat("q 15 0 0 15 2.3 2.7 cm /Im Do Q")
        .tt(2)
        .matrix("1 0 0 1 0.37 0.61")
        .res("/XObject << /Im 5 0 R >>");
    out.extend(at(
        "image_tt2m",
        pdf(
            "/Pattern cs /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >>",
            &[img.object(), image],
            (200, 100),
        ),
        &[72, 300],
    ));
    // gs fits the image to whole pixels, as the gs mode does.
    let rec = Expect::StandardRec("image_cell_fit");
    out.into_iter().map(|case| case.expect(rec)).collect()
}

/// A `/Matrix` rotation by 90° (xx = yy = 0 on the device: the pattern axes swap) and an uncoloured
/// pattern with a base replaced by `/DefaultGray` γ 2.2 (M3; step 0, item 5, `pt2_gray_default`: gs
/// gives C220 M200 Y170 K237).
fn turns() -> Vec<Case> {
    let mut out = Vec::new();
    let sq3 = format!("{C}0 0 3 3 re f");
    for tt in [1, 2] {
        let frac = pat(&sq3)
            .tt(tt)
            .bbox("0 0 10.3 10.3")
            .step("10.3", "10.3")
            .matrix("0 1 -1 0 200 0.37");
        out.extend(at(&format!("rot90_tt{tt}"), fill(&frac), &[72, 300]));
    }
    let ovl = pat(&format!("{C}0 0 30 30 re f {M}22 0 6 30 re f"))
        .bbox("0 0 30 30")
        .tt(2)
        .matrix("0 1 -1 0 200 0");
    out.extend(at("ovl_rot90", fill(&ovl), &[72]));
    let pt2 = pat("0 0 10 10 re f").uncolored();
    let grey = common::stream("/N 1", &common::g22_icc());
    out.extend(at(
        "pt2_gray_default",
        pdf(
            "/CsP cs 0 /P scn 0 0 200 100 re f",
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceGray] \
             /DefaultGray [/ICCBased 5 0 R] >>",
            &[pt2.object(), grey],
            (200, 100),
        ),
        &[72],
    ));
    out
}

/// Under the compositor, where gs = the standard (step 0, item 4 and 'Where gs = the standard'):
/// one implicit group per area. The page transparency comes from `ca`/`CA` of the painting with the
/// pattern or from a neighbouring object with `ca 0.5` (`side`).
fn composed() -> Vec<Case> {
    let mut out = Vec::new();
    let side = format!("q /H gs {K}150 0 50 20 re f Q ");
    let gs =
        |extra: &str| format!("/ExtGState << /S << /ca 0.5 /CA 0.5 >> /H << /ca 0.5 >> {extra}>>");
    let page = |p: &Pat, body: &str, res: &str, more: &[Vec<u8>]| {
        let mut objs = vec![p.object()];
        objs.extend(more.iter().cloned());
        pdf(
            body,
            &format!("/Pattern << /P 4 0 R >> {}", gs(res)),
            &objs,
            (200, 100),
        )
    };
    // Tiles without overlap, `ca 0.5`: C128 everywhere (`two_nov`).
    let seam = pat(&format!("{C}0 0 20 20 re f {M}5 5 10 10 re f"));
    out.extend(at(
        "cmp_nov_ca",
        page(&seam, "/S gs /Pattern cs /P scn 0 0 200 100 re f", "", &[]),
        &[72, 300],
    ));
    // Overlap under a state mask: one group (C127 in gs in all classes).
    let ovl = pat(&format!("{C}0 0 30 20 re f")).bbox("0 0 30 20");
    let mask = common::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency /CS \
         /DeviceGray >>",
        b"0.5 g 0 0 200 100 re f",
    );
    out.extend(at(
        "cmp_ovl_mask",
        page(
            &ovl,
            "/Q gs /Pattern cs /P scn 0 0 200 100 re f",
            "/Q << /SMask << /S /Luminosity /G 5 0 R >> >> ",
            &[mask],
        ),
        &[72],
    ));
    // Overlap, `ca` 1 for the fill, the page transparency from a neighbour: the tiles in order.
    out.extend(at(
        "cmp_ovl_opaque",
        page(
            &ovl,
            &format!("{side}/Pattern cs /P scn 0 0 200 100 re f"),
            "",
            &[],
        ),
        &[72],
    ));
    // Multiply inside the cell (the pattern resources are class C, `ca` 1): the non-isolated group
    // sees the background (`mul_cell`: C255 M255).
    let mul =
        pat(&format!("/U gs {C}0 0 10 10 re f")).res("/ExtGState << /U << /BM /Multiply >> >>");
    out.extend(at(
        "cmp_mul_cell",
        page(
            &mul,
            &format!("{M}0 0 200 100 re f /Pattern cs /P scn 0 0 200 100 re f"),
            "",
            &[],
        ),
        &[72],
    ));
    // `ca 0.5` inside the cell (class B), `ca` 1 for the fill (`ovl_cell`).
    let cell_ca = pat(&format!("/U gs {C}0 0 30 20 re f"))
        .bbox("0 0 30 20")
        .res("/ExtGState << /U << /ca 0.5 >> >>");
    out.extend(at(
        "cmp_ovl_cell_ca",
        page(&cell_ca, "/Pattern cs /P scn 0 0 200 100 re f", "", &[]),
        &[72],
    ));
    // A path stroke with a pattern with `CA 0.5`, tiles without overlap (`CA` is the group alpha).
    out.extend(at(
        "cmp_stroke_ca",
        page(
            &seam,
            "/S gs 12 w /Pattern CS /P SCN 10 50 m 190 50 l S",
            "",
            &[],
        ),
        &[300],
    ));
    // `B` with a pattern fill at `ca` = `CA` = 1 (no implicit group of §11.7.4.4).
    out.extend(at(
        "cmp_fill_stroke",
        page(
            &seam,
            &format!("{side}/Pattern cs /P scn 0 0 0 1 K 4 w 20 20 160 60 re B"),
            "",
            &[],
        ),
        &[300],
    ));
    // An uncoloured pattern with `ca 0.5`, base DeviceCMYK.
    let pt2 = pat("0 0 10 10 re f").uncolored();
    out.extend(at(
        "cmp_pt2_ca",
        pdf(
            "/S gs /CsP cs 0 0 0 1 /P scn 0 0 200 100 re f",
            &format!(
                "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceCMYK] >> {}",
                gs("")
            ),
            &[pt2.object()],
            (200, 100),
        ),
        &[72],
    ));
    // A nested pattern under `ca 0.5`.
    let inner = pat(&format!("{M}0 0 2 2 re f"))
        .bbox("0 0 4 4")
        .step("4", "4");
    let nested = pat("/Pattern cs /Q scn 0 0 10 10 re f").res("/Pattern << /Q 5 0 R >>");
    out.extend(at(
        "cmp_nested_ca",
        pdf(
            "/S gs /Pattern cs /P scn 0 0 200 100 re f",
            &format!("/Pattern << /P 4 0 R >> {}", gs("")),
            &[nested.object(), inner.object()],
            (200, 100),
        ),
        &[72],
    ));
    // Text and a stencil with a pattern under `ca 0.5`.
    let font = "/F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    out.extend(at(
        "cmp_text_ca",
        pdf(
            "/S gs /Pattern cs /P scn BT /F1 70 Tf 10 20 Td (AWg) Tj ET",
            &format!("/Pattern << /P 4 0 R >> /Font << {font} >> {}", gs("")),
            &[seam.object()],
            (200, 100),
        ),
        &[72, 300],
    ));
    let stencil = common::stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
         /BitsPerComponent 1",
        &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
    );
    out.extend(at(
        "cmp_stencil_ca",
        pdf(
            "/S gs /Pattern cs /P scn q 160 0 0 80 20 10 cm /M Do Q",
            &format!("/Pattern << /P 4 0 R >> /XObject << /M 5 0 R >> {}", gs("")),
            &[seam.object(), stencil],
            (200, 100),
        ),
        &[72],
    ));
    out
}

// ---------------------------------------------------------------- start of the cell

/// A 100 × 100 pt form with the dictionary `/Resources << res >>` (`None` means without
/// `/Resources`).
fn form(res: Option<&str>, content: &str) -> Vec<u8> {
    let res = res.map_or(String::new(), |r| format!(" /Resources << {r} >>"));
    common::stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100]{res}"),
        content.as_bytes(),
    )
}

/// Fill of the form with the pattern `/P` over the whole page.
const FILL: &str = "/Pattern cs /P scn 0 0 100 100 re f";

/// The start of the cell is the start of the frame where the pattern was set as the colour (ISO
/// 32000-2 §8.7.3.1, step b; T1, T2), a pattern colour at the start of the cell (T6).
///
///
fn start_scenes() -> Vec<(&'static str, Vec<u8>)> {
    let cell = |c: &str| pat(c).bbox("0 0 10 10").step("10", "10").object();
    let fm = |content: &str| form(Some("/Pattern << /P 5 0 R >>"), content);
    let page = |content: &str, res: &str, extra: &[Vec<u8>]| pdf(content, res, extra, (100, 100));
    let xo = "/XObject << /Fm 4 0 R >>";
    let plain = cell("0 0 10 10 re f");
    let rgb = cell("0.2 0.6 0.3 rg 0 0 10 10 re f");
    // t6: F0 sets P (object 6) and calls Fm; Fm sets its own P (`own`) and fills; the cell of Fm
    // without a colour draws with the inherited P from F0, whose cell is from the start of the page
    // (cyan).
    let f0 = form(
        Some("/Pattern << /P 6 0 R >> /XObject << /Fm 5 0 R >>"),
        "/Pattern cs /P scn /Fm Do",
    );
    let fm_with = |own: u32| form(Some(&format!("/Pattern << /P {own} 0 R >>")), FILL);
    let c5 = cell("0 0 5 5 re f");
    let f0_xo = "/XObject << /F0 4 0 R >>";
    vec![
        (
            "t1",
            page(&format!("{C}/Fm Do"), xo, &[fm(FILL), plain.clone()]),
        ),
        (
            "t1n",
            page(
                &format!("{C}/Fm Do"),
                &format!("{xo} /Pattern << /P 5 0 R >>"),
                &[form(None, FILL), plain.clone()],
            ),
        ),
        (
            "t2",
            page("6 w /Fm Do", xo, &[fm(FILL), cell("5 0 m 5 10 l S")]),
        ),
        (
            "t3",
            page(
                "/O gs /Fm Do",
                &format!("{xo} /ExtGState << /O 6 0 R >>"),
                &[
                    fm(FILL),
                    cell(&format!("{C}0 0 10 10 re f 0 0 1 0 k 2 2 6 6 re f")),
                    b"<< /Type /ExtGState /OP true /op true /OPM 1 >>".to_vec(),
                ],
            ),
        ),
        (
            "t4",
            page(
                "/A gs /Fm Do",
                &format!("{xo} /ExtGState << /A 6 0 R >>"),
                &[fm(FILL), plain, b"<< /ca 0.5 /CA 0.5 >>".to_vec()],
            ),
        ),
        (
            "c1",
            page(
                "/AbsoluteColorimetric ri /Fm Do",
                xo,
                &[fm(&format!("/RelativeColorimetric ri {FILL}")), rgb.clone()],
            ),
        ),
        (
            "c1p",
            page(
                &format!("/AbsoluteColorimetric ri {FILL}"),
                "/Pattern << /P 4 0 R >>",
                &[rgb],
            ),
        ),
        (
            "t6",
            page(
                &format!("{C}/F0 Do"),
                f0_xo,
                &[f0.clone(), fm_with(7), c5.clone(), c5.clone()],
            ),
        ),
        // t6s: the same, with one pattern object in F0 and Fm: by the standard cyan, in gs empty.
        (
            "t6s",
            page(&format!("{C}/F0 Do"), f0_xo, &[f0, fm_with(6), c5]),
        ),
    ]
}

//
//
//
fn starts() -> Vec<Case> {
    let scenes = start_scenes();
    let twin = scenes
        .iter()
        .find(|(name, _)| *name == "t6")
        .map(|(_, pdf)| pdf.clone())
        .expect("t6");
    // Twin of t2: the same cell with a fill of the stroke rectangle of width 6 (`butt` caps).
    let fm = form(Some("/Pattern << /P 5 0 R >>"), FILL);
    let rect = pat("2 0 6 10 re f").bbox("0 0 10 10").step("10", "10");
    let t2_twin = pdf(
        "6 w /Fm Do",
        "/XObject << /Fm 4 0 R >>",
        &[fm, rect.object()],
        (100, 100),
    );
    let mut out = Vec::new();
    for (name, pdf) in scenes {
        let cases = at(&format!("start_{name}"), pdf, &[72]);
        out.extend(cases.into_iter().map(|c| match name {
            // gs reports a repair: a circular reference (t6s), the stream inherited a resource
            // (t1n): measured without `-q`, step 3.
            "t6s" => c.standard_as("§8.7.3.1 b", twin.clone()).complaint(),
            "t1n" => c.complaint(),
            // Width 1 will not agree with a twin.
            //
            //
            "t2" => c.standard_as("table 51 and 10.7.5", t2_twin.clone()),
            _ => c,
        }));
    }
    out
}

fn t6s() -> Vec<u8> {
    start_scenes()
        .into_iter()
        .find(|(name, _)| *name == "t6s")
        .map(|(_, pdf)| pdf)
        .expect("t6s")
}

/// t6s by the standard: exactly one `pdf.by_standard` record, with the number 1: one cell of Fm
/// inside a cell of the same object (cell repeats skipped).
#[test]
fn nested_pattern_record_counts_cells() {
    let (_, standard) = own(&t6s(), 72, false, false);
    assert_eq!(
        standard,
        vec![format!("{}1", ifpdf_render::PATTERN_NESTED_BY_STANDARD)]
    );
}

/// t6s in the gs mode = gs byte for byte (the cell is empty), without a record and with a count of
/// 0; by the standard it is otherwise.
#[test]
fn nested_pattern_gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s173-nested");
    let pdf = t6s();
    let input = common::input(&dir.0, "t6s", &pdf);
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
    recipe.profiles = Some(common::Set::Gsref.recipe());
    let (reference, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("gs reference");
    let gs = common::plates_hash(&reference);
    //
    //
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(72);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = true;
    let plain = ifpdf_render::render(&doc, &page, &options).expect("gs mode, without the draft");
    assert_eq!(
        common::plates_hash(&common::to_gsref(&plain.plates)),
        gs,
        "gs mode without the draft"
    );
    options.draft = true;
    let r = ifpdf_render::render(&doc, &page, &options).expect("gs mode, draft");
    assert_eq!(
        common::plates_hash(&common::to_gsref(&r.plates)),
        gs,
        "gs mode"
    );
    assert_eq!(r.spent.pattern_nested, 0, "gs mode: count 0");
    assert!(
        r.warnings
            .iter()
            .all(|w| w.code != ifpdf_content::BY_STANDARD),
        "gs mode without a record: {:?}",
        r.warnings
    );
    let (normal, _) = own(&pdf, 72, false, false);
    assert_ne!(common::plates_hash(&normal), gs, "by the standard ≠ gs");
}

/// The `psdcmyk16` jobs of the class '16-bit quantization': a group of tiles of a colour pattern
/// with `ca` ≠ 1: the group formula is the same, gs at 16 bits rounds the alpha of the tile group
/// in its own way (at 8 bits byte for byte). The comparison with gs is |Δ| ≤ [`QUANT16_TOLERANCE`]
/// on each plate.
///
const QUANT16: [&str; 6] = [
    "cmp_nov_ca@72",
    "cmp_nov_ca@300",
    "cmp_stroke_ca@300",
    "cmp_nested_ca@72",
    "cmp_stencil_ca@72",
    // A form fill with a pattern at `ca 0.5` on `Do`.
    "start_t4@72",
];
const QUANT16_TOLERANCE: u16 = 2;

/// A text stroke with a tiling pattern.
///
///
///
///
fn text_strokes() -> Vec<Case> {
    let scene = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s173_p2/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let mut out = Vec::new();
    for name in [
        "a2_tile",
        "a3_quarter",
        "a4_uncol",
        "b2_tile",
        "b4_tiles",
        "c1_clip",
        "d2_tile_ca",
        "e2_op_tile",
        "f2_tile_tk",
        "g1_quarter_ovl",
    ] {
        let cases = at(&format!("s173p2_{name}"), scene(name), &[300]);
        out.extend(cases.into_iter().map(|c| match name {
            "b2_tile" => c.standard_as("§9.3.6", scene("b2g_split")),
            "b4_tiles" => c.standard_as("§9.3.6", scene("b4g_split")),
            _ => c,
        }));
    }
    out
}

/// A `B` with a tiling part in the implicit group §11.7.4.4 (left) beside its explicit twin
/// (right), case `<state>_<fill><stroke>` as in `fill_stroke_pattern.rs`. Not here yet: SU
/// and the text t1–t5s, "by the standard" as their solid twins.
///
///
fn fill_strokes() -> Vec<Case> {
    let scene = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s185/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let mut names = Vec::new();
    for state in ["A", "U", "M", "O", "S", "SM", "G1", "G2"] {
        for pair in ["tK", "Ct", "tt"] {
            names.push(format!("{state}_{pair}"));
        }
    }
    for op in ["opb", "opE", "opJ"] {
        names.push(format!("{op}_tK"));
    }
    let mut out = Vec::new();
    for name in names {
        out.extend(at(&format!("s185_{name}"), scene(&name), &[300]));
    }
    out
}

fn all() -> Vec<Case> {
    let mut out = axial();
    out.extend(kinds());
    out.extend(images());
    out.extend(turns());
    out.extend(composed());
    out.extend(starts());
    out.extend(text_strokes());
    out.extend(fill_strokes());
    let marked = out
        .iter()
        .filter(|c| QUANT16.contains(&c.name.as_str()))
        .count();
    assert_eq!(
        marked,
        QUANT16.len(),
        "the list '16-bit quantization' is out of date"
    );
    out.into_iter()
        .map(|c| {
            if QUANT16.contains(&c.name.as_str()) {
                c.on_psd(Expect::Quant16(QUANT16_TOLERANCE))
            } else {
                c
            }
        })
        .collect()
}

#[test]
fn hashes() {
    harness::hashes(&all(), FILE, TITLE, HINT);
}

#[test]
fn with_gs() {
    harness::with_gs(&all(), FILE, TITLE, HINT);
}

/// Debugging: the pixels of the own render against gs for the scene `PDFE_TILING_CASE` (name@ppi),
/// the first differences per plate.
#[test]
#[ignore]
fn debug_case() {
    let Ok(name) = std::env::var("PDFE_TILING_CASE") else {
        return;
    };
    // `pwNN@ppi`: row NN of the pairwise plan A3.
    let mut cases = all();
    if let Some((n, ppi)) = name.strip_prefix("pw").and_then(|r| r.split_once('@'))
        && let (Ok(n), Ok(ppi)) = (n.parse::<usize>(), ppi.parse::<u32>())
    {
        cases = at(&format!("pw{n:02}"), pair_pdf(&PAIRWISE[n]), &[ppi]);
    }
    let case = cases.iter().find(|c| c.name == name).expect("scene");
    let dir = common::Temp::new("tiling-debug");
    let input = common::input(&dir.0, &case.name, &case.pdf);
    let cache = common::cache();
    // `PDFE_TILING_PSD=1`: 16 bits (`psdcmyk16`).
    let psd = std::env::var_os("PDFE_TILING_PSD").is_some();
    let device = if psd {
        gsref::Device::Psdcmyk16
    } else {
        gsref::Device::Tiffsep
    };
    let mut recipe = gsref::Recipe::new(device, case.ppi);
    recipe.profiles = Some(common::Set::Gsref.recipe());
    let (gs, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("reference");
    let mut options = ifpdf_render::Options::new(case.ppi);
    options.profiles = common::Set::Gsref.render();
    if psd {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    let (own, _) = harness::ours(&case.pdf, &options, psd).expect("own render");
    for plate in &gs.plates {
        let mine = own.plates.iter().find(|p| p.name == plate.name);
        let value = |p: &gsref::Plane, at: usize| match &p.ink {
            gsref::Samples::U8(v) => u32::from(v[at]),
            gsref::Samples::U16(v) => u32::from(v[at]),
        };
        if std::env::var_os("PDFE_TILING_COLUMN").is_some() {
            let x: u32 = std::env::var("PDFE_TILING_COLUMN")
                .unwrap()
                .parse()
                .unwrap();
            let col = |p: Option<&gsref::Plane>| -> String {
                (0..gs.height)
                    .map(|y| {
                        let v = p.map_or(0, |p| value(p, (y * gs.width + x) as usize));
                        if v == 0 { '.' } else { '#' }
                    })
                    .collect()
            };
            eprintln!(
                "{} gs  {}",
                String::from_utf8_lossy(&plate.name),
                col(Some(plate))
            );
            eprintln!("{} own {}", String::from_utf8_lossy(&plate.name), col(mine));
        }
        let mut shown = 0;
        for y in 0..gs.height {
            for x in 0..gs.width {
                let at = (y * gs.width + x) as usize;
                let g = value(plate, at);
                let o = mine.map_or(0, |p| value(p, at));
                if g != o && shown < 40 {
                    eprintln!(
                        "{} ({x}, {y}): gs {g}, own {o}",
                        String::from_utf8_lossy(&plate.name)
                    );
                    shown += 1;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- record `tiling_tt1_spacing`

/// TT 1 outside the constant-step mode (|b − |s|| ≥ 0.5 px): a 3 × 3 pt square at the start of the
/// cell; (name, `BBox` along x, step, ppi).
const SPACING: [(&str, &str, &str, u32); 3] = [
    ("spacing_5_3", "5.3", "10.3", 72),
    ("spacing_10_1", "10.1", "10.3", 300),
    ("spacing_2s", "20.6", "10.3", 72),
];

fn spacing_pdf(bbox_x: &str, step: &str) -> Vec<u8> {
    fill(
        &pat(&format!("{C}0 0 3 3 re f"))
            .bbox(&format!("0 0 {bbox_x} {step}"))
            .step(step, step),
    )
}

/// The own render `tiffsep`: plates `gsref`, texts `pdf.by_standard`.
fn own(pdf: &[u8], ppi: u32, gs_mode: bool, rollback: bool) -> (gsref::Rendered, Vec<String>) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(ppi);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = gs_mode;
    options.rollback.tiling_tt1_spacing = rollback;
    let r = ifpdf_render::render(&doc, &page, &options).expect("own render");
    let standard = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect();
    (common::to_gsref(&r.plates), standard)
}

/// The starts and widths of the painted spans of row `y` of the Cyan plate.
fn runs_of(r: &gsref::Rendered, y: u32) -> Vec<(u32, u32)> {
    let plate = r.plates.iter().find(|p| p.name == b"Cyan").expect("Cyan");
    let gsref::Samples::U8(v) = &plate.ink else {
        panic!("8 bits");
    };
    let mut out: Vec<(u32, u32)> = Vec::new();
    for x in 0..r.width {
        if v[(y * r.width + x) as usize] == 0 {
            continue;
        }
        match out.last_mut() {
            Some((start, width)) if *start + *width == x => *width += 1,
            _ => out.push((x, 1)),
        }
    }
    out
}

fn spacing_text() -> &'static str {
    ifpdf_render::GS_MODE_RECORDS
        .iter()
        .find(|r| r.code == "tiling_tt1_spacing")
        .expect("record kind")
        .text
}

/// By the standard (table 75): the tile starts are k·round(s) from the start of the raster of tile
/// 0 (phase 0 for `BBox` at the origin), the square width is ⌈3·ppi/72⌉ (the 'touched is painted'
/// rule from an integer start); exactly one record. The rollback is the ⌊k·s⌋ of gs: other starts,
/// no record.
#[test]
fn tt1_spacing_by_standard() {
    for (name, bbox, step, ppi) in SPACING {
        let pdf = spacing_pdf(bbox, step);
        let scale = (f64::from(ppi) / 72.0) as f32;
        let s = f64::from(step.parse::<f32>().unwrap() * scale);
        let p = s.round() as u32;
        let width = (3.0 * f64::from(ppi) / 72.0 - 1e-9).ceil() as u32;
        let (r, standard) = own(&pdf, ppi, false, false);
        let row = r.height - 2;
        let runs = runs_of(&r, row);
        assert!(runs.len() >= 8, "{name}: {runs:?}");
        for (k, &(start, w)) in runs.iter().enumerate() {
            assert_eq!(start, k as u32 * p, "{name}: tile origin {k}");
            if start + w < r.width {
                assert_eq!(w, width, "{name}: square width {k}");
            }
        }
        assert_eq!(standard, vec![spacing_text().to_string()], "{name}");
        let (back, standard) = own(&pdf, ppi, false, true);
        let starts: Vec<u32> = runs_of(&back, row).iter().map(|r| r.0).collect();
        let floor: Vec<u32> = (0..starts.len() as u32)
            .map(|k| f64::from(k as f32 * s as f32).floor() as u32)
            .collect();
        assert_eq!(starts, floor, "{name}: rollback, ⌊k·s⌋ gs");
        assert!(standard.is_empty(), "{name}: rollback without a record");
    }
}

/// The gs mode = gs byte for byte on the scenes of the record; by the standard it differs from gs.
#[test]
fn tt1_spacing_gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-spacing");
    for (name, bbox, step, ppi) in SPACING {
        let pdf = spacing_pdf(bbox, step);
        let input = common::input(&dir.0, name, &pdf);
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, ppi);
        recipe.profiles = Some(common::Set::Gsref.recipe());
        let (reference, _) =
            gsref::reference_full(&cache, &input, 1, &recipe).expect("gs reference");
        let gs = common::plates_hash(&reference);
        let (mode, standard) = own(&pdf, ppi, true, false);
        assert_eq!(common::plates_hash(&mode), gs, "{name}: gs mode");
        assert!(standard.is_empty(), "{name}: gs mode without a record");
        let (normal, _) = own(&pdf, ppi, false, false);
        assert_ne!(
            common::plates_hash(&normal),
            gs,
            "{name}: by the standard ≠ gs"
        );
    }
}

/// A turned lattice of TT 1 at 300 ppi, the cell filled to its `BBox` (ISO 32000-2, 10.7.4 and
/// Table 74): no pixel of the area is left unpainted; a mark in the cell stands at i·U + j·V, the
/// steps U and V rounded to whole pixels; one record. The rollback gives the places of gs,
/// ⌊f32(i·u + j·v)⌋, and no record.
#[test]
fn turned_tt1_spacing_by_standard() {
    const PPI: u32 = 300;
    let k = (f64::from(PPI) / 72.0) as f32;
    for (name, m) in [
        ("rot", [0.866025f32, 0.5, -0.5, 0.866025, 47.37, 43.71]),
        ("skew", [1.0, 0.0, 0.3, 1.0, 47.37, 43.71]),
    ] {
        let p = pat(&format!("{C}0 0 20 20 re f {M}8 8 4 4 re f"))
            .bbox("0 0 20 20")
            .step("20", "20")
            .matrix(&m.map(|v| v.to_string()).join(" "));
        let pdf = pdf(
            "/Pattern cs /P scn 10 10 80 80 re f",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (100, 100),
        );
        // The steps on the device, y down; the middle of the mark of the tile (0, 0).
        let u = (m[0] * k * 20.0, -m[1] * k * 20.0);
        let v = (m[2] * k * 20.0, -m[3] * k * 20.0);
        let at = (
            (m[4] + 10.0 * (m[0] + m[2])) * k,
            (100.0 - m[5] - 10.0 * (m[1] + m[3])) * k,
        );
        let gs = |i: i32, j: i32| {
            let of = |u: f32, v: f32| {
                let s = f64::from(i) * f64::from(u) + f64::from(j) * f64::from(v);
                (s as f32).floor() as i32
            };
            (of(u.0, v.0), of(u.1, v.1))
        };
        let whole = |i: i32, j: i32| {
            let of = |u: f32, v: f32| i * u.round() as i32 + j * v.round() as i32;
            (of(u.0, v.0), of(u.1, v.1))
        };
        // How many tiles stand at `shift` from the tile (0, 0), and how many do not.
        let standing = |r: &gsref::Rendered, shift: &dyn Fn(i32, i32) -> (i32, i32)| {
            let plate = r.plates.iter().find(|p| p.name == b"Magenta").expect("M");
            let around = |(dx, dy): (i32, i32)| -> Option<Vec<u32>> {
                let (cx, cy) = (at.0 as i32 + dx, at.1 as i32 + dy);
                let inside = |c: i32| (42 + 20..374 - 20).contains(&c);
                (inside(cx) && inside(cy)).then(|| {
                    (cy - 20..cy + 20)
                        .flat_map(|y| (cx - 20..cx + 20).map(move |x| (x, y)))
                        .map(|(x, y)| sample_at(plate, (y * r.width as i32 + x) as usize))
                        .collect()
                })
            };
            let first = around((0, 0)).expect("the tile (0, 0) lies in the area");
            assert!(first.contains(&255) && first.contains(&0), "{name}");
            let tiles = (-6..7).flat_map(|i| (-6..7).map(move |j| (i, j)));
            let marks: Vec<bool> = tiles
                .filter_map(|(i, j)| around(shift(i, j)))
                .map(|mark| mark == first)
                .collect();
            let stand = marks.iter().filter(|&&m| m).count();
            (stand, marks.len() - stand)
        };
        let (r, standard) = own(&pdf, PPI, false, false);
        let ink = |x: u32, y: u32| ink_at(&r, b"Cyan", x, y) + ink_at(&r, b"Magenta", x, y);
        let seams = (42..374)
            .flat_map(|y| (42..374).map(move |x| (x, y)))
            .filter(|&(x, y)| ink(x, y) == 0)
            .count();
        assert_eq!(seams, 0, "{name}: unpainted pixels between touching tiles");
        let (stand, off) = standing(&r, &whole);
        assert!(stand >= 8 && off == 0, "{name}: {stand} {off}");
        assert_eq!(standard, vec![spacing_text().to_string()], "{name}");
        let (back, standard) = own(&pdf, PPI, false, true);
        let (stand, off) = standing(&back, &gs);
        assert!(stand >= 8 && off == 0, "{name}: rollback, {stand} {off}");
        assert!(standing(&back, &whole).1 > 0, "{name}: the two rules agree");
        assert!(standard.is_empty(), "{name}: rollback without a record");
    }
}

// ---------------------------------------------------------------- compositor records

/// Scenes of the records `tiling_overlap_alpha` and `tiling_inherit_alpha` (step 0, item 4,
/// `pred`): pattern TT 1, cell C over the whole `BBox` 30 × 10, step 20 (overlap along x 25–30 pt,
/// gap along y 10–20 pt), a page fill with `ca 0.5`; the pattern resources are (kind, resources,
/// whether the fill also has a soft mask that is 1 everywhere). Under a mask gs applies `ca` twice
/// in a cell with `ca` or `/BM`.
const ALPHA_RECORDS: [(&str, &str, bool); 5] = [
    ("tiling_overlap_alpha", "", false),
    (
        "tiling_inherit_alpha",
        "/ExtGState << /U << /ca 0.5 >> >>",
        false,
    ),
    (
        "tiling_overlap_alpha",
        "/ExtGState << /U << /BM /Multiply >> >>",
        false,
    ),
    (
        "tiling_inherit_alpha",
        "/ExtGState << /U << /ca 0.5 >> >>",
        true,
    ),
    (
        "tiling_overlap_alpha",
        "/ExtGState << /U << /BM /Multiply >> >>",
        true,
    ),
];

/// The graphics state of the scenes: `ca 0.5`, with `masked` a soft mask whose group (object 5)
/// is 1 everywhere.
fn alpha_state(masked: bool) -> &'static str {
    if masked {
        "/S << /ca 0.5 /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >>"
    } else {
        "/S << /ca 0.5 >>"
    }
}

fn alpha_objects(p: &Pat, masked: bool) -> Vec<Vec<u8>> {
    let mut objects = vec![p.object()];
    if masked {
        let group = b"1 g 0 0 200 100 re f";
        let mut body = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
             /CS /DeviceGray >> /Length {} >>\nstream\n",
            group.len()
        )
        .into_bytes();
        body.extend_from_slice(group);
        body.extend_from_slice(b"\nendstream");
        objects.push(body);
    }
    objects
}

fn alpha_pdf(res: &str, masked: bool) -> Vec<u8> {
    let p = pat(&format!("{C}0 0 30 10 re f"))
        .bbox("0 0 30 10")
        .res(res);
    pdf(
        "/S gs /Pattern cs /P scn 0 0 200 100 re f",
        &format!(
            "/Pattern << /P 4 0 R >> /ExtGState << {} >>",
            alpha_state(masked)
        ),
        &alpha_objects(&p, masked),
        (200, 100),
    )
}

fn own_with(
    pdf: &[u8],
    gs_mode: bool,
    rollback: ifpdf_render::Rollback,
) -> (gsref::Rendered, Vec<String>) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(72);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = gs_mode;
    options.rollback = rollback;
    let r = ifpdf_render::render(&doc, &page, &options).expect("own render");
    let standard = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect();
    (common::to_gsref(&r.plates), standard)
}

/// The C colourant of the pixel (x, y) pt of a 200 × 100 page at 72 ppi.
fn cyan_at(r: &gsref::Rendered, x: u32, y: u32) -> u32 {
    let plate = r.plates.iter().find(|p| p.name == b"Cyan").expect("Cyan");
    let gsref::Samples::U8(v) = &plate.ink else {
        panic!("8 bits");
    };
    u32::from(v[((100 - y - 1) * r.width + x) as usize])
}

fn record_text(code: &str) -> String {
    ifpdf_render::GS_MODE_RECORDS
        .iter()
        .find(|r| r.code == code)
        .expect("record kind")
        .text
        .to_string()
}

/// By the standard (rule 2; ISO 32000-2 §11.6.7): one group with `ca` 0.5, the cell with `ca` 1: C
/// = round(255·0.5) on the overlap and outside it, 0 in the gap; exactly one record of its own
/// kind. The rollback of the record is the gs rule: there is no record and the overlap is
/// different; the rollback `tiling_group_per_tile`: the overlap is different.
#[test]
fn alpha_records_by_standard() {
    let c = (255.0f64 * 0.5).round() as u32;
    for (code, res, masked) in ALPHA_RECORDS {
        let pdf = alpha_pdf(res, masked);
        let (r, standard) = own_with(&pdf, false, ifpdf_render::Rollback::default());
        let (over, outside, gap) = (cyan_at(&r, 25, 5), cyan_at(&r, 10, 5), cyan_at(&r, 10, 15));
        assert_eq!((over, outside, gap), (c, c, 0), "{code} {res} {masked}");
        assert_eq!(standard, vec![record_text(code)], "{code} {res}");
        let rollback = ifpdf_render::Rollback::from_stand(code).expect("rollback");
        let (back, standard) = own_with(&pdf, false, rollback);
        assert!(
            standard.is_empty(),
            "{code} {res}: rollback without a record"
        );
        assert_ne!(
            cyan_at(&back, 25, 5),
            c,
            "{code} {res}: rollback is the gs rule"
        );
        let per_tile =
            ifpdf_render::Rollback::from_stand("tiling_group_per_tile").expect("rollback");
        let (back, _) = own_with(&pdf, false, per_tile);
        assert_ne!(cyan_at(&back, 25, 5), c, "{code} {res}: a group per tile");
    }
}

/// The gs mode = gs byte for byte on the scenes of the records (8 bits), and a second fill with the
/// same pattern with `ca` 1 (the gs cache); by the standard it differs from gs.
#[test]
fn alpha_records_gs_mode_is_gs() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-alpha");
    for (n, (code, res, masked)) in ALPHA_RECORDS.iter().enumerate() {
        let p = pat(&format!("{C}0 0 30 10 re f"))
            .bbox("0 0 30 10")
            .res(res);
        let two = pdf(
            "q /S gs /Pattern cs /P scn 0 50 200 50 re f Q /Pattern cs /P scn 0 0 200 50 re f",
            &format!(
                "/Pattern << /P 4 0 R >> /ExtGState << {} >>",
                alpha_state(*masked)
            ),
            &alpha_objects(&p, *masked),
            (200, 100),
        );
        for (m, pdf) in [alpha_pdf(res, *masked), two].into_iter().enumerate() {
            let name = format!("alpha_{n}_{m}");
            let input = common::input(&dir.0, &name, &pdf);
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (reference, _) =
                gsref::reference_full(&cache, &input, 1, &recipe).expect("gs reference");
            let gs = common::plates_hash(&reference);
            let (mode, standard) = own_with(&pdf, true, ifpdf_render::Rollback::default());
            assert_eq!(common::plates_hash(&mode), gs, "{code} {name}: gs mode");
            assert!(
                standard.is_empty(),
                "{code} {name}: gs mode without a record"
            );
            let (normal, _) = own_with(&pdf, false, ifpdf_render::Rollback::default());
            assert_ne!(
                common::plates_hash(&normal),
                gs,
                "{code} {name}: by the standard ≠ gs"
            );
        }
    }
}

// ---------------------------------------------------------------- `Tr` 2, 6 per glyph

/// Text `Tr` `tr` with a tiling pattern fill and a K stroke of 3 pt; the 'A' glyphs of Helvetica 60
/// pt with `Tc` −20 overlap (width 40 pt, step 20 pt); the show is `shows`.
fn overlap_pdf(tr: &str, shows: &str) -> Vec<u8> {
    let p = pat(&format!("{C}0 0 10 10 re f {M}10 10 10 10 re f"));
    pdf(
        &format!(
            "/Pattern cs /P scn 0 0 0 1 K 3 w BT {tr} Tr /F1 60 Tf -20 Tc 10 20 Td {shows} ET"
        ),
        "/Pattern << /P 4 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont \
         /Helvetica >> >>",
        &[p.object()],
        (200, 100),
    )
}

/// `Tr` 2, 6 with a tiling pattern fill are per glyph (ISO 32000-2 §9.3.6: a glyph is filled and
/// stroked separately): a string in one `Tj` = the same glyphs as shows one by one. The gs mode is
/// a fill of the string, then its stroke (gs): on the overlap it differs, and it equals gs byte for
/// byte.
#[test]
fn text_fill_stroke_per_glyph() {
    let gs = common::gs_ready(TITLE).then(common::cache);
    let dir = common::Temp::new("s149-per-glyph");
    for tr in ["2", "6"] {
        let one = overlap_pdf(tr, "(AAA) Tj");
        let each = overlap_pdf(tr, "(A) Tj (A) Tj (A) Tj");
        let (line, _) = own(&one, 300, false, false);
        let (glyphs, _) = own(&each, 300, false, false);
        assert_eq!(
            common::plates_hash(&line),
            common::plates_hash(&glyphs),
            "Tr {tr}: the line = glyphs one at a time"
        );
        let (mode, _) = own(&one, 300, true, false);
        assert_ne!(
            common::plates_hash(&mode),
            common::plates_hash(&line),
            "Tr {tr}: gs mode: the line, then the stroke"
        );
        if let Some(cache) = &gs {
            let input = common::input(&dir.0, &format!("tr{tr}"), &one);
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 300);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (reference, _) =
                gsref::reference_full(cache, &input, 1, &recipe).expect("gs reference");
            assert_eq!(
                common::plates_hash(&mode),
                common::plates_hash(&reference),
                "Tr {tr}: gs mode = gs"
            );
        }
    }
}

// ---------------------------------------------------------------- joints

/// Which of the first 100 pixels of an axis an image leaves unpainted, by the file: the lattice
/// starts at the pixel `start` and goes by `step`, the cell is [0, `width`) from there and the image
/// [`near`, `far`). A tile is drawn at whole pixels: at ⌊k·step⌋, or with `period` at k·period; the
/// centre of the first pixel past the drawn cell has its true place in the cell at k·step
/// (ISO 32000-2, 10.7.4: the pixels whose centres lie inside).
struct Lattice {
    start: f64,
    step: f64,
    period: Option<f64>,
    width: f64,
    near: f64,
    far: f64,
}

impl Lattice {
    fn bare(&self) -> Vec<usize> {
        let drawn = |k: i32| match self.period {
            Some(p) => self.start + f64::from(k) * p,
            None => self.start + (f64::from(k) * self.step).floor(),
        };
        (0..100)
            .filter(|&pixel| {
                // The tile a pixel belongs to is the last one that starts at it or before it.
                let k = (-120..=120)
                    .filter(|&k| drawn(k) <= pixel as f64)
                    .max_by(|&a, &b| drawn(a).total_cmp(&drawn(b)))
                    .expect("a tile");
                let place = pixel as f64 + 0.5 - drawn(k);
                let held = |u: f64| self.near <= u && u < self.far;
                let true_place = match self.period {
                    Some(p) => place * self.step.abs() / p,
                    None => place - (f64::from(k) * self.step - (drawn(k) - self.start)),
                };
                let first_past = place >= self.width && place - 1.0 < self.width;
                !(held(place) || first_past && true_place < self.width && held(true_place))
            })
            .collect()
    }
}

/// The unpainted columns (from the left) and rows (from the top) of a page of 100 × 100 px filled
/// with the pattern; the painted pixels must be all the others.
fn bare_of(name: &str, p: &Pat, extra: &[Vec<u8>]) -> (Vec<usize>, Vec<usize>) {
    let page = pdf(
        "/Pattern cs /P scn 0 0 100 100 re f",
        "/Pattern << /P 4 0 R >>",
        &[&[p.object()], extra].concat(),
        (100, 100),
    );
    let (r, _) = own_with(&page, false, ifpdf_render::Rollback::default());
    let painted = |x: usize, y: usize| cyan_at(&r, x as u32, 99 - y as u32) != 0;
    let columns: Vec<usize> = (0..100)
        .filter(|&x| !(0..100).any(|y| painted(x, y)))
        .collect();
    let rows: Vec<usize> = (0..100)
        .filter(|&y| !(0..100).any(|x| painted(x, y)))
        .collect();
    for y in 0..100 {
        for x in 0..100 {
            assert_eq!(
                painted(x, y),
                !columns.contains(&x) && !rows.contains(&y),
                "{name}: ({x}, {y})"
            );
        }
    }
    (columns, rows)
}

fn cyan_image(side: usize, keys: &str) -> Vec<u8> {
    let samples: Vec<u8> = (0..side * side)
        .flat_map(|at| [255 - 5 * at as u8, 0, 0, 0])
        .collect();
    common::stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent 8 \
             /ColorSpace /DeviceCMYK {keys}"
        ),
        &samples,
    )
}

/// An image or a stencil mask in a cell whose step is not whole paints the pixel that the tile
/// lost by being drawn at whole pixels, where its centre lies in the image at the true place of
/// the tile, and no gap of the file.
#[test]
fn cell_images_have_no_joints() {
    const IM: &str = "/XObject << /Im 5 0 R >>";
    const SIGN: &str = "/XObject << /Im 5 0 R >> /ExtGState << /G << /ca 0.5 >> >>";
    let cell = |cm: &str, width: f64, step: &str, res: &str| {
        pat(&format!("{C}q {cm} cm /Im Do Q"))
            .tt(2)
            .bbox(&format!("0 0 {width} {width}"))
            .step(step, step)
            .res(res)
    };
    // In y the file runs up and the device down: the cell at the foot of the page starts at the
    // whole pixel nearest to 100 − `width`, the step is negative.
    let axes = |width: f64, step: f64, x: [f64; 2], y: [f64; 2]| {
        let lattice = |start, step, [near, far]: [f64; 2]| Lattice {
            start,
            step,
            period: None,
            width,
            near,
            far,
        };
        let down = [width - y[1], width - y[0]];
        (
            lattice(0.0, step, x).bare(),
            lattice((100.0 - width).round(), -step, down).bare(),
        )
    };
    let none = (Vec::new(), Vec::new());
    let one = || cyan_image(1, "");

    // (a) As wide as the cell.
    let full = "10.3 0 0 10.3 0 0";
    let expected = axes(10.3, 10.3, [0.0, 10.3], [0.0, 10.3]);
    assert_eq!(expected, none, "(a) by the rule");
    let mask = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
        &[0],
    );
    let masked = cyan_image(1, "/Mask 6 0 R");
    for (name, res, objects) in [
        ("(a) opaque", IM, vec![one()]),
        ("(a) with a sign", SIGN, vec![one()]),
        ("(a) stencil mask", IM, vec![mask.clone()]),
        ("(a) with a `/Mask`", IM, vec![masked, mask]),
    ] {
        assert_eq!(
            bare_of(name, &cell(full, 10.3, "10.3", res), &objects),
            none,
            "{name}"
        );
    }

    // (d) A gap of the file, the same in every tile.
    let expected = axes(9.3, 10.0, [0.0, 9.3], [0.0, 9.3]);
    let ninth: Vec<usize> = (0..100).filter(|x| x % 10 == 9).collect();
    assert_eq!(expected.0, ninth);
    let got = bare_of("(d)", &cell("9.3 0 0 9.3 0 0", 9.3, "10", IM), &[one()]);
    assert_eq!(got, expected, "(d)");

    // (b) From 2 px after the near edge, (c) to 2 px before the far one, on the device.
    for (name, cm, x, y) in [
        ("(b)", "8.3 0 0 8.3 2 0", [2.0, 10.3], [0.0, 8.3]),
        ("(c)", "8.3 0 0 8.3 0 2", [0.0, 8.3], [2.0, 10.3]),
    ] {
        let expected = axes(10.3, 10.3, x, y);
        assert!(expected.0.len() >= 20, "{name}: {expected:?}");
        let got = bare_of(name, &cell(cm, 10.3, "10.3", IM), &[one()]);
        assert_eq!(got, expected, "{name}");
    }

    // (e) The step rounded to a whole period: 10.5 px to 11.
    let lattice = |start, step: f64, period, far| Lattice {
        start,
        step,
        period: Some(period),
        width: 10.5,
        near: 0.0,
        far,
    };
    let expected = (
        lattice(0.0, 10.5, 11.0, 10.5).bare(),
        lattice(90.0, -30.0, 30.0, 10.5).bare(),
    );
    assert_eq!(expected.0, Vec::<usize>::new());
    let p = cell("10.5 0 0 10.5 0 0", 10.5, "10.5", IM)
        .tt(1)
        .step("10.5", "30");
    assert_eq!(bare_of("(e)", &p, &[one()]), expected, "(e)");

    // (f) The `/Interpolate` filter keeps its rectangle: as the gs mode draws it.
    let smooth = cyan_image(5, "/Interpolate true");
    let p = cell(full, 10.3, "10.3", IM);
    assert_eq!(
        bare_of("(f)", &p, std::slice::from_ref(&smooth)),
        none,
        "(f)"
    );
    let page = pdf(
        "/Pattern cs /P scn 0 0 100 100 re f",
        "/Pattern << /P 4 0 R >>",
        &[p.object(), smooth],
        (100, 100),
    );
    let [own, gs] = [false, true].map(|gs_mode| {
        let (r, records) = own_with(&page, gs_mode, ifpdf_render::Rollback::default());
        assert!(records.is_empty(), "(f): {records:?}");
        common::plates_hash(&r)
    });
    assert_eq!(own, gs, "(f): the raster of the filter");

    // (g) A strip that holds no centre in the tile as it is drawn, beside a fill; as an inline
    // image under the compositor too, where neither the resources nor a mark tell the sample of it.
    const INLINE: &str = "BI /W 1 /H 1 /BPC 8 /CS /CMYK /F /AHx ID FF000000> EI";
    const CA: &str = "/ExtGState << /G << /ca 0.5 >> >>";
    for (name, image, res) in [
        ("(g) opaque", "/Im Do", IM),
        ("(g) inline", INLINE, ""),
        ("(g) inline, with a sign", INLINE, CA),
    ] {
        let p = pat(&format!(
            "{C}0 0 9.6 10.3 re f q 0.7 0 0 10.3 9.6 0 cm {image} Q"
        ))
        .tt(2)
        .bbox("0 0 10.3 10.3")
        .step("10.3", "10.3")
        .res(res);
        assert_eq!(bare_of(name, &p, &[one()]), none, "{name}");
    }

    // (h) The image sticks out of `/BBox` by less than a pixel: the gaps of the file stay.
    let expected = axes(9.25, 10.3, [0.0, 9.45], [0.0, 9.45]);
    assert_eq!(expected.0, [9, 40, 50, 71, 81]);
    let got = bare_of(
        "(h)",
        &cell("9.45 0 0 9.45 0 0", 9.25, "10.3", IM),
        &[one()],
    );
    assert_eq!(got, expected, "(h)");
}

/// A stencil mask of one sample at 6.7 to 9.3 in a Type 3 glyph paints its centres and does not
/// grow, in both modes, also where the glyph lies in a cell that names transparency, holds such a
/// cell, or is shown under a soft mask of the state that another object used before: as gs does.
///
#[test]
fn stencil_in_a_glyph_grows_nowhere() {
    const IM: &str = "/XObject << /Im 4 0 R >>";
    const SIGN: &str = "/ExtGState << /G << /ca 0.5 >> >>";
    const DRAW: &str = "q 2.6 0 0 2.6 6.7 6.7 cm /Im Do Q";
    const SHOW: &str = "BT /T 100 Tf (a) Tj ET";
    const FILL: &str = "/Pattern cs /P scn 0 0 100 100 re f";
    let stencil = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
        &[0],
    );
    let glyph = |content: &str| common::stream("", format!("100 0 d0 {content}").as_bytes());
    let font = |res: &str| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [0.01 0 0 0.01 0 0] \
             /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
             /FirstChar 97 /LastChar 97 /Widths [100] /Resources << {IM} {res} >> >>"
        )
        .into_bytes()
    };
    let cell = |content: &str, res: &str| {
        pat(&format!("{C}{content}"))
            .bbox("0 0 100 100")
            .step("100", "100")
            .res(&format!("{res} {SIGN}"))
            .object()
    };
    let white = common::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"1 g 0 0 100 100 re f",
    );
    let (t, p) = ("/Font << /T 6 0 R >>", "/Pattern << /P 7 0 R >>");
    let mask = "/ExtGState << /M << /SMask << /S /Luminosity /G 7 0 R >> >> >>";
    let under = format!("{C}/M gs 50 50 1 1 re f {SHOW}");
    for (name, content, res, objects) in [
        (
            "a glyph in a cell",
            FILL,
            p.to_string(),
            [stencil.clone(), glyph(DRAW), font(""), cell(SHOW, t)],
        ),
        (
            "a cell in a glyph",
            SHOW,
            t.to_string(),
            [stencil.clone(), glyph(FILL), font(p), cell(DRAW, IM)],
        ),
        (
            "a glyph under a used mask",
            &under,
            format!("{t} {mask}"),
            [stencil.clone(), glyph(DRAW), font(""), white],
        ),
    ] {
        let page = pdf(content, &res, &objects, (100, 100));
        for gs_mode in [false, true] {
            let (r, records) = own_with(&page, gs_mode, ifpdf_render::Rollback::default());
            let painted: Vec<(u32, u32)> = (0..20)
                .flat_map(|y| (0..20).map(move |x| (x, y)))
                .filter(|&(x, y)| cyan_at(&r, x, y) != 0)
                .collect();
            assert_eq!(
                painted,
                [(7, 7), (8, 7), (7, 8), (8, 8)],
                "{name}, gs mode {gs_mode}"
            );
            assert!(records.is_empty(), "{name}: {records:?}");
        }
    }
}

// ---------------------------------------------------------------- acceleration (rule 7)

/// The own render with the rollback `rollback`: the plate hash (8 or 16 bits), `Spent::tiles`, the
/// outcome.
fn raster_run(
    pdf: &[u8],
    ppi: u32,
    sixteen: bool,
    rollback: ifpdf_render::Rollback,
) -> Result<(String, u64, u64), String> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(ppi);
    options.profiles = common::Set::Gsref.render();
    options.rollback = rollback;
    if sixteen {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    let r = ifpdf_render::render(&doc, &page, &options).map_err(|e| e.to_string())?;
    let plates = if sixteen {
        common::to_gsref_psd(&r.plates)
    } else {
        common::to_gsref(&r.plates)
    };
    let spent = &r.spent;
    let hash = common::plates_hash(&plates);
    Ok((hash, spent.tiles, spent.stroke_gs_differs))
}

/// Scenes of the sample (Zh2): a key tile outside the page (`/Matrix` shift −10⁴), a cell larger
/// than the page, an area at the page edge, narrow sheets 10 × 5000 pt and 5000 × 10 pt at 1200 ppi
/// (up to 83 333 px along the axis, |X| ≥ 2¹⁶ px).
fn sample_scenes() -> Vec<(String, Vec<u8>, u32)> {
    let cell = format!("{C}0 0 6 6 re f {M}6 6 4 4 re f");
    let p = pat(&cell).bbox("0 0 10.3 10.3").step("10.3", "10.3");
    let far = p.clone().matrix("1 0 0 1 -10000 -10000");
    let big = pat(&format!("{C}0 0 150 80 re f {M}150 80 150 80 re f"))
        .bbox("0 0 300 160")
        .step("300", "160")
        .matrix("1 0 0 1 -150 -80");
    let page = |p: &Pat, area: &str, size: (u32, u32)| {
        pdf(
            &format!("/Pattern cs /P scn {area}"),
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            size,
        )
    };
    let tt2 = p.clone().tt(2);
    let over = pat(&format!("{C}0 0 10 14 re f /O gs {M}4 3 10 8 re f"))
        .tt(2)
        .bbox("0 0 14 14")
        .step("10", "10")
        .res("/ExtGState << /O << /op true /OPM 1 >> >>");
    let turned = |p: &Pat| p.clone().matrix(TURN30);
    let half = "/ExtGState << /S << /ca 0.5 >> >>";
    let alpha = pat(&format!("/S gs {cell}"))
        .tt(2)
        .bbox("0 0 10.3 10.3")
        .step("10.3", "10.3")
        .res(half);
    let composed = |p: &Pat, state: &str| {
        pdf(
            &format!("{state} /Pattern cs /P scn 0 0 200 100 re f"),
            &format!("/Pattern << /P 4 0 R >> {half}"),
            &[p.object()],
            (200, 100),
        )
    };
    let mut scenes: Vec<(String, Vec<u8>, u32)> = vec![
        (
            "far".into(),
            page(&far, "0 0 200 100 re f", (200, 100)),
            300,
        ),
        (
            "big".into(),
            page(&big, "0 0 200 100 re f", (200, 100)),
            150,
        ),
        (
            "edge".into(),
            page(&tt2, "-5 -5 60 210 re f", (200, 100)),
            300,
        ),
        (
            "tall".into(),
            page(&p, "0 0 10 5000 re f", (10, 5000)),
            1200,
        ),
        (
            "wide".into(),
            page(&tt2, "0 0 5000 10 re f", (5000, 10)),
            1200,
        ),
        // Tiles one over another, and in the cell a mark that leaves planes of the one under it.
        (
            "over".into(),
            page(&over, "0 0 200 100 re f", (200, 100)),
            300,
        ),
        // On a turned lattice: both rules of the steps, tiles one over another, a clip that
        // is no rectangle.
        (
            "turned_tt1".into(),
            page(&turned(&p), "0 0 200 100 re f", (200, 100)),
            300,
        ),
        (
            "turned_tt2".into(),
            page(&turned(&tt2), "0 0 200 100 re f", (200, 100)),
            300,
        ),
        (
            "turned_over".into(),
            page(&turned(&over), "0 0 200 100 re f", (200, 100)),
            300,
        ),
        (
            "turned_clip".into(),
            page(&turned(&tt2), "10 10 m 190 40 l 60 95 l h f", (200, 100)),
            300,
        ),
    ];
    // Under the compositor: `ca` on the painting, `ca` in the cell (an axial cell of TT 2 is then
    // cut by the lattice cell), overprint in the cell.
    for (name, p, state) in [
        ("ca", &tt2, "/S gs"),
        ("cell_ca", &alpha, ""),
        ("op", &over, "/S gs"),
    ] {
        scenes.push((format!("axial_{name}"), composed(p, state), 300));
        scenes.push((format!("turned_{name}"), composed(&turned(p), state), 300));
    }
    // Cells that do not repeat: the first tile leaves out the object under `CompatibleOverprint`,
    // for only the next one turns overprint on; a group of fill and stroke.
    let late = pat(&format!("q /B gs {C}0 0 6 6 re f Q /O gs {M}4 4 6 6 re f"))
        .tt(2)
        .bbox("0 0 10 10")
        .step("10", "10")
        .res("/ExtGState << /B << /BM /CompatibleOverprint /ca 0.5 >> /O << /op true /OPM 1 >> >>");
    let both = pat(&format!("/S gs {C}0 1 0 0 K 1 w 2 2 6 6 re B"))
        .tt(2)
        .bbox("0 0 10 10")
        .step("10", "10")
        .res("/ExtGState << /S << /ca 0.5 /CA 0.5 >> >>");
    scenes.push(("late_op".into(), composed(&late, "/S gs"), 144));
    scenes.push(("fill_stroke".into(), composed(&both, ""), 72));
    for (name, page) in adjusted_cells() {
        scenes.push((name.into(), page, 72));
    }
    scenes
}

/// Cells of 10 × 10 with `/SA true`: a line of `1 w` on their right and on their bottom side; one
/// of `2 w` inside. The area ends inside a cell. A cell of 10 pixels is drawn 1/256 of a pixel
/// smaller, so `1 w` is under a pixel in it: the same two with `1.2 w`, past the side of the cell
/// and past the end of the area by less than half of it.
fn adjusted_cells() -> [(&'static str, Vec<u8>); 4] {
    [
        ("adjusted_sides", "1 w 10 0 m 10 10 l S 0 0 m 10 0 l S"),
        ("adjusted_inside", "2 w 5 0 m 5 10 l S"),
        (
            "adjusted_past",
            "1.2 w 10.3 0 m 10.3 10 l S 0 -0.3 m 10 -0.3 l S",
        ),
        ("adjusted_cut", "1.2 w 5.3 0 m 5.3 10 l S"),
    ]
    .map(|(name, lines)| {
        let cell = pat(&format!("/Sa gs 1 0 0 0 K {lines}"))
            .bbox("0 0 10 10")
            .step("10", "10")
            .res("/ExtGState << /Sa << /SA true >> >>");
        let page = pdf(
            "/Pattern cs /P scn 0 0 195 95 re f",
            "/Pattern << /P 4 0 R >>",
            &[cell.object()],
            (200, 100),
        );
        (name, page)
    })
}

/// A line on a side of its cell is in every copy, on the pixel inside, and `2 w` is two pixels (ISO
/// 32000-2 10.7.5); `raster_equals_per_tile` holds the same scenes tile by tile.
#[test]
fn adjusted_lines_of_a_cell() {
    let [sides, inside, past, cut] = adjusted_cells().map(|(_, page)| {
        let (r, _) = own_with(&page, false, ifpdf_render::Rollback::default());
        let columns = |y: u32| (0..200).filter(|&x| cyan_at(&r, x, y) != 0).collect();
        let rows = |x: u32| (0..100).filter(|&y| cyan_at(&r, x, y) != 0).collect();
        let found: [Vec<u32>; 2] = [columns(52), rows(52)];
        found
    });
    let every = |first: u32, end: u32| (first..end).step_by(10).collect::<Vec<u32>>();
    // `cyan_at` counts rows from the bottom: the first pixel of each cell is the one inside.
    assert_eq!(sides, [every(9, 195), every(0, 95)]);
    assert_eq!(past, sides);
    // One raster serves all copies: the area cuts the last line, and does not move it.
    assert_eq!(cut[0], every(5, 195));
    // The area ends at 195, in the middle of the last line.
    let pairs = every(4, 195).into_iter().flat_map(|x| [x, x + 1]);
    assert_eq!(inside[0], pairs.filter(|&x| x < 195).collect::<Vec<_>>());
}

/// The box of a cell's clip is found past the cache of clips, so the nodes walked for it are work
/// of the page: 200 strokes, each under a clip of its own, over 0 or 500 clips by a space, which
/// clip nothing.
#[test]
fn clips_of_a_cell_walked_are_work() {
    let work = |clips: usize| {
        let cell = pat(&format!(
            "/Sa gs 2 w {}{}",
            "BT /F 5 Tf 7 Tr ( ) Tj ET ".repeat(clips),
            "q 0 0 10 10 re W n 5 0 m 5 10 l S Q ".repeat(200)
        ))
        .bbox("0 0 10 10")
        .step("10", "10")
        .res(
            "/ExtGState << /Sa << /SA true >> >> \
             /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        );
        let page = pdf(
            "/Pattern cs /P scn 0 0 10 10 re f",
            "/Pattern << /P 4 0 R >>",
            &[cell.object()],
            (200, 100),
        );
        let doc = common::open(&page);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let (r, spent, _) = ifpdf_render::render_measured(&doc, &page, &options());
        r.expect("drawn");
        spent.work
    };
    let (none, many) = (work(0), work(500));
    assert!(many - none >= 200 * 500, "{none} {many}");
}

/// Acceleration by the sample raster (rule 7): the plates are byte for byte equal to the tiles one
/// by one (rollback `tiling_raster_off`) on all the A3 scenes and the sample scenes, 8 and 16 bits;
/// the acceleration applies to at least some of the scenes (`Spent::tiles` is lower with it). A
/// cell tried and not repeated counts its strokes for `pdf.by_standard` as the tiles alone do.
#[test]
fn raster_equals_per_tile() {
    let mut scenes: Vec<(String, Vec<u8>, u32)> =
        all().into_iter().map(|c| (c.name, c.pdf, c.ppi)).collect();
    scenes.extend(sample_scenes());
    let off = ifpdf_render::Rollback::from_stand("tiling_raster_off").expect("rollback");
    let mut accelerated = Vec::new();
    for (name, pdf, ppi) in &scenes {
        for sixteen in [false, true] {
            let fast = raster_run(pdf, *ppi, sixteen, ifpdf_render::Rollback::default());
            let slow = raster_run(pdf, *ppi, sixteen, off);
            match (fast, slow) {
                (Ok((a, ta, sa)), Ok((b, tb, sb))) => {
                    assert_eq!(a, b, "{name} {sixteen}: acceleration ≠ tiles one at a time");
                    if ta < tb {
                        accelerated.push(name.clone());
                    } else {
                        assert_eq!(sa, sb, "{name} {sixteen}: strokes counted");
                    }
                }
                (fast, slow) => {
                    assert_eq!(
                        fast.map(|f| f.0),
                        slow.map(|s| s.0),
                        "{name} {sixteen}: result"
                    );
                }
            }
        }
    }
    accelerated.dedup();
    eprintln!(
        "acceleration: {} scenes: {accelerated:?}",
        accelerated.len()
    );
    for name in [
        "far",
        "big",
        "edge",
        "tall",
        "wide",
        "over",
        "turned_tt1",
        "turned_tt2",
        "turned_over",
        "turned_clip",
        "axial_ca",
        "turned_ca",
        "axial_cell_ca",
        "turned_cell_ca",
        "axial_op",
        "turned_op",
    ] {
        assert!(
            accelerated.iter().any(|a| a == name),
            "{name}: without acceleration"
        );
    }
}

/// Bomb B5 (M2): a cell of 0.01 pt with step 0.01 pt on A4 at 600 ppi, TT 1 and TT 2: by the
/// acceleration in ≤ 5 s (one execution of the cell); the rollback `tiling_raster_off` gives more
/// than 2²⁴ tiles: `render.limit` (`tiles`). Release: `cargo test --release -p ifpdf-render --test
/// tiling -- --ignored bomb_fine`.
#[test]
#[ignore]
fn bomb_fine_raster() {
    for tt in [1, 2] {
        let p = pat(&format!("{C}0 0 0.005 0.005 re f"))
            .tt(tt)
            .bbox("0 0 0.01 0.01")
            .step("0.01", "0.01");
        let pdf = pdf(
            "/Pattern cs /P scn 0 0 595 842 re f",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (595, 842),
        );
        let (fast, took) = b5(&format!("TT {tt}, 0,01 pt"), &pdf, 600, |_| {});
        let tiles = fast.expect("acceleration").tiles;
        assert_eq!(tiles, 1, "TT {tt}: one execution of the cell");
        assert!(took <= 5.0, "TT {tt}: {took}");
        let off = ifpdf_render::Rollback::from_stand("tiling_raster_off").expect("rollback");
        let slow = raster_run(&pdf, 600, false, off);
        assert!(
            slow.as_ref()
                .is_err_and(|e| e.starts_with("render.limit: tiles")),
            "TT {tt}: rollback: {slow:?}"
        );
    }
}

// ---------------------------------------------------------------- tile limit, acceleration work

/// The own render with the parameters changed by `tune`: the 8-bit plate hash, `Spent::tiles`; a
/// failure is returned as it is.
fn tuned(
    pdf: &[u8],
    ppi: u32,
    tune: impl Fn(&mut ifpdf_render::Options),
) -> Result<(String, u64), ifpdf_render::Error> {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(ppi);
    options.profiles = common::Set::Gsref.render();
    tune(&mut options);
    let r = ifpdf_render::render(&doc, &page, &options)?;
    Ok((
        common::plates_hash(&common::to_gsref(&r.plates)),
        r.spent.tiles,
    ))
}

/// A failure is the render limit `what` (`render.limit`).
fn is_limit(r: &Result<(String, u64), ifpdf_render::Error>, what: &str) -> bool {
    matches!(r, Err(e @ ifpdf_render::Error::Limit { what: w, .. }) if e.code() == "render.limit" && *w == what)
}

/// The tile limit of a page is `render.limit` (`tiles`), like the other render limits: tiles one by
/// one without the compositor, in the group of rule 2 and after a sample whose work did not fit in
/// `Limits::work`. With the default limit the same pages are drawn.
///
#[test]
fn tiles_limit_is_render_limit() {
    let p = pat(&format!("{C}0 0 1 1 re f"))
        .bbox("0 0 2 2")
        .step("2", "2");
    let plain = fill(&p);
    let composed = pdf(
        "/S gs /Pattern cs /P scn 0 0 200 100 re f",
        "/Pattern << /P 4 0 R >> /ExtGState << /S << /ca 0.5 >> >>",
        &[p.object()],
        (200, 100),
    );
    let raster_off = |o: &mut ifpdf_render::Options| o.rollback.tiling_raster_off = true;
    let low = |o: &mut ifpdf_render::Options| o.limits.tiles = 100;
    let low_work = |o: &mut ifpdf_render::Options| {
        o.limits.tiles = 100;
        o.limits.work = 1000;
    };
    type Tune<'a> = &'a dyn Fn(&mut ifpdf_render::Options);
    let cases: [(&str, &[u8], Tune<'_>); 3] = [
        ("по одной", &plain, &|o| {
            raster_off(o);
            low(o);
        }),
        ("в группе", &composed, &|o| {
            raster_off(o);
            low(o);
        }),
        ("sample over the work", &plain, &low_work),
    ];
    for (name, pdf, tune) in cases {
        let refused = tuned(pdf, 72, tune);
        assert!(is_limit(&refused, "tiles"), "{name}: {refused:?}");
        assert!(tuned(pdf, 72, |_| {}).is_ok(), "{name}: by default");
    }
}

/// The render of `pdf` at 72 ppi under `Limits::memory` of `memory` and `tiles` tiles.
fn within(pdf: &[u8], memory: u64, tiles: u64, raster_off: bool) -> Fate {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(72);
    options.profiles = common::Set::Gsref.render();
    options.limits.memory = memory;
    options.limits.tiles = tiles;
    options.rollback.tiling_raster_off = raster_off;
    let r = ifpdf_render::render(&doc, &page, &options)?;
    let plates = common::plates_hash(&common::to_gsref(&r.plates));
    Ok((plates, r.spent))
}

type Fate = Result<(String, ifpdf_render::Spent), ifpdf_render::Error>;

/// The marks of a cell are in the memory and give way to what needs it: `p`, whose mark takes at
/// most `mark` bytes, at eight limits from `slack` bytes over the peak of its tiles one by one up
/// to that of the repeat. Each page is the one of the tiles, within its limit and one mark: from
/// one tile at the top, below it from all of them and the first run.
fn gives_way(name: &str, p: &Pat, mark: u64, slack: u64) {
    let pdf = fill(p);
    let most = ifpdf_render::Options::new(72).limits.memory;
    let (plates, tiles) = within(&pdf, most, 1 << 20, true).expect("tile by tile");
    let (repeated, sample) = within(&pdf, most, 1 << 20, false).expect("repeated");
    assert_eq!((repeated, sample.tiles), (plates.clone(), 1), "{name}");
    let low = tiles.memory + slack;
    assert!(low < sample.memory, "{name}: {low} of {}", sample.memory);
    let limits = (0..8).map(|k| low + (sample.memory - low) * k / 7);
    let limits: Vec<u64> = limits.collect();
    let mut gave = 0;
    for &memory in &limits {
        let (got, spent) = within(&pdf, memory, 1 << 20, false).expect(name);
        assert_eq!(got, plates, "{name}: {memory}");
        assert!(
            spent.memory <= memory + mark,
            "{name}: {} of {memory}",
            spent.memory
        );
        assert!(
            [1, tiles.tiles + 1].contains(&spent.tiles),
            "{name}: {memory}"
        );
        gave += usize::from(spent.tiles > 1);
    }
    assert!((1..8).contains(&gave), "{name}: {gave} of 8 gave way");
    // No tiles for the way back: what fell short is the memory.
    match within(&pdf, low, 1, false) {
        Err(ifpdf_render::Error::Limit { what, need, limit }) => {
            assert_eq!((what, limit), ("memory", low), "{name}");
            assert!(need > limit, "{name}: {need}");
        }
        other => panic!("{name}: {other:?}"),
    }
}

/// [`gives_way`] of fills, whose paints meet the refusal, and of text, whose glyphs come from the
/// cache and ask for no memory; both meet that of the sample. The two lattices are two callers.
#[test]
fn marks_of_a_cell_give_way_to_the_memory() {
    let mut fills = String::new();
    for i in 0..300 {
        let (x, y) = (i % 20, i / 20);
        fills += &format!("0.{:03} 0 0 0 k ", i + 100);
        // A comb: many spans, so that the record outgrows what its fill needs.
        for tooth in 0..10 {
            fills += &format!("{} {y} 2 80 re ", x + 3 * tooth);
        }
        fills += "f ";
    }
    let tall = |cell: &str| pat(cell).bbox("0 0 50 100").step("50", "100");
    gives_way("fills, axial", &tall(&fills), 32 << 10, 64 << 10);
    // The bytes of 3,000 marks of a pixel by two paths: beside a last fill that needs more than the
    // sample, and with the sample, whose tables and list add less than 48 bytes a mark, an ink more.
    let memory = |cell: &str| {
        let pdf = fill(&tall(cell));
        [true, false].map(|off| {
            let (_, spent) = within(&pdf, 1 << 32, 1 << 20, off).expect("drawn");
            spent.memory
        })
    };
    let dots = "0 0 0 1 k 1 1 1 1 re f ".repeat(3_000);
    let last = "9 30 l 30 9 l 9 9 l ".repeat(4_000);
    let [alone, beside] = memory(&format!("{dots}9 9 m {last}f "));
    let [tiles, sample] = memory(&dots);
    let (marks, most) = (beside - alone, 48 * 3_000);
    assert!(sample <= tiles + marks + most, "{sample}: {tiles}, {marks}");
    // Off the whole points: an edge that meets corners of pixels is rounded by the place of its
    // tile, so the repeat and the tiles may differ there in a pixel.
    let turned = tall(&format!("1 0 0 1 0.37 0.23 cm {fills}")).matrix("0.8 0.6 -0.6 0.8 0 0");
    gives_way("fills, turned", &turned, 32 << 10, 64 << 10);
    let mut text = String::from("0 0 0 1 k BT /F 8 Tf 1 1 Td ");
    for i in 0..400 {
        text += &format!(
            "0.{:03} 0 0 0 k (HAMBURGEFONS) Tj {} {} Td ",
            i + 100,
            i % 3 - 1,
            i % 2
        );
    }
    let text = pat(&(text + "ET"))
        .bbox("0 0 50 100")
        .step("50", "100")
        .res("/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>");
    gives_way("text, axial", &text, 32 << 10, 64 << 10);
}

/// A window and its page have other rests of `Limits::memory`, and the limit is not in the key of a
/// prepared page: where one repeats the cell and the other draws its tiles, a window served from
/// the page is the one rendered afresh.
#[test]
fn a_window_near_the_memory_limit_is_served_as_rendered() {
    let mut cell = String::new();
    for i in 0..300 {
        cell += &format!("0.{:03} 0 0 0 k {} {} 9 9 re f ", i + 100, i % 40, i % 90);
    }
    let pdf = fill(&pat(&cell).bbox("0 0 50 100").step("50", "100"));
    let doc = std::sync::Arc::new(common::open(&pdf));
    let page = doc.page(1).expect("page").expect("the page can be read");
    let run = |memory: Option<u64>, window: bool, kept: Option<&ifpdf_render::KeptDocument>| {
        let mut options = ifpdf_render::Options::new(72);
        options.profiles = common::Set::Gsref.render();
        options.limits.memory = memory.unwrap_or(options.limits.memory);
        options.kept = kept.cloned();
        options.window = window.then_some(ifpdf_render::Window {
            x: 10,
            y: 20,
            width: 30,
            height: 9,
        });
        ifpdf_render::render(&doc, &page, &options)
    };
    let peak = |window| run(None, window, None).expect("drawn").spent.memory;
    let (window, whole) = (peak(true), peak(false));
    assert!(window < whole, "{window} of {whole}");
    let limit = (window + whole) / 2;
    let tiles = |window| run(Some(limit), window, None).expect("drawn").spent.tiles;
    assert!(tiles(true) < tiles(false), "the window alone repeats");
    for (first, then) in [(false, true), (true, false)] {
        let kept = ifpdf_render::KeptDocument::new(std::sync::Arc::clone(&doc), u64::MAX);
        run(Some(limit), first, Some(&kept)).expect("drawn");
        let served = run(Some(limit), then, Some(&kept));
        let fresh = run(Some(limit), then, None);
        assert_eq!(format!("{served:?}"), format!("{fresh:?}"));
    }
}

/// The bytes of a cell's sample are counted while it is built: 200 marks of one plane make 200
/// paints, and each of 100 over them on another plane 200 more, of which the spans name the last.
/// `Limits::memory` at half of what the whole build needs ends the build before it is over, on an
/// axial and on a turned lattice, and the tiles go one by one.
#[test]
fn sample_build_is_within_the_memory() {
    let mut cell = String::from("/O gs ");
    for i in 0..200 {
        cell += &format!("0.{:03} 0 0 0 k {i} 0 {} 4 re f ", i + 1, 200 - i);
    }
    for i in 0..100 {
        let ink = ["0 0.5 0 0 k", "0 0 0.5 0 k"][i % 2];
        cell += &format!("{ink} 0 0 200 4 re f ");
    }
    let p = pat(&cell)
        .bbox("0 0 200 4")
        .step("200", "4")
        .res("/ExtGState << /O << /op true /OPM 1 >> >>");
    for (name, p) in [
        ("axial", p.clone()),
        ("turned", p.matrix("0.8 0.6 -0.6 0.8 0 0")),
    ] {
        gives_way(name, &p, 1 << 10, 64 << 10);
    }
}

/// The rows of the bands of a periodic fill: 27 bytes a column of the region for every thread. On
/// a page of 240,000 columns the charge holds those of 18 threads but for the 64 MiB that go
/// uncharged, and is the same for a run on one thread and on four.
#[test]
fn wide_rows_are_in_the_memory() {
    let p = pat(&format!("{C}0 0 3 6 re f"))
        .bbox("0 0 6 6")
        .step("6", "6");
    let pdf = pdf(
        "/Pattern cs /P scn 0 0 14400 1 re f",
        "/Pattern << /P 4 0 R >>",
        &[p.object()],
        (14400, 1),
    );
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let memory = [1, 4].map(|threads| {
        let mut options = ifpdf_render::Options::new(1200);
        options.profiles = common::Set::Gsref.render();
        options.threads = threads;
        let spent = ifpdf_render::render(&doc, &page, &options)
            .expect("drawn")
            .spent;
        assert_eq!(spent.tiles, 1, "from its sample");
        spent.memory
    });
    assert_eq!(memory[0], memory[1], "one thread and four");
    let rows = 18 * 27 * 240_000 - (64 << 20);
    assert!(memory[0] >= rows, "{} of {rows}", memory[0]);
}

/// A render in a separate thread: the outcome and the time; no outcome within 10 s is a panic (a
/// hang and a thread panic are red, not an endless test). The time is the least of
/// `cpu_time::ROUNDS` renders by the CPU time of the render's thread, taken in that thread: the
/// render does not spawn threads of its own (`threads` 1), and one wall-clock sample also measures
/// the load of the machine.
fn tuned_in_time(
    pdf: Vec<u8>,
    ppi: u32,
    what: &str,
) -> (Result<(String, u64), ifpdf_render::Error>, f64) {
    let pdf = std::sync::Arc::new(pdf);
    let mut last = None;
    let [took] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (tx, rx) = std::sync::mpsc::channel();
        let pdf = std::sync::Arc::clone(&pdf);
        std::thread::spawn(move || {
            let _ = tx.send(cpu_time::spent(|| tuned(&pdf, ppi, |_| {})));
        });
        let (spent, r) = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|e| panic!("{what}: no result in 10 s ({e:?})"));
        last = Some(r);
        spent
    });
    let r = last.expect("cpu_time::least takes at least one sample");
    (r, took.as_secs_f64())
}

/// A tile drawn alone counts the part of it that the page shows. A cell of 10⁴ pt on a page of
/// 100 × 100 px: at most the pixels of the page over 16, beside the fill that lays it.
#[test]
fn work_of_a_huge_cell_is_that_of_the_page() {
    let p = pat(&format!("{C}0 0 10000 10000 re f"))
        .bbox("0 0 10000 10000")
        .step("10000", "10000");
    let spent = |content: &str| {
        let page = pdf(
            content,
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (100, 100),
        );
        let doc = common::open(&page);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let r = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72));
        r.expect("drawn").spent
    };
    let tiled = spent("/Pattern cs /P scn 0 0 100 100 re f");
    // The fill of the page itself, and the one that the cell paints.
    let fills = spent(&format!("{C}0 0 100 100 re f 0 0 100 100 re f"));
    assert_eq!(tiled.tiles, 1);
    assert!(tiled.pixels >= 100 * 100, "the cell paints the page");
    let most = (100 * 100_u64).div_ceil(16) + fills.work;
    assert!(tiled.work <= most, "{} of at most {most}", tiled.work);
}

/// A cell without a mark and one with a pixel at a step of a thousandth of a pixel, 2·10¹⁰ tiles:
/// ended at once, without the compositor by the sample, under `ca 0.5` the pixel by the tile limit,
/// as tile by tile, and the empty cell with one tile counted. At a step of a pixel the empty cell
/// paints and charges no pixel, as tile by tile.
#[test]
fn fine_step_of_a_poor_cell_ends_at_once() {
    let page = |cell: &str, step: &str, state: &str| {
        let p = pat(cell).tt(2).bbox("0 0 1 1").step(step, step);
        // The name of a state alone puts the page under the compositor.
        let half = match state {
            "" => "",
            _ => "/ExtGState << /S << /ca 0.5 >> >>",
        };
        pdf(
            &format!("{M}0 0 20 20 re f {state} /Pattern cs /P scn 0 0 200 100 re f"),
            &format!("/Pattern << /P 4 0 R >> {half}"),
            &[p.object()],
            (200, 100),
        )
    };
    let pixel = format!("{C}0 0 1 1 re f");
    for (name, cell) in [("empty", ""), ("one pixel", &pixel)] {
        for (state, refused) in [("", false), ("/S gs", !cell.is_empty())] {
            let what = format!("{name} {state}");
            let (r, took) = tuned_in_time(page(cell, "0.001", state), 72, &what);
            match refused {
                true => assert!(is_limit(&r, "tiles"), "{what}: {r:?}"),
                false => assert_eq!(r.as_ref().map(|r| r.1).ok(), Some(1), "{what}: {r:?}"),
            }
            assert!(took <= 1.0, "{what}: {took} s");
        }
    }
    let empty = page("", "1", "/S gs");
    let run = |raster_off: bool| {
        let doc = common::open(&empty);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let mut options = ifpdf_render::Options::new(72);
        options.profiles = common::Set::Gsref.render();
        options.rollback.tiling_raster_off = raster_off;
        let r = ifpdf_render::render(&doc, &page, &options).expect("drawn");
        let plates = common::plates_hash(&common::to_gsref(&r.plates));
        (plates, r.spent.pixels, r.spent.tiles)
    };
    let (one, all) = (run(false), run(true));
    assert_eq!((&one.0, one.1), (&all.0, all.1), "as tile by tile");
    assert!(one.2 == 1 && all.2 >= 20_000, "{} and {}", one.2, all.2);
}

/// A huge `/Matrix` translation of an axis-aligned grid: a tile start beyond `i64` is not a hang
/// and not an overflow but `Ok` or `render.limit` within ≤ 1 s; x and y, reflection, rotation by
/// 90°, TT 1 and 2.
#[test]
fn far_matrix_is_limit() {
    const FAR: &str = "9300000000000000000.0";
    // The sixth scene: the constant-step mode (|b − s| = 0.2) with a reflection in x: the integer
    // start of the axis overflowed `i64` before the 'far away' check.
    for (tt, m, bbox, xstep) in [
        (1, format!("1 0 0 1 {FAR} 0"), "0 0 10 10", "10"),
        (1, format!("-1 0 0 -1 -{FAR} 0"), "0 0 10 10", "10"),
        (1, format!("0 1 1 0 {FAR} 0"), "0 0 10 10", "10"),
        (1, format!("1 0 0 1 0 {FAR}"), "0 0 10 10", "10"),
        (2, format!("1 0 0 1 {FAR} 0"), "0 0 10 10", "10"),
        (1, format!("-1 0 0 1 {FAR} 0"), "0 0 10.4 10", "10.6"),
    ] {
        let p = pat(&format!("{C}0 0 5 5 re f"))
            .tt(tt)
            .bbox(bbox)
            .step(xstep, "10")
            .matrix(&m);
        let what = format!("TT {tt}, BBox [{bbox}], XStep {xstep}, M [{m}]");
        let (r, took) = tuned_in_time(fill(&p), 72, &what);
        assert!(r.is_ok() || is_limit(&r, "tiles"), "{what}: {r:?}");
        assert!(took <= 1.0, "{what}: {took} s");
    }
}

/// The work of a periodic fill: pixels × planes × sample shifts along x × along y, is charged
/// before the command; beyond the remainder of `Limits::work` the tiles go one by one: the plates
/// are the same as with the rollback `tiling_raster_off` and as with the acceleration with the
/// default limit.
#[test]
fn raster_work_falls_back() {
    for tt in [1, 2] {
        // Step 1 pt, cell 40 pt: 40 sample shifts along each axis.
        let p = pat(&format!("{C}0 0 2 2 re f {M}30 30 3 3 re f"))
            .tt(tt)
            .bbox("0 0 40 40")
            .step("1", "1");
        let pdf = fill(&p);
        let fast = tuned(&pdf, 72, |_| {}).expect("acceleration");
        let slow = tuned(&pdf, 72, |o| o.rollback.tiling_raster_off = true).expect("one at a time");
        // The work limit between the work of the sample (2·10⁴ pixels × 4 planes × 40 × 40 shifts ≈
        // 1.3·10⁸ units, 8·10⁶ of work) and the work of the tiles one by one with the pixels of
        // their frames (≈ 3.4·10⁴ tiles × 1 600 ≈ 5.4·10⁷ units, 3.4·10⁶ of work).
        //
        let tight = |o: &mut ifpdf_render::Options| o.limits.work = 6_250_000;
        let back = tuned(&pdf, 72, tight).expect("return to tiles one at a time");
        assert_eq!(fast.1, 1, "TT {tt}: acceleration");
        assert!(
            back.1 > 1,
            "TT {tt}: work over the remainder: tiles one at a time"
        );
        assert_eq!(back.0, slow.0, "TT {tt}: return = tiles one at a time");
        assert_eq!(
            fast.0, slow.0,
            "TT {tt}: acceleration = tiles one at a time"
        );
    }
}

/// The acceleration bomb: step ≪ cell on A4 at 600 ppi: for TT 2 step 0.5 px with a cell of 800
/// px (1 600 tiles per pixel along each axis, 800 shifts), for TT 1 by the standard step 1 px
/// (800). Acceleration work beyond `Limits::work`, tiles one by one beyond `Limits::tiles`:
/// `render.limit` (`tiles`) in ≤ 1 s. Release: `cargo test --release -p ifpdf-render --test
/// tiling -- --ignored bomb_overlap`.
#[test]
#[ignore]
fn bomb_overlap_raster() {
    for tt in [1, 2] {
        let p = pat(&format!("{C}94 94 2 2 re f"))
            .tt(tt)
            .bbox("0 0 96 96")
            .step("0.06", "0.06");
        let pdf = pdf(
            "/Pattern cs /P scn 0 0 595 842 re f",
            "/Pattern << /P 4 0 R >>",
            &[p.object()],
            (595, 842),
        );
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
        // also measures the load of the machine. The render runs on the calling thread (`threads`
        // 1).
        let mut last = None;
        let [took] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let (spent, r) = cpu_time::spent(|| tuned(&pdf, 600, |_| {}));
            last = Some(r);
            spent
        });
        let r = last.expect("cpu_time::least takes at least one sample");
        eprintln!("TT {tt}: {:.3} s, {r:?}", took.as_secs_f64());
        assert!(is_limit(&r, "tiles"), "TT {tt}: {r:?}");
        assert!(took.as_secs_f64() <= 1.0, "TT {tt}: {took:?}");
    }
}

// ---------------------------------------------------------------- A3: pairwise plan

/// A row of the pairwise plan A3: TT, PaintType, M (axis-aligned, reflection, rotation 30°, skew),
/// `BBox` (= step 10 pt, larger within 0.5 px, larger, smaller), compositor (none, `ca 0.5`,
/// Multiply, `/SMask`), painting (path, stroke, text `Tr` 0, stencil), pattern resources (empty,
/// with transparency), path (acceleration, per tile). Each pair of values of two factors is in at
/// least one row (a greedy pick), except the pairs where the acceleration by rule 7 does not
/// apply: the acceleration is only without the compositor, with an axis-aligned M (and a
/// reflection) and resources without transparency.
type Pair = (
    u8,
    u8,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Rows 22 and 23 are outside the pairwise pick: the painting mode is not Normal, a non-separable
/// one (Luminosity): class A with an overlap (`ca 0.5` of the painting, a background over the
/// whole page) and class B (`ca 0.5` in the cell resources); the gs-mode rules
/// `tiling_overlap_alpha`, `tiling_inherit_alpha` were measured on Multiply and Screen.
///
const PAIRWISE: [Pair; 24] = [
    (1, 1, "axial", "small", "smask", "fill", "empty", "tile"),
    (3, 2, "flip", "near", "ca", "text", "alpha", "tile"),
    (2, 1, "flip", "big", "none", "stencil", "empty", "raster"),
    (2, 2, "rot30", "eq", "mul", "stroke", "empty", "tile"),
    (1, 2, "skew", "big", "smask", "stencil", "alpha", "tile"),
    (3, 2, "axial", "eq", "none", "fill", "empty", "raster"),
    (1, 1, "rot30", "near", "none", "stroke", "alpha", "tile"),
    (1, 1, "skew", "eq", "ca", "text", "empty", "tile"),
    (2, 1, "axial", "near", "mul", "fill", "alpha", "tile"),
    (3, 2, "rot30", "small", "ca", "stencil", "alpha", "tile"),
    (3, 1, "axial", "big", "ca", "stroke", "alpha", "tile"),
    (2, 2, "skew", "small", "mul", "text", "alpha", "tile"),
    (1, 2, "flip", "small", "none", "stroke", "empty", "raster"),
    (3, 2, "skew", "near", "smask", "stroke", "empty", "tile"),
    (2, 1, "rot30", "eq", "smask", "text", "alpha", "tile"),
    (2, 2, "rot30", "big", "ca", "fill", "empty", "tile"),
    (3, 2, "flip", "eq", "mul", "stencil", "alpha", "tile"),
    (1, 1, "axial", "big", "mul", "text", "alpha", "tile"),
    (1, 2, "flip", "near", "none", "text", "empty", "raster"),
    (3, 1, "axial", "near", "smask", "stencil", "alpha", "tile"),
    (1, 2, "skew", "small", "none", "fill", "empty", "tile"),
    (3, 1, "flip", "near", "smask", "fill", "empty", "tile"),
    (2, 1, "axial", "big", "lumcak", "fill", "empty", "tile"),
    (1, 1, "axial", "eq", "lum", "fill", "alpha", "tile"),
];

/// The page of the row `row` of the pairwise plan: 200 × 100 pt, a K 30 % background in the lower
/// half.
fn pair_pdf(&(tt, paint, m, bbox, cmp, draw, res, _): &Pair) -> Vec<u8> {
    let b: f64 = match bbox {
        "eq" => 10.0,
        "near" => 10.3,
        "big" => 14.0,
        _ => 7.0,
    };
    let (a, h) = (b * 0.6, b * 0.5);
    // K 30 % background: the lower half of the page, for `lumk`, `colork`, `lumcak`, `colorcak` the
    // whole page.
    let ground = if matches!(cmp, "lumk" | "colork" | "lumcak" | "colorcak") {
        "0 0 200 100"
    } else {
        "0 0 200 50"
    };
    let ink = |c: &'static str| if paint == 1 { c } else { "" };
    // Resources with transparency: `alpha` is `ca 0.5`, `alpha75` is `ca 0.75` (parsing).
    let ca = match res {
        "alpha" => Some("0.5"),
        "alpha75" => Some("0.75"),
        _ => None,
    };
    let alpha = if ca.is_some() { "/H gs " } else { "" };
    let cell = format!(
        "{}0 0 {a} {a} re f {alpha}{}{h} {h} {h} {h} re f",
        ink(C),
        ink(M)
    );
    let mut p = pat(&cell)
        .tt(tt)
        .bbox(&format!("0 0 {b} {b}"))
        .step("10", "10");
    if paint == 2 {
        p = p.uncolored();
    }
    if let Some(ca) = ca {
        p = p.res(&format!("/ExtGState << /H << /ca {ca} >> >>"));
    }
    p = match m {
        "flip" => p.matrix("-1 0 0 1 200 0"),
        "rot30" => p.matrix("0.866025 0.5 -0.5 0.866025 50 0"),
        "skew" => p.matrix("1 0 0.3 1 0 0"),
        _ => p,
    };
    let mut objs = vec![p.object()];
    let mut xobjects = String::new();
    let (op, state) = match cmp {
        "ca" => ("/S gs ", "/S << /ca 0.5 /CA 0.5 >>".to_string()),
        "mul" => ("/S gs ", "/S << /BM /Multiply >>".to_string()),
        // Parsing: other blend modes.
        "screen" => ("/S gs ", "/S << /BM /Screen >>".to_string()),
        "mulca" => ("/S gs ", "/S << /BM /Multiply /ca 0.5 >>".to_string()),
        // Non-separable modes; `…k` is over a background across the whole page (without an
        // unpainted page: it has its own question).
        //
        "lum" | "lumk" => ("/S gs ", "/S << /BM /Luminosity >>".to_string()),
        "color" | "colork" => ("/S gs ", "/S << /BM /Color >>".to_string()),
        "lumcak" => ("/S gs ", "/S << /BM /Luminosity /ca 0.5 >>".to_string()),
        "colorcak" => ("/S gs ", "/S << /BM /Color /ca 0.5 >>".to_string()),
        "smask" => {
            objs.push(common::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
                 /CS /DeviceGray >>",
                b"0.5 g 0 0 200 100 re f",
            ));
            (
                "/S gs ",
                format!(
                    "/S << /SMask << /S /Luminosity /G {} 0 R >> >>",
                    3 + objs.len()
                ),
            )
        }
        _ => ("", String::new()),
    };
    if draw == "stencil" {
        objs.push(common::stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
             /BitsPerComponent 1",
            &[0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
        ));
        xobjects = format!("/XObject << /Mk {} 0 R >>", 3 + objs.len());
    }
    let (fill, stroke) = if paint == 1 {
        ("/Pattern cs /P scn ", "/Pattern CS /P SCN ")
    } else {
        (
            "/CsP cs 0.2 0.4 0 0.1 /P scn ",
            "/CsP CS 0.2 0.4 0 0.1 /P SCN ",
        )
    };
    let body = match draw {
        "stroke" => format!("{stroke}9 w 20 20 m 180 30 l 100 90 l h S"),
        "text" => format!("{fill}BT /F1 70 Tf 10 20 Td (AWg) Tj ET"),
        "stencil" => format!("{fill}q 160 0 0 80 20 10 cm /Mk Do Q"),
        _ => format!("{fill}20 10 m 180 20 l 100 90 l h f"),
    };
    pdf(
        &format!("0 0 0 0.3 k {ground} re f {op}{body}"),
        &format!(
            "/Pattern << /P 4 0 R >> /ColorSpace << /CsP [/Pattern /DeviceCMYK] >> /Font << \
             /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << \
             {state} >> {xobjects}"
        ),
        &objs,
        (200, 100),
    )
}

/// The start of the `pdf.by_standard` record 'PaintType 2 with transparency in the resources':
/// there is no gs-mode rule (step 10).
const UNCOLORED_ALPHA: &str = "tiling pattern PaintType 2";

/// The start of the `pdf.by_standard` record 'stencil with a pattern with transparency in the
/// resources, 16 bits': there is no gs-mode rule (step 10).
const STENCIL16_ALPHA: &str = "stencil mask painted with a tiling";

/// The own render of a plan row: plates, `pdf.by_standard` records, `Spent::tiles`.
fn pair_own(
    pdf: &[u8],
    ppi: u32,
    sixteen: bool,
    gs_mode: bool,
    raster_off: bool,
) -> (gsref::Rendered, Vec<String>, u64) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = scene_options(ppi, sixteen, raster_off);
    options.gs_mode = gs_mode;
    let r = ifpdf_render::render(&doc, &page, &options).expect("own render");
    let records = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.chars().take(40).collect())
        .collect();
    let plates = if sixteen {
        common::to_gsref_psd(&r.plates)
    } else {
        common::to_gsref(&r.plates)
    };
    (plates, records, r.spent.tiles)
}

/// The classes of the plan row `row` on `tiffsep` and `psdcmyk16` (72 ppi): an output line; errors
/// go to `errors`.
fn pair_check(
    row: &Pair,
    name: &str,
    dir: &std::path::Path,
    cache: &gsref::Cache,
    errors: &mut Vec<String>,
) -> String {
    // Parsing: `PDFE_PAIR_DPI` is another resolution (72 by default).
    let ppi = std::env::var("PDFE_PAIR_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(72);
    let pdf = pair_pdf(row);
    let input = common::input(dir, name, &pdf);
    let raster_off = row.7 == "tile";
    let mut line = format!("{name} {row:?}:");
    for (device, sixteen) in [
        (gsref::Device::Tiffsep, false),
        (gsref::Device::Psdcmyk16, true),
    ] {
        let mut recipe = gsref::Recipe::new(device, ppi);
        recipe.profiles = Some(common::Set::Gsref.recipe());
        let (reference, _) =
            gsref::reference_full(cache, &input, 1, &recipe).expect("gs reference");
        let gs = common::plates_hash(&reference);
        let (own, records, tiles) = pair_own(&pdf, ppi, sixteen, false, raster_off);
        if !raster_off && tiles != 1 {
            errors.push(format!("{name}: without acceleration"));
        }
        let path = if tiles == 1 {
            "ускорение"
        } else {
            "per tile"
        };
        // 'Edge shift' (`gsref::compare`: every differing pixel has its value in the 3 × 3 window
        // of the reference, no 'real' ones) only for rotation and skew.
        let turned = matches!(row.2, "rot30" | "skew");
        let shifted = |side: &gsref::Rendered| {
            let v = gsref::compare(side, &reference, &gsref::Thresholds::default());
            turned && v.size_equal && v.plates_equal && v.units.iter().all(|u| u.real == 0)
        };
        let near = |side: &gsref::Rendered| {
            common::plates_hash(side) == gs
                || (sixteen && harness::beyond(side, &reference, QUANT16_TOLERANCE).is_none())
                || shifted(side)
        };
        let class = if common::plates_hash(&own) == gs {
            "совпал".to_string()
        } else if sixteen && harness::beyond(&own, &reference, QUANT16_TOLERANCE).is_none() {
            "16-bit quantization".to_string()
        } else if shifted(&own) {
            "edge shift".to_string()
        } else {
            let (mode, _, _) = pair_own(&pdf, ppi, sixteen, true, raster_off);
            if near(&mode) && !records.is_empty() {
                format!("по стандарту {records:?}")
            } else if records
                .iter()
                .any(|r| r.starts_with(UNCOLORED_ALPHA) || r.starts_with(STENCIL16_ALPHA))
            {
                // A record without a gs-mode rule: the gs mode is an open item.
                //
                format!("by the standard, the gs mode has no rule yet {records:?}")
            } else {
                let v = gsref::compare(&own, &reference, &gsref::Thresholds::default());
                let units: Vec<String> = v
                    .units
                    .iter()
                    .filter(|u| u.diff > 0)
                    .map(|u| {
                        format!(
                            "{} разных {} сдвиг {} настоящих {} max {}",
                            String::from_utf8_lossy(&u.name),
                            u.diff,
                            u.shift,
                            u.real,
                            u.real_maxd
                        )
                    })
                    .collect();
                let gm = near(&mode);
                errors.push(format!(
                    "{name} {device:?}: difference, records {records:?}, the gs mode = gs: {gm}, {units:?}"
                ));
                "расхождение".to_string()
            }
        };
        line.push_str(&format!(" {device:?} — {class}, {path};"));
    }
    line
}

/// A3, the pairwise plan: each row and device (`tiffsep`, `psdcmyk16`, 72 ppi) has the class
/// 'matched' (byte for byte with gs), '16-bit quantization' (|Δ| ≤ 2, `psdcmyk16`) or 'by the
/// standard' (a `pdf.by_standard` record, and the gs mode = gs); there is no other. The
/// 'acceleration' rows run with the acceleration. The table is in the test output.
///
#[test]
fn pairwise_a3() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-pairwise");
    let mut errors = Vec::new();
    for (n, row) in PAIRWISE.iter().enumerate() {
        let line = pair_check(row, &format!("pw{n:02}"), &dir.0, &cache, &mut errors);
        eprintln!("{line}");
    }
    assert!(errors.is_empty(), "{errors:#?}");
}

/// The sample of the colourant `name` at the pixel (x, y) pt of the page at 72 ppi (y is from the
/// page bottom).
fn ink_at(r: &gsref::Rendered, name: &[u8], x: u32, y: u32) -> u32 {
    let plate = r.plates.iter().find(|p| p.name == name).expect("colourant");
    sample_at(plate, ((r.height - y - 1) * r.width + x) as usize)
}

/// The 8-bit sample of the fraction `v` (half rounds up).
fn level(v: f64) -> i64 {
    (v * 255.0 + 0.5).floor() as i64
}

/// PaintType 2 with `ca 0.5` in the cell resources (the record `TILING_UNCOLORED_ALPHA`, no gs-mode
/// rule): the own numbers by the standard, not any difference: the base DeviceCMYK 0.2 0.4 0 0.1
/// over K 30 % (the lower half of the page), the cell is an opaque square [0, 6]² and a square [5,
/// 10]² with `ca 0.5` (`pair_pdf`, TT 1, `BBox` = step 10). Normal (ISO 32000-2 §11.3.3, §11.3.7):
/// in the opaque one it is the base colour, in the semi-transparent one ½·background + ½·base: C
/// 0.1, M 0.2, K 0.2. 8 and 16 bits (16 bits by the 8-bit level ±1).
///
#[test]
fn uncolored_alpha_by_formula() {
    let row: Pair = (1, 2, "axial", "eq", "none", "fill", "alpha", "tile");
    let pdf = pair_pdf(&row);
    let want = [
        // (x, y) pt: cell (2, 2) is opaque; (8, 8) is `ca 0.5`.
        ((102, 22), [0.2, 0.4, 0.0, 0.1]),
        ((108, 28), [0.1, 0.2, 0.0, 0.2]),
    ];
    for sixteen in [false, true] {
        let (own, records, _) = pair_own(&pdf, 72, sixteen, false, false);
        assert!(
            records.iter().any(|r| r.starts_with(UNCOLORED_ALPHA)),
            "record: {records:?}"
        );
        for ((x, y), cmyk) in want {
            for (name, v) in [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]
                .into_iter()
                .zip(cmyk)
            {
                let got = i64::from(ink_at(&own, name, x, y));
                let got = if sixteen { (got + 128) / 257 } else { got };
                assert!(
                    (got - level(v)).abs() <= 1,
                    "16 bits {sixteen}, ({x}, {y}) {}: {got}, by the formula {}",
                    String::from_utf8_lossy(name),
                    level(v)
                );
            }
        }
    }
}

/// A stencil with a pattern with transparency in the resources (pw19, the record
/// `TILING_STENCIL16_ALPHA`): the own result at 16 bits is the same as at 8: the 16-bit sample =
/// 257 × the 8-bit sample ± a level (for gs on `psdcmyk16` the values are of the order of 8-bit
/// ones).
#[test]
fn stencil_alpha_16_is_8() {
    let pdf = pair_pdf(&PAIRWISE[19]);
    let (eight, _, _) = pair_own(&pdf, 72, false, false, false);
    let (sixteen, records, _) = pair_own(&pdf, 72, true, false, false);
    assert!(
        records.iter().any(|r| r.starts_with(STENCIL16_ALPHA)),
        "record: {records:?}"
    );
    let n = (eight.width * eight.height) as usize;
    for (a, b) in eight.plates.iter().zip(&sixteen.plates) {
        let far = (0..n)
            .filter(|&i| {
                (i64::from(sample_at(b, i)) - 257 * i64::from(sample_at(a, i))).abs() > 257
            })
            .count();
        assert_eq!(
            far,
            0,
            "{}: pixels outside the level",
            String::from_utf8_lossy(&a.name)
        );
    }
}

/// The own numbers of pw23 (Luminosity, the cell resources with `ca 0.5`, class B; by the standard
/// one group of tiles in the painting mode, ISO 32000-2 §11.6.7) by the formulas of §11.3.5: for
/// CMYK, C, M, Y are the complements of RGB, B = SetLum(Cb, Lum(Cs)), Lum = 0.3 R + 0.59 G + 0.11
/// B; K is from the source. Background K 30 % (lower half): the cell pixel (2, 2) is C 1 opaque:
/// Lum 0.7 → C = M = Y = 0.3, K 0; the pixel (8, 8) is M 1 with `ca 0.5`: Lum 0.41 → B: C = M = Y =
/// 0.59, K 0, the result ½·background + ½·B is C = M = Y = 0.295, K 0.15. 8 bits.
///
#[test]
fn pw23_luminosity_by_formula() {
    let (own, _, _) = pair_own(&pair_pdf(&PAIRWISE[23]), 72, false, false, false);
    let lum = |r: f64, g: f64, b: f64| 0.3 * r + 0.59 * g + 0.11 * b;
    // Background: CMY 0 → RGB 1, 1, 1 (Lum 1); SetLum shifts all three by l − 1.
    let set = |l: f64| 1.0 - (1.0 + (l - 1.0));
    let c_only = set(lum(0.0, 1.0, 1.0));
    let m_half = 0.5 * set(lum(1.0, 0.0, 1.0));
    let want = [
        ((102, 22), [c_only, c_only, c_only, 0.0]),
        ((108, 28), [m_half, m_half, m_half, 0.5 * 0.3]),
    ];
    for ((x, y), cmyk) in want {
        for (name, v) in [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]
            .into_iter()
            .zip(cmyk)
        {
            let got = i64::from(ink_at(&own, name, x, y));
            assert!(
                (got - level(v)).abs() <= 1,
                "({x}, {y}) {}: {got}, by the formula {}",
                String::from_utf8_lossy(name),
                level(v)
            );
        }
    }
}

/// A 200 × 200 pt page: `area` is filled with a pattern with an axial shading in the cell (TT 1,
/// `BBox` = step 100, M is scale 0.190933 with a shift, as in Altona v2 `technical2` p. 1, form
/// Fm7).
fn shading_cell_pdf(space: &str, c0: &str, c1: &str, area: &str) -> Vec<u8> {
    let p = pat("q 0 0 100 100 re W n /Sh1 sh Q")
        .bbox("0 0 100 100")
        .step("100", "100")
        .matrix("0.190933 0 0 0.190933 0.9447 0.74")
        .res(&format!(
            "/Shading << /Sh1 << /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 100] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >> >> >>"
        ));
    pdf(
        &format!("/Pattern cs /P scn {area} re f"),
        "/Pattern << /P 4 0 R >>",
        &[p.object()],
        (200, 200),
    )
}

/// An axial shading over the whole cell on the skewed lattice of Altona v2 `technical2`, form Fm7.
///
fn turned_shading_cell_pdf() -> Vec<u8> {
    let p = pat("q 0 0 100 100 re W n /Sh1 sh Q")
        .tt(2)
        .bbox("0 0 100 100")
        .step("100", "100")
        .matrix("0.345901 0.120377 0 0.345901 0 0")
        .res(
            "/Shading << /Sh1 << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 100] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0.2] /N 1 >> \
             >> >>",
        );
    pdf(
        "/Pattern cs /P scn 20 20 160 160 re f",
        "/Pattern << /P 4 0 R >>",
        &[p.object()],
        (200, 200),
    )
}

/// Scenes of a shading in the cell: DeviceRGB (ICC conversion) and DeviceCMYK.
const SHADING_CELL: [(&str, &str, &str, &str); 2] = [
    ("rgb", "/DeviceRGB", "1 0.2 0", "0 0.5 1"),
    ("cmyk", "/DeviceCMYK", "0 0.8 1 0", "1 0.5 0 0"),
];

/// The sample `i` of the plate.
fn sample_at(plate: &gsref::Plane, i: usize) -> u32 {
    match &plate.ink {
        gsref::Samples::U8(v) => u32::from(v[i]),
        gsref::Samples::U16(v) => u32::from(v[i]),
    }
}

/// A shading in the cell is one raster per cell: the own render of the cell does not depend on the
/// area painted with the pattern (a 180 × 180 pt fill and a fill of the whole page give the same
/// pixels inside the smaller area, the tiles cut by its edge too) and is periodic: for the whole
/// page the pixel (x, y) = (x + 19, y) = (x, y + 19) (the period of the constant-step mode p =
/// round(0.190933 · 100) = 19 px, `crate::tiling`). 8 and 16 bits, 72 ppi.
///
#[test]
fn shading_cell_one_raster() {
    let p = 19;
    for (name, space, c0, c1) in SHADING_CELL {
        for sixteen in [false, true] {
            let part = pair_own(
                &shading_cell_pdf(space, c0, c1, "10 10 180 180"),
                72,
                sixteen,
                false,
                false,
            )
            .0;
            let page = pair_own(
                &shading_cell_pdf(space, c0, c1, "0 0 200 200"),
                72,
                sixteen,
                false,
                false,
            )
            .0;
            let w = page.width as usize;
            for (a, b) in part.plates.iter().zip(&page.plates) {
                let plate = String::from_utf8_lossy(&a.name);
                let mut cut = 0;
                let mut drift = 0;
                for y in 0..page.height as usize {
                    for x in 0..w {
                        let v = sample_at(b, y * w + x);
                        if (10..190).contains(&x)
                            && (10..190).contains(&y)
                            && sample_at(a, y * w + x) != v
                        {
                            cut += 1;
                        }
                        if x + p < w && sample_at(b, y * w + x + p) != v {
                            drift += 1;
                        }
                        if y + p < page.height as usize && sample_at(b, (y + p) * w + x) != v {
                            drift += 1;
                        }
                    }
                }
                assert_eq!(
                    cut, 0,
                    "{name} 16 bits {sixteen} {plate}: the area changes the pixels of the cell"
                );
                assert_eq!(drift, 0, "{name} 16 bits {sixteen} {plate}: not periodic");
            }
        }
    }
}

/// A3: a shading in the cell of a tiling pattern against gs (`tiffsep`, `psdcmyk16`, 72 ppi):
/// DeviceRGB (ICC conversion) and DeviceCMYK are 'matched', byte for byte; in a turned tile every
/// pixel lies within the distance of gs from its own twin.
///
#[test]
fn shading_cell_a3() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-shading-cell");
    let mut errors = Vec::new();
    let mut scenes: Vec<(&str, Vec<u8>)> = SHADING_CELL
        .iter()
        .map(|&(name, space, c0, c1)| (name, shading_cell_pdf(space, c0, c1, "10 10 180 180")))
        .collect();
    scenes.push(("turned", turned_shading_cell_pdf()));
    for (name, pdf) in scenes {
        let input = common::input(&dir.0, name, &pdf);
        for (device, sixteen) in [
            (gsref::Device::Tiffsep, false),
            (gsref::Device::Psdcmyk16, true),
        ] {
            let mut recipe = gsref::Recipe::new(device, 72);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (reference, _) =
                gsref::reference_full(&cache, &input, 1, &recipe).expect("gs reference");
            let (own, _, _) = pair_own(&pdf, 72, sixteen, false, false);
            let v = gsref::compare(&own, &reference, &gsref::Thresholds::default());
            let equal = common::plates_hash(&own) == common::plates_hash(&reference);
            let most = v.units.iter().map(|u| u.real).max().unwrap_or(0);
            let delta = v.units.iter().map(|u| u.real_maxd).max().unwrap_or(0);
            eprintln!("{name} {device:?}: bytewise {equal}, real {most}, |Δ| {delta}");
            // On a turned lattice gs is as near to its own cell drawn at the places of its
            // tiles.
            let bound = match (name, sixteen) {
                ("turned", false) => 1,
                ("turned", true) => 5,
                _ => 0,
            };
            let beyond = harness::beyond(&own, &reference, bound);
            if bound == 0 && !equal || beyond.is_some() {
                errors.push(format!(
                    "{name} {device:?}: did not match, real {most}, |Δ| {delta}, {beyond:?}"
                ));
            }
        }
    }
    assert!(errors.is_empty(), "{errors:#?}");
}

/// Analysis of the differences of the pairwise plan (`#[ignore]`): for the row `PDFE_PAIR` (a
/// number): the same row with one factor replaced by a 'simple' value (M axis-aligned, `BBox` =
/// step, no compositor, empty resources, painting is a path, TT 2).
#[test]
#[ignore]
fn pairwise_probe() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-pairwise-probe");
    let rows: Vec<usize> = std::env::var("PDFE_PAIR")
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_default();
    let mut errors = Vec::new();
    for n in rows {
        let row = PAIRWISE[n];
        let variants: [(&str, Pair); 7] = [
            ("как есть", row),
            (
                "M axial",
                (row.0, row.1, "axial", row.3, row.4, row.5, row.6, row.7),
            ),
            (
                "BBox = step",
                (row.0, row.1, row.2, "eq", row.4, row.5, row.6, row.7),
            ),
            (
                "without the compositor",
                (row.0, row.1, row.2, row.3, "none", row.5, row.6, row.7),
            ),
            (
                "resources empty",
                (row.0, row.1, row.2, row.3, row.4, row.5, "empty", row.7),
            ),
            (
                "путь",
                (row.0, row.1, row.2, row.3, row.4, "fill", row.6, row.7),
            ),
            ("TT 2", (2, row.1, row.2, row.3, row.4, row.5, row.6, row.7)),
        ];
        for (k, (what, v)) in variants.iter().enumerate() {
            let line = pair_check(v, &format!("pr{n:02}_{k}"), &dir.0, &cache, &mut errors);
            eprintln!("{what}: {line}");
        }
    }
    eprintln!("{errors:#?}");
}

/// Analysis (`#[ignore]`): rows `PDFE_PAIRS` of the form `tt,pt,m,bbox,cmp,draw,res,path;…`: the
/// classes as in `pairwise_a3`, and for the differences the frequent pairs of values 'gs, own' per
/// plate (`PDFE_PAIR_DPI` is the resolution).
#[test]
#[ignore]
fn pairwise_rows() {
    if !common::gs_ready(TITLE) {
        return;
    }
    let cache = common::cache();
    let dir = common::Temp::new("s149-pairwise-rows");
    let spec = std::env::var("PDFE_PAIRS").unwrap_or_default();
    let ppi = std::env::var("PDFE_PAIR_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(72);
    for (n, row) in spec.split(';').filter(|r| !r.trim().is_empty()).enumerate() {
        let f: Vec<&'static str> = row
            .split(',')
            .map(|v| &*Box::leak(v.trim().to_string().into_boxed_str()))
            .collect();
        assert_eq!(f.len(), 8, "row {row}");
        let pair: Pair = (
            f[0].parse().expect("TT"),
            f[1].parse().expect("PaintType"),
            f[2],
            f[3],
            f[4],
            f[5],
            f[6],
            f[7],
        );
        let name = format!("px{n:02}");
        let mut errors = Vec::new();
        eprintln!("{}", pair_check(&pair, &name, &dir.0, &cache, &mut errors));
        if errors.is_empty() {
            continue;
        }
        eprintln!("  {errors:?}");
        let pdf = pair_pdf(&pair);
        let input = common::input(&dir.0, &name, &pdf);
        for (device, sixteen) in [
            (gsref::Device::Tiffsep, false),
            (gsref::Device::Psdcmyk16, true),
        ] {
            let mut recipe = gsref::Recipe::new(device, ppi);
            recipe.profiles = Some(common::Set::Gsref.recipe());
            let (gs, _) = gsref::reference_full(&cache, &input, 1, &recipe).expect("gs reference");
            let (own, _, _) = pair_own(&pdf, ppi, sixteen, false, pair.7 == "tile");
            for plate in &gs.plates {
                let Some(mine) = own.plates.iter().find(|p| p.name == plate.name) else {
                    continue;
                };
                let values = |p: &gsref::Plane| -> Vec<u32> {
                    match &p.ink {
                        gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
                        gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
                    }
                };
                let mut pairs = std::collections::BTreeMap::new();
                for (at, (g, o)) in values(plate).into_iter().zip(values(mine)).enumerate() {
                    if g != o {
                        let at = at as u32;
                        let e = pairs
                            .entry((g, o))
                            .or_insert((0usize, (at % gs.width, at / gs.width)));
                        e.0 += 1;
                    }
                }
                let mut top: Vec<_> = pairs.into_iter().collect();
                top.sort_by_key(|e| std::cmp::Reverse(e.1.0));
                top.truncate(5);
                if !top.is_empty() {
                    eprintln!(
                        "  {device:?} {}: (gs, own) × (pixels, first) {top:?}",
                        String::from_utf8_lossy(&plate.name)
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- B5 (bombs)

/// Release: `cargo test --release -p ifpdf-render --test tiling -- --ignored b5_`.
///
///
///
fn b5(
    name: &str,
    pdf: &[u8],
    ppi: u32,
    tune: impl Fn(&mut ifpdf_render::Options),
) -> (Result<ifpdf_render::Spent, ifpdf_render::Error>, f64) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let mut options = ifpdf_render::Options::new(ppi);
    options.profiles = common::Set::Gsref.render();
    tune(&mut options);
    let (cpu0, start) = (cpu_seconds(), std::time::Instant::now());
    let r = ifpdf_render::render(&doc, &page, &options).map(|r| r.spent);
    let wall = start.elapsed().as_secs_f64();
    // The time is the CPU time of the process (the render in one thread: `threads` 1), where `ps`
    // gives it: wall time under another load of the machine measures the machine, not the render.
    let took = match (cpu0, cpu_seconds()) {
        (Some(a), Some(b)) => b - a,
        _ => wall,
    };
    match &r {
        Ok(spent) => eprintln!(
            "\u{411}5 {name}: {took:.2} s CPU ({wall:.2} s wall), Ok, tiles {}, memory estimate \
             {} bytes",
            spent.tiles, spent.memory
        ),
        Err(e) => eprintln!("\u{411}5 {name}: {took:.2} s CPU ({wall:.2} s wall), {e}"),
    }
    (r, took)
}

/// The CPU time of this process, s (`ps -o time=`: `[[h:]m:]s.fraction`).
fn cpu_seconds() -> Option<f64> {
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    text.trim().split(':').try_fold(0.0, |acc, part| {
        part.parse::<f64>().ok().map(|v| acc * 60.0 + v)
    })
}

/// A hatch of 0.05 pt on A4 at 600 ppi (2.0·10⁸ tiles, `Limits::tiles` is 2²⁴) is one execution of
/// the cell: turned without the compositor in at most 5 s of CPU, axial under `ca 0.5` (1.3·10¹⁰
/// of work, just under `Limits::work`) in at most 60 s.
#[test]
#[ignore]
fn b5_fine_hatches() {
    let cell = format!("{C}0 0 0.025 0.05 re f");
    let p = pat(&cell).tt(2).bbox("0 0 0.05 0.05").step("0.05", "0.05");
    let half = "/ExtGState << /S << /ca 0.5 >> >>";
    for (name, pdf, most) in [
        ("turned", a4(&p.clone().matrix(TURN30), &[], "", ""), 5.0),
        ("axial, ca 0.5", a4(&p, &[], half, "/S gs "), 60.0),
    ] {
        let (r, took) = b5(name, &pdf, 600, |_| {});
        let spent = r.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(spent.tiles, 1, "{name}: one execution of the cell");
        assert!(took <= most, "{name}: {took}");
    }
}

/// A failure by the render limit `what`.
fn limit_of(r: &Result<ifpdf_render::Spent, ifpdf_render::Error>, what: &str) -> bool {
    matches!(r, Err(e @ ifpdf_render::Error::Limit { what: w, .. }) if e.code() == "render.limit" && *w == what)
}

/// An A4 page with a fill with the pattern `/P` (object 4) and the objects `more` after it; `res`
/// is more page resources, `before` is before the fill.
fn a4(p: &Pat, more: &[Vec<u8>], res: &str, before: &str) -> Vec<u8> {
    let mut objs = vec![p.object()];
    objs.extend(more.iter().cloned());
    pdf(
        &format!("{before}/Pattern cs /P scn 0 0 595 842 re f"),
        &format!("/Pattern << /P 4 0 R >> {res}"),
        &objs,
        (595, 842),
    )
}

/// Rotation by 30°.
const TURN30: &str = "0.866025 0.5 -0.5 0.866025 0 0";

/// B5: a hatching with a cell 0.01 pt with step 0.01 pt, rotated by 30°, A4, 600 ppi: the 'per
/// tile' path, more than 2²⁴ tiles: `render.limit` (`tiles`) in ≤ 1 s.
#[test]
#[ignore]
fn b5_turn30_limit() {
    let p = pat(&format!("{C}0 0 0.005 0.005 re f"))
        .bbox("0 0 0.01 0.01")
        .step("0.01", "0.01")
        .matrix(TURN30);
    // 2^30: the 2^34 units that were the limit before each counted a sixteenth. At the default
    // this hatch is drawn, 2.8 * 10^9 of `work`.
    let (r, took) = b5("rotation 30°, 0.01 pt", &a4(&p, &[], "", ""), 600, |o| {
        o.limits.work = 1 << 30;
    });
    assert!(limit_of(&r, "tiles"), "{r:?}");
    assert!(took <= 1.0, "{took}");
}

/// B5: a 10⁶ × 10⁶ pt cell on A4 at 600 ppi: one tile, the sample raster is larger than
/// `Limits::tile_raster`: the 'per tile' path; `Ok` or a refusal by a limit in ≤ 60 s.
#[test]
#[ignore]
fn b5_huge_cell() {
    let p = pat(&format!("{C}0 0 1000000 1000000 re f"))
        .bbox("0 0 1000000 1000000")
        .step("1000000", "1000000");
    let (r, took) = b5("cell 10⁶ pt", &a4(&p, &[], "", ""), 600, |_| {});
    assert!(r.is_ok() || limit_of(&r, "tiles"), "{r:?}");
    assert!(took <= 60.0, "{took}");
}

/// B5: 64 levels of nested patterns (the cell of level i draws the pattern of level i + 1) on A4 at
/// 600 ppi: `Ok` or a failure with a kind (depth) in ≤ 60 s.
#[test]
#[ignore]
fn b5_nested64() {
    let levels = 64;
    let mut objs = Vec::new();
    for i in 0..levels {
        let cell = if i + 1 < levels {
            "/Pattern cs /Q scn 0 0 10 10 re f".to_string()
        } else {
            format!("{C}0 0 5 5 re f")
        };
        let p = pat(&cell)
            .bbox("0 0 10 10")
            .step("10", "10")
            .res(&format!("/Pattern << /Q {} 0 R >>", 5 + i));
        objs.push(p.object());
    }
    let pdf = pdf(
        "/Pattern cs /P scn 0 0 595 842 re f",
        "/Pattern << /P 4 0 R >>",
        &objs,
        (595, 842),
    );
    let (r, took) = b5("64 levels", &pdf, 600, |_| {});
    eprintln!("64 levels: {r:?}");
    assert!(took <= 60.0, "{took}");
}

/// B5: a pattern whose cell draws itself (a self-reference) on A4 at 600 ppi: `Ok` or a failure
/// with a kind in ≤ 60 s, no hang.
#[test]
#[ignore]
fn b5_self_reference() {
    let p = pat(&format!(
        "{C}0 0 5 5 re f /Pattern cs /P scn 0 0 10 10 re f"
    ))
    .bbox("0 0 10 10")
    .step("10", "10")
    .res("/Pattern << /P 4 0 R >>");
    let (r, took) = b5("reference to itself", &a4(&p, &[], "", ""), 600, |_| {});
    eprintln!("reference to itself: {r:?}");
    assert!(took <= 60.0, "{took}");
}

/// B5: the 'per tile' path at the limit: a hatching with step 0.18 pt, rotated by 30°, A4 at 600
/// ppi (≈ 1.55·10⁷ tiles, not more than 2²⁴): a picture, not a failure, `Ok` in ≤ 60 s.
#[test]
#[ignore]
fn b5_turn30_at_limit() {
    let p = pat(&format!("{C}0 0 0.09 0.18 re f"))
        .tt(2)
        .bbox("0 0 0.18 0.18")
        .step("0.18", "0.18")
        .matrix(TURN30);
    let name = "rotation 30°, 0.18 pt";
    let (r, took) = b5(name, &a4(&p, &[], "", ""), 600, |o| {
        o.rollback.tiling_raster_off = true;
    });
    let spent = r.expect("at the limit it is drawn");
    assert!(spent.tiles > 1 << 23, "tiles {}", spent.tiles);
    assert!(took <= 60.0, "{took}");
}

/// An A4 page with a pattern: the cell is a square over the whole `BBox` `b` pt, step 1 pt,
/// rotation by 30° (the 'per tile' path): ≈ 5·10⁵ tiles, overlap `b`² per pixel.
fn big_tiles(b: &str) -> Vec<u8> {
    let p = pat(&format!("{C}0 0 {b} {b} re f"))
        .bbox(&format!("0 0 {b} {b}"))
        .step("1", "1")
        .matrix(TURN30);
    a4(&p, &[], "", "")
}

/// The pixels of tiles one by one are in `Limits::work`. A large tile with overlap (`BBox` 40 pt
/// with step 1 pt, 600 ppi: ≈ 5·10⁵ tiles of ≈ 2·10⁵ frame pixels: ≈ 10¹¹ writes) gives
/// `render.limit` (`work`) before the execution, in ≤ 1 s; at the work limit (`BBox` 15 pt, ≈
/// 1.5·10¹⁰ of 2³⁴) a picture or a failure by a limit in ≤ 60 s of CPU.
#[test]
#[ignore]
fn b5_big_tiles() {
    let (r, took) = b5("tile 40 pt, step 1 pt", &big_tiles("40"), 600, |_| {});
    assert!(limit_of(&r, "work"), "{r:?}");
    assert!(took <= 1.0, "{took}");
}

#[test]
#[ignore]
fn b5_big_tiles_at_limit() {
    let (r, took) = b5("tile 15 pt, step 1 pt", &big_tiles("15"), 600, |_| {});
    assert!(
        r.is_ok() || limit_of(&r, "work") || limit_of(&r, "memory"),
        "{r:?}"
    );
    assert!(took <= 60.0, "{took}");
}

/// The peak RSS (bytes) of the process of this test, restarted with the one test `name` and the
/// environment `PDFE_B5_CHILD` = `scene` (`/usr/bin/time -l`, macOS).
fn child_peak_rss(name: &str, scene: &str) -> u64 {
    let exe = std::env::current_exe().expect("the test path");
    let out = std::process::Command::new("/usr/bin/time")
        .arg("-l")
        .arg(exe)
        .args([
            "--exact",
            name,
            "--ignored",
            "--test-threads",
            "1",
            "--nocapture",
        ])
        .env("PDFE_B5_CHILD", scene)
        .output()
        .expect("/usr/bin/time");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{scene}: {err}");
    for line in err.lines().filter(|l| l.starts_with("Б5")) {
        eprintln!("{line}");
    }
    err.lines()
        .find(|l| l.contains("maximum resident set size"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .unwrap_or_else(|| panic!("{scene}: no peak RSS in {err}"))
}

/// A non-axis-aligned grid (rotation 30°) with step 0.000016 pt along x and 100 pt along y on A4
/// at 72 ppi: ≈ 3.8·10⁸ tiles in ≈ 2²⁶ columns: `render.limit` (`tiles`) in ≤ 1 s, and the
/// columns are not stored: the peak RSS of the process is not above the peak of the same page
/// with a solid fill + 10 % (before the fix: 2.46 GB). Release: `cargo test --release -p
/// ifpdf-render --test tiling -- --ignored --exact b5_free_columns`.
///
#[test]
#[ignore]
fn b5_free_columns() {
    let name = "b5_free_columns";
    match std::env::var("PDFE_B5_CHILD").as_deref() {
        Ok("free") => {
            let p = pat(&format!("{C}0 0 0.000008 50 re f"))
                .bbox("0 0 0.000016 100")
                .step("0.000016", "100")
                .matrix(TURN30);
            let (r, took) = b5(
                "non-axis-aligned, 2²⁶ columns",
                &a4(&p, &[], "", ""),
                72,
                |_| {},
            );
            assert!(limit_of(&r, "tiles"), "{r:?}");
            assert!(took <= 1.0, "{took}");
        }
        Ok("solid") => {
            let pdf = pdf(&format!("{C}0 0 595 842 re f"), "", &[], (595, 842));
            let (r, _) = b5("solid fill", &pdf, 72, |_| {});
            assert!(r.is_ok(), "{r:?}");
        }
        Ok(other) => panic!("no scene {other}"),
        Err(_) => {
            let base = child_peak_rss(name, "solid");
            let free = child_peak_rss(name, "free");
            eprintln!("B5 {name}: peak RSS {free} bytes, solid fill {base}");
            assert!(
                free as f64 <= base as f64 * 1.1,
                "peak RSS {free} > {base} + 10 %"
            );
        }
    }
}

/// A non-axis-aligned grid is counted in device space: the number of tiles of one scene (rotation
/// 30° and skew, step 1 pt, a 200 × 100 pt page) at 72, 300 and 600 ppi is the same up to the edge
/// ones: the tiles whose frame touches the frame of the area only by the one-pixel margin and the
/// rounding of the frame to pixels (a band not wider than 2 px = 2 pt at 72 ppi on each side). The
/// cell is drawn (there are at least as many tiles as steps over the area).
#[test]
fn free_grid_count_is_ppi_free() {
    let (w, h, step) = (200.0_f64, 100.0_f64, 1.0_f64);
    // Edge ones: a 2 pt band around the frame of the area, extended by the frame of the cell (≤ 2
    // steps).
    let edge = (2.0 * (w + h) + 8.0 * (2.0 + 2.0 * step)) * 2.0 / (step * step);
    for m in [TURN30, "1 0 0.5 1 0 0"] {
        // TT 2 one by one: the step of TT 1 is rounded at each resolution.
        let p = pat(&format!("{C}0 0 0.5 1 re f"))
            .tt(2)
            .bbox("0 0 1 1")
            .step("1", "1")
            .matrix(m);
        let count = |ppi: u32| {
            tuned(&fill(&p), ppi, |o| o.rollback.tiling_raster_off = true)
                .unwrap_or_else(|e| panic!("M [{m}], {ppi} ppi: {e:?}"))
                .1
        };
        let base = count(72);
        assert!(
            base as f64 >= w * h / (step * step),
            "M [{m}]: tiles {base}"
        );
        for ppi in [300, 600] {
            let n = count(ppi);
            eprintln!("M [{m}]: tiles {base} at 72 ppi, {n} at {ppi} ppi (edge ≤ {edge})");
            assert!(
                (n as f64 - base as f64).abs() <= edge,
                "M [{m}]: tiles {n} at {ppi} ppi, {base} at 72 ppi (edge ≤ {edge})"
            );
        }
    }
}

/// A cell with a group (`mul_group` of step 0: a form with `/Group` and Multiply over a cyan
/// background), step `step` pt, TT `tt`: A4.
fn group_hatch(step: &str, tt: u8) -> Vec<u8> {
    let form = common::stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {step} {step}] /Group << /S /Transparency \
             >> /Resources << /ExtGState << /X << /BM /Multiply >> >> >>"
        ),
        format!("/X gs {M}0 0 {step} {step} re f").as_bytes(),
    );
    let p = pat("/F Do")
        .tt(tt)
        .bbox(&format!("0 0 {step} {step}"))
        .step(step, step)
        .res("/XObject << /F 5 0 R >>");
    a4(&p, &[form], "", &format!("{C}0 0 595 842 re f "))
}

/// B5 (Zh3): a cell with a group on a hatching of A4 0.5 pt at 600 ppi (≈ 2·10⁶ tiles) and at the
/// limit 2²⁴ (TT 2, step 0.175 pt: ≈ 1.6·10⁷ tiles): the 'per tile' path, `Ok` in ≤ 60 s each.
#[test]
#[ignore]
fn b5_group_hatch() {
    let (r, took) = b5("group, 0.5 pt", &group_hatch("0.5", 1), 600, |_| {});
    let spent = r.expect("the 0.5 pt hatching is drawn");
    assert!(spent.tiles > 1 << 20, "tiles {}", spent.tiles);
    assert!(took <= 60.0, "{took}");
}

#[test]
#[ignore]
fn b5_group_at_limit() {
    let (r, took) = b5("group at the limit", &group_hatch("0.175", 2), 600, |_| {});
    let spent = r.expect("at the limit it is drawn");
    assert!(spent.tiles > 1 << 23, "tiles {}", spent.tiles);
    // Measured up to 63.6 s on a quiet machine, and a third.
    //
    assert!(took <= 85.0, "{took}");
}

/// A cell of 0.01 pt with a step of 0.01 pt under `ca 0.5` on A4 at 600 ppi. TT 1: the step by the
/// standard is a whole pixel, 3.5·10⁷ tiles, more than `Limits::tiles`: the page is drawn, as by
/// gs, for the cell runs once and `Limits::work` bounds the fill (2.6·10⁹ of 1.7·10¹⁰): `Ok`, 1
/// tile, in ≤ 20 s of CPU. TT 2: the step is 0.083 px, 5.0·10⁹ tiles of 74 or more, past the work:
/// `render.limit` (`tiles`) before the execution, in ≤ 1 s.
///
#[test]
#[ignore]
fn b5_compose_limit() {
    let p = pat(&format!("{C}0 0 0.005 0.005 re f"))
        .bbox("0 0 0.01 0.01")
        .step("0.01", "0.01");
    let page = |p: &Pat| a4(p, &[], "/ExtGState << /S << /ca 0.5 >> >>", "/S gs ");
    let (r, took) = b5("compositor, 0.01 pt, TT 1", &page(&p), 600, |_| {});
    let spent = r.expect("within the work it is drawn");
    assert_eq!(spent.tiles, 1, "one execution of the cell");
    assert!(took <= 20.0, "{took}");
    let (r, took) = b5("compositor, 0.01 pt, TT 2", &page(&p.tt(2)), 600, |_| {});
    assert!(limit_of(&r, "tiles"), "{r:?}");
    assert!(took <= 1.0, "{took}");
}

// ---------------------------------------------------------------- groups of a cell

/// Each opens a group or a mask with a frame of its own on the device. The pattern is the
/// object 4, its objects follow from 5.
fn group_cells() -> Vec<(&'static str, Pat, Vec<Vec<u8>>)> {
    let group = |keys: &str, content: &str| {
        common::stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
                 /Group << /S /Transparency {keys} >>"
            ),
            content.as_bytes(),
        )
    };
    let image = |keys: &str, data: &[u8]| {
        common::stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray {keys}"
            ),
            data,
        )
    };
    let gray = image("", &[40, 90, 140, 0]);
    let mask = "/ExtGState << /G << /SMask << /S /Luminosity /G 5 0 R >> >> >>";
    let luminosity = group("/CS /DeviceGray", "1 g 2 2 8 16 re f 0.4 g 10 2 8 16 re f");
    let cell = |content: &str, res: &str| pat(content).res(res);
    vec![
        (
            "a form with /Group",
            cell("/Fm Do", "/XObject << /Fm 5 0 R >>"),
            vec![group("", &format!("{K}3 2 12 15 re f"))],
        ),
        (
            "a fill under a soft mask",
            cell(&format!("/G gs {K}1 1 18 18 re f"), mask),
            vec![luminosity.clone()],
        ),
        (
            "an image under a soft mask",
            cell(
                "/G gs q 16 0 0 16 2 2 cm /I Do Q",
                &format!("{mask} /XObject << /I 6 0 R >>"),
            ),
            vec![luminosity, gray.clone()],
        ),
        (
            "an image with /SMask",
            cell("q 16 0 0 16 2 2 cm /I Do Q", "/XObject << /I 5 0 R >>"),
            vec![image("/SMask 6 0 R", &[0, 90, 140, 40]), gray],
        ),
    ]
}

/// The page 200 × 100 pt filled with the pattern `p`, the objects `objects` from 5; `nested` — by a
/// cell of 20 × 20 pt that is filled with `p`.
fn group_page(p: &Pat, objects: &[Vec<u8>], nested: bool) -> Vec<u8> {
    let mut all = vec![p.object()];
    all.extend(objects.iter().cloned());
    let mut top = 4;
    if nested {
        top += all.len();
        all.push(
            pat("/Pattern cs /Q scn 0 0 20 20 re f")
                .res("/Pattern << /Q 4 0 R >>")
                .object(),
        );
    }
    pdf(
        "/Pattern cs /P scn 0 0 200 100 re f",
        &format!("/Pattern << /P {top} 0 R >>"),
        &all,
        (200, 100),
    )
}

/// At 72 ppi every tile of 20 px has the pixels of the first one, and they are not blank; the same
/// in a cell of a cell.
fn same_tiles(name: &str, p: &Pat, objects: &[Vec<u8>]) {
    for nested in [false, true] {
        let (r, _) = own(&group_page(p, objects, nested), 72, false, false);
        let mut painted = 0;
        for plate in &r.plates {
            let gsref::Samples::U8(v) = &plate.ink else {
                panic!("8 bits");
            };
            for (i, &ink) in v.iter().enumerate() {
                let (x, y) = (i % 200, i / 200);
                let first = (y % 20) * 200 + x % 20;
                assert_eq!(ink, v[first], "{name}, nested {nested}: {x}, {y}");
                painted += usize::from(ink > 0 && i == first);
            }
        }
        assert!(painted > 100, "{name}, nested {nested}: {painted} px");
    }
}

/// Catches a group, a mask or an image group whose frame stays at the tile at the origin: the
/// other tiles lose what they paint in it, without a message.
#[test]
fn groups_of_a_cell_in_every_tile() {
    for (name, p, objects) in group_cells() {
        same_tiles(name, &p, &objects);
    }
}

/// `B` at `ca` = `CA` = 0.5 in a cell, solid and filled with another pattern: a file with neither
/// a group nor a mask. Catches the same loss in the implicit group of ISO 32000-2 §11.7.4.4.
///
#[test]
fn fill_stroke_of_a_cell_in_every_tile() {
    let half = "/ExtGState << /G << /ca 0.5 /CA 0.5 >> >>";
    let draw = "0 1 0 0 K 4 w 4 4 12 12 re B";
    same_tiles("solid", &pat(&format!("/G gs {C}{draw}")).res(half), &[]);
    let dots = pat(&format!("{C}0 0 3 3 re f"))
        .bbox("0 0 5 5")
        .step("5", "5");
    same_tiles(
        "filled with a pattern",
        &pat(&format!("/G gs /Pattern cs /Q scn {draw}"))
            .res(&format!("{half} /Pattern << /Q 5 0 R >>")),
        &[dots.object()],
    );
}

/// An opaque Normal group paints as the same form without `/Group`, on every lattice: negative
/// steps, overlapping tiles, a fractional step, a turn, a skew, each also in a cell of a cell.
/// Catches a group's frame without the tile's shift and one cut smaller than the tile.
#[test]
fn group_of_a_cell_paints_as_its_form() {
    let cell = pat("/Fm Do").res("/XObject << /Fm 5 0 R >>");
    let lattices = [
        cell.clone().step("-26", "-24"),
        cell.clone().step("13", "14"),
        cell.clone().step("23.4", "22.7").tt(2),
        cell.clone()
            .step("26", "24")
            .matrix("0.96 0.28 -0.28 0.96 3 1"),
        cell.step("26", "24").matrix("0.5 0 0.2 0.4 1 2"),
    ];
    let form = |group: &str| {
        common::stream(
            &format!("/Type /XObject /Subtype /Form /BBox [-90 -90 90 90] {group}"),
            format!("{K}-9 -9 90 90 re f {C}4 6 9 9 re f").as_bytes(),
        )
    };
    for (k, p) in lattices.iter().enumerate() {
        for nested in [false, true] {
            let page = |group: &str| {
                let (r, _) = own(&group_page(p, &[form(group)], nested), 72, false, false);
                common::plates_hash(&r)
            };
            assert_eq!(
                page("/Group << /S /Transparency >>"),
                page(""),
                "lattice {k}, nested {nested}"
            );
        }
    }
}

/// A DeviceGray image of `side` x `side` samples, no two neighbours alike.
fn gray_image(side: usize) -> Vec<u8> {
    let data: Vec<u8> = (0..side * side)
        .map(|i| (i % side * 37 + i / side * 91) as u8)
        .collect();
    common::stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceGray \
             /BitsPerComponent 8"
        ),
        &data,
    )
}

/// The images of a cell whose resources name transparency, used or not, also in a form of the cell,
/// lie as the same content on the page; without a sign (a `/BM` array is none), or in an opaque
/// cell of a transparent one, so by the standard, in the gs mode by the rule of the pattern
/// accumulator. Catches a cell placed by what is drawn in it, by its own ExtGStates alone, by the
/// outer cell, or by a soft mask around the pattern, and the fit of gs left by the standard.
///
#[test]
fn images_of_a_transparent_cell_lie_as_on_the_page() {
    const HALF: &str = "/ExtGState << /G << /ca 0.5 >> >>";
    let draw = "q 12.6 0 0 12.6 3.3 3.3 cm /I Do Q";
    let cell = |more: &str| pat(draw).res(&format!("/XObject << /I 5 0 R /Fm 6 0 R >> {more}"));
    // Reduced, enlarged.
    for (side, gs_mode) in [(40, false), (3, false), (40, true), (3, true)] {
        let hash = |page: &[u8]| common::plates_hash(&own(page, 72, gs_mode, false).0);
        let form = |res: &str| {
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 9 9]";
            common::stream(&format!("{dict} /Resources << {res} >>"), b"")
        };
        let page = |more: &str, inner: &str, nested: bool| {
            hash(&group_page(
                &cell(more),
                &[gray_image(side), form(inner)],
                nested,
            ))
        };
        let tiles: String = (0..50)
            .map(|i| format!("q 1 0 0 1 {} {} cm {draw} Q ", i % 10 * 20, i / 10 * 20))
            .collect();
        let names = format!("/XObject << /I 4 0 R >> {HALF}");
        let flat = hash(&pdf(&tiles, &names, &[gray_image(side)], (200, 100)));
        assert_eq!(page(HALF, "", false), flat, "{side}: an ExtGState");
        assert_eq!(
            page("", HALF, false),
            flat,
            "{side}: an ExtGState of a form"
        );
        assert_eq!(page(HALF, "", true), flat, "{side}: in an opaque cell");

        let opaque = page("", "", false);
        assert_eq!(
            opaque != flat,
            gs_mode,
            "{side}, gs mode {gs_mode}: an opaque cell"
        );
        let outer = pat("/Pattern cs /Q scn 0 0 20 20 re f")
            .res(&format!("/Pattern << /Q 6 0 R >> {HALF}"));
        let inner = pat(draw).res("/XObject << /I 5 0 R >>").object();
        let outer = hash(&group_page(&outer, &[gray_image(side), inner], false));
        assert_eq!(outer, opaque, "{side}: an opaque cell of a transparent one");

        // The pattern in a group under a soft mask that hides nothing: the cell decides still.
        let masked = |more: &str| {
            let group = |keys: &str, res: &str, content: &str| {
                let dict = "/Type /XObject /Subtype /Form /BBox [0 0 200 100]";
                let group = format!("/Group << /S /Transparency {keys} >>");
                let dict = format!("{dict} {group} /Resources << {res} >>");
                common::stream(&dict, content.as_bytes())
            };
            let objects = [
                cell(more).object(),
                gray_image(side),
                form(""),
                group("/CS /DeviceGray", "", "1 g 0 0 200 100 re f"),
                group(
                    "",
                    "/Pattern << /P 4 0 R >>",
                    "/Pattern cs /P scn 0 0 200 100 re f",
                ),
            ];
            let names = "/ExtGState << /M << /SMask << /S /Luminosity /G 7 0 R >> >> >> \
                         /XObject << /Z 8 0 R >>";
            hash(&pdf("/M gs /Z Do", names, &objects, (200, 100)))
        };
        assert_eq!(masked(HALF), flat, "{side}: under a mask outside");
        assert_eq!(masked(""), opaque, "{side}: opaque, under a mask outside");
        let array = "/ExtGState << /G << /BM [/Multiply] >> >>";
        assert_eq!(masked(array), opaque, "{side}: a /BM array, under a mask");
    }
}

/// An image of 14 x 14 pt at whole points of a cell, under a soft mask set in it, paints at 72 ppi
/// those 14 x 14 px and no row or column beside them, on a CMYK device and on an RGB one, though
/// the cell's scale puts the edges just before a whole pixel (ISO 32000-2, 10.7.4; gs fits the
/// image and on RGB paints a row and a column more, measure `s243_img`, `usm_i`). So does the gs
/// mode on a CMYK device, where gs cuts the fitted image to its box. Catches a fit left in a cell
/// that sets the mask, and that cut lost.
#[test]
fn image_under_a_mask_of_a_cell_keeps_its_pixels() {
    let mask = common::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.5 g 0 0 20 20 re f",
    );
    let cell = pat("/G gs q 14 0 0 14 3 3 cm /I Do Q").res(
        "/XObject << /I 5 0 R >> /ExtGState << /G << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
    );
    let page = group_page(&cell, &[gray_image(3), mask], false);
    // The plate that shows the paint and its value without paint.
    let rgb = common::robust::on_device(&options(), ifpdf_render::Process::Rgb);
    let mut gs = options();
    gs.gs_mode = true;
    for (options, plate, blank) in [(options(), 3, 0), (rgb, 0, 255), (gs, 3, 0)] {
        let r = on_options(&page, &options);
        let gsref::Samples::U8(ink) = &r.plates[plate].ink else {
            panic!("8 bits");
        };
        for (i, &ink) in ink.iter().enumerate() {
            let (x, y) = (i % 200 % 20, i / 200 % 20);
            let inside = (3..17).contains(&x) && (3..17).contains(&y);
            let at = (plate, options.gs_mode, i % 200, i / 200);
            assert_eq!(ink != blank, inside, "{at:?}");
        }
    }
}

/// An image from 3.6 to 32.4 pt under a soft mask of the state, in a group form under it or in the
/// content of a mask paints at 72 ppi the pixels whose centres lie inside it (ISO 32000-2, 10.7.4):
/// columns and rows 4 to 31, not 3 to 32 as fitted to whole pixels. So does its `/Mask` stream, and
/// a stencil mask of one sample, painted with a tiling pattern too; that one also after the `Q` of
/// an object that used the mask of the state, which stays (8.4.2, 11.6.4.3; noted). After an
/// `/SMask /None` it lies so as well, as on a page without a mask. In the gs mode, where that `Q`
/// loses the mask, it is fitted. Catches a fit left in one of these places.
///
#[test]
fn images_under_a_state_mask_lie_by_their_centres() {
    let image = |keys: &str, side: usize, data: &[u8]| {
        let dict = format!("/Type /XObject /Subtype /Image /Width {side} /Height {side} {keys}");
        common::stream(&dict, data)
    };
    let gray = "/ColorSpace /DeviceGray /BitsPerComponent 8";
    let stencil = "/ImageMask true /BitsPerComponent 1";
    // Every sample paints, in the plate of black and in the content of a mask.
    let samples = [40, 90, 140, 190, 60, 110, 160, 210, 80];
    let names = "/XObject << /I 5 0 R /M 6 0 R /S 7 0 R /Z 10 0 R >> /Pattern << /P 4 0 R >>";
    let page = |draw: &str, place: &str| {
        let draw = format!("q 28.8 0 0 28.8 3.6 3.6 cm {draw} Do Q");
        let group = |space: &str, res: &str, content: &str| {
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 36 36] /Group << /S /Transparency";
            let dict = format!("{dict} {space} >> /Resources << {res} >>");
            common::stream(&dict, content.as_bytes())
        };
        let objects = [
            pat("0 g 0 0 20 20 re f").object(),
            image(gray, 3, &samples),
            image(&format!("{gray} /Mask 8 0 R"), 3, &samples),
            image(stencil, 1, &[0]),
            image(stencil, 2, &[0, 0]),
            group("/CS /DeviceGray", "", "1 g 0 0 36 36 re f"),
            group("", names, &draw),
            group("/CS /DeviceGray", names, &format!("1 g {draw}")),
        ];
        let content = match place {
            "group" => "/G gs /Z Do".into(),
            "mask" => "/C gs 0 g 0 0 36 36 re f".into(),
            "after Q" => format!("/G gs q 1 g 0 0 1 1 re f Q {draw}"),
            "none" => format!("/G gs q 1 g 0 0 1 1 re f Q /N gs {draw}"),
            _ => format!("/G gs {draw}"),
        };
        let mask = |group: u32| format!("<< /SMask << /S /Luminosity /G {group} 0 R >> >>");
        let none = "/N << /SMask /None >>";
        let states = format!("/ExtGState << /G {} /C {} {none} >>", mask(9), mask(11));
        pdf(&content, &format!("{names} {states}"), &objects, (36, 36))
    };
    let mut gs = options();
    gs.gs_mode = true;
    for (draw, place, options, side) in [
        ("/I", "page", options(), 4..32),
        ("/I", "group", options(), 4..32),
        ("/I", "mask", options(), 4..32),
        ("/M", "group", options(), 4..32),
        ("/S", "page", options(), 4..32),
        ("/S", "group", options(), 4..32),
        ("/S", "mask", options(), 4..32),
        ("/Pattern cs /P scn /S", "page", options(), 4..32),
        ("/Pattern cs /P scn /S", "after Q", options(), 4..32),
        ("/Pattern cs /P scn /S", "after Q", gs, 3..33),
        ("/Pattern cs /P scn /S", "none", options(), 4..32),
    ] {
        let (r, warnings) = with_warnings(&page(draw, place), &options);
        assert_eq!(
            warnings.iter().any(|w| w.contains("§8.4.2, §11.6.4.3")),
            place == "after Q" && !options.gs_mode,
            "{draw}, {place}: {warnings:?}"
        );
        let gsref::Samples::U8(black) = &r.plates[3].ink else {
            panic!("8 bits");
        };
        for (i, &ink) in black.iter().enumerate() {
            let (x, y) = (i % 36, i / 36);
            let inside = side.contains(&x) && side.contains(&y);
            assert_eq!(ink != 0, inside, "{draw}, {place}: {x}, {y}");
        }
    }
}

/// The options of [`own`] at 72 ppi.
fn options() -> ifpdf_render::Options {
    let mut options = ifpdf_render::Options::new(72);
    options.profiles = common::Set::Gsref.render();
    options
}

fn on_options(pdf: &[u8], options: &ifpdf_render::Options) -> gsref::Rendered {
    with_warnings(pdf, options).0
}

/// The render and the texts of its warnings.
fn with_warnings(pdf: &[u8], options: &ifpdf_render::Options) -> (gsref::Rendered, Vec<String>) {
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let r = ifpdf_render::render(&doc, &page, options).expect("own render");
    let warnings = r.warnings.iter().map(|w| w.text.to_string()).collect();
    (common::to_gsref(&r.plates), warnings)
}

/// A soft mask around the pattern, of the state or of a group it lies in, reaches the images of the
/// cell in two cases in gs. A cell with a blend mode among its signs keeps an image that is not
/// reduced where an opaque cell has it, a stencil mask on a composite device only; a mode after
/// another sign of the same sub-dictionary does not count. An opaque cell places an image with a
/// `/Mask` stream as gs does on the page under that mask, reduced too in a group under it, but not
/// under the mask of an outer cell. The engine follows both in the gs mode; by the standard all lie
/// by the pixel centres, as on the page. Catches a blend mode taken for any other sign, and the
/// reverse, and the fit of gs left.
#[test]
fn images_of_a_cell_under_a_mask_around_the_pattern() {
    const BLEND: &str = "/G << /BM /Multiply >>";
    const AFTER: &str = "/F << /ca 0.5 >> /G << /BM /Multiply >>";
    // An image, a stencil mask of one sample: each where a fit to the grid changes its pixels.
    let (wide, narrow) = ("q 12.6 0 0 12.6 3.3 3.3", "q 12.2 0 0 12.2 3.6 3.6");
    let plates = options();
    let mut composite = options();
    composite.contone_samples = true;
    let (mut gs, mut gs_composite) = (options(), composite.clone());
    (gs.gs_mode, gs_composite.gs_mode) = (true, true);
    // The cell with `signs`, or without them its content in tiles on the page: as it is, under a
    // mask that hides nothing (`M`), in a group form under it (`Z`); in an outer cell as it is (`o`)
    // and under the mask (`O`).
    let build = |how: char, signs: Option<&str>, place: &str, image: &[u8]| {
        let draw = format!("{place} cm /I Do Q");
        let tiles: String = (0..50)
            .map(|i| format!("q 1 0 0 1 {} {} cm {draw} Q ", i % 10 * 20, i / 10 * 20))
            .collect();
        let content = signs.map_or(&*tiles, |_| "/Pattern cs /P scn 0 0 200 100 re f");
        let signs = signs.unwrap_or_default();
        let group = |keys: &str, res: &str, content: &str| {
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 200 100]";
            let group = format!("/Group << /S /Transparency {keys} >>");
            let dict = format!("{dict} {group} /Resources << {res} >>");
            common::stream(&dict, content.as_bytes())
        };
        let cell = pat(&draw).res(&format!("/XObject << /I 5 0 R >> /ExtGState << {signs} >>"));
        let names = "/Pattern << /P 4 0 R >> /XObject << /I 5 0 R >>";
        let stream = "/Type /XObject /Subtype /Image /ImageMask true /Width 8 /Height 8 \
                      /BitsPerComponent 1";
        let objects = [
            cell.object(),
            image.to_vec(),
            group("/CS /DeviceGray", "", "1 g 0 0 200 100 re f"),
            group("", names, content),
            common::stream(stream, &[0xB5, 0x6A, 0xD3, 0x2C, 0x97, 0x5E, 0x69, 0xF0]),
            pat(content)
                .bbox("0 0 200 100")
                .step("200", "100")
                .res(names)
                .object(),
        ];
        let names = "/Pattern << /P 4 0 R /O 9 0 R >> /XObject << /I 5 0 R /Z 7 0 R >> /ExtGState \
                     << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
        let outer = "/Pattern cs /O scn 0 0 200 100 re f";
        let content = match how {
            'M' => format!("/M gs {content}"),
            'Z' => "/M gs /Z Do".into(),
            'o' => outer.into(),
            'O' => format!("/M gs {outer}"),
            _ => content.into(),
        };
        pdf(&content, names, &objects, (200, 100))
    };
    let page = |how: char, signs: Option<&str>, place: &str, image: &[u8], options: &_| {
        common::plates_hash(&on_options(&build(how, signs, place, image), options))
    };
    // Whether the page has the record of an image a cell lays by the pixel centres.
    let noted = |how: char, signs: Option<&str>, place: &str, image: &[u8]| {
        let (_, standard) = own_with(
            &build(how, signs, place, image),
            false,
            ifpdf_render::Rollback::default(),
        );
        standard
            .iter()
            .any(|t| t.contains("in a tiling pattern cell an image"))
    };
    let stencil = common::stream(
        "/Type /XObject /Subtype /Image /ImageMask true /Width 1 /Height 1 /BitsPerComponent 1",
        &[0],
    );
    // `kept`: gs keeps the accumulator's place, and so does the gs mode: an image that is not
    // reduced, a stencil mask on a composite device.
    for (what, image, place, options, kept) in [
        ("enlarged", &gray_image(3), wide, &plates, false),
        ("reduced", &gray_image(40), wide, &plates, false),
        ("stencil", &stencil, narrow, &plates, false),
        ("stencil, composite", &stencil, narrow, &composite, false),
        ("enlarged", &gray_image(3), wide, &gs, true),
        ("reduced", &gray_image(40), wide, &gs, false),
        ("stencil", &stencil, narrow, &gs, false),
        ("stencil, composite", &stencil, narrow, &gs_composite, true),
    ] {
        let what = format!("{what}, gs mode {}", options.gs_mode);
        let page = |how: char, signs: Option<&str>| page(how, signs, place, image, options);
        let (flat, opaque) = (page(' ', None), page(' ', Some("")));
        assert_eq!(opaque != flat, options.gs_mode, "{what}: an opaque cell");
        for how in ['M', 'Z'] {
            let placed = if kept { &opaque } else { &flat };
            assert_eq!(&page(how, Some(BLEND)), placed, "{what}, {how}");
            assert_eq!(page(how, Some(AFTER)), flat, "{what}, {how}: after");
        }
        assert_eq!(page(' ', Some(BLEND)), flat, "{what}: no mask");
        // The record only where the place of gs gives other pixels: in an opaque cell and under the
        // mask for the enlarged image, without a sign alone for the reduced one, and with one for
        // the stencil mask, which gs fits there and not in an opaque cell.
        if !options.gs_mode {
            let stencil = what.starts_with("stencil");
            let records = [
                (' ', "", !stencil),
                (' ', BLEND, stencil),
                ('M', BLEND, stencil || what.starts_with("enlarged")),
            ];
            for (how, signs, record) in records {
                let noted = noted(how, Some(signs), place, image);
                assert_eq!(noted, record, "{what}, {how:?} {signs}: record");
            }
        }
    }
    for side in [3, 40] {
        let dict = format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Mask 8 0 R"
        );
        let data: Vec<u8> = (0..side * side)
            .map(|i| (i % side * 37 + i / side * 91) as u8)
            .collect();
        let image = common::stream(&dict, &data);
        // By the pixel centres in an opaque cell, under a mask around the pattern or not, reduced
        // or not (ISO 32000-2, 10.7.4): as the content in tiles on the page.
        let flat = page(' ', None, wide, &image, &plates);
        for (how, signs) in [(' ', ""), ('M', ""), ('Z', ""), ('O', ""), ('M', BLEND)] {
            assert_eq!(
                page(how, Some(signs), wide, &image, &plates),
                flat,
                "{side}, {how:?} {signs}: a /Mask stream"
            );
        }
        assert!(noted(' ', Some(""), wide, &image), "{side}: record");
        // The gs mode fits it as gs does on the page under the mask, not under the mask of an
        // outer cell; reduced, only in a group under the mask (under a mask of the state gs draws
        // it, the gs mode refuses it).
        let fitted = page('Z', None, wide, &image, &gs);
        let hows = if side == 3 { "MZ" } else { "Z" };
        for how in hows.chars() {
            assert_eq!(
                page(how, Some(""), wide, &image, &gs),
                fitted,
                "gs mode {side}, {how}"
            );
        }
        if side == 3 {
            let outer = page('o', Some(""), wide, &image, &gs);
            assert_eq!(
                page('O', Some(""), wide, &image, &gs),
                outer,
                "gs mode: an outer cell"
            );
        }
    }
}

/// The sign of a cell is the answer of a walk of its own that counts from 0, and one over
/// `Limits::items` finds none: not an error, and not an answer that depends on the cells drawn
/// before. A `/Resources` dictionary is read once in a walk, through however many patterns. The
/// page names a sign first, so its own walk ends at once. What the walks read, also past the limit,
/// is work of the page: `Limits::work` ends a page of endless walks. Catches the limit summed over
/// the cells, a refusal by it, the dictionary read anew for every pattern that shares it, and walks
/// that no limit bounds. In the gs mode, where the sign moves the image.
#[test]
fn sign_of_a_cell_is_found_within_its_own_limit() {
    let place = "q 12.6 0 0 12.6 3.3 3.3 cm /I Do Q";
    // The patterns `/P` and `/Q` with a dictionary each, the same in all but its number: 100 images,
    // 40 patterns, then a Type 3 font that names `/ca 0.5`. The 40 patterns name the dictionary
    // (`shared`), or each the images: then a walk reads about 4,800 items, the run 2,000.
    // With `few` the dictionary has the image and the font alone.
    let render = |shared: bool, few: bool, items: usize, work: u64| {
        let tile = |resources: &str| {
            let dict = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20]";
            let dict = format!("{dict} /XStep 20 /YStep 20 /Resources {resources}");
            common::stream(&dict, place.as_bytes())
        };
        let names = |what: &str, from: usize, count: usize| -> String {
            (0..count)
                .map(|i| format!("/{what}{i} {} 0 R ", from + i))
                .collect()
        };
        let (xobjects, patterns) = if few { (0, 0) } else { (100, 40) };
        let dictionary = format!(
            "<< /XObject 10 0 R /Pattern << {} >> /Font << /T 9 0 R >> >>",
            names("P", 11, patterns)
        );
        let mut objects = vec![
            gray_image(3),
            tile("7 0 R"),
            tile("8 0 R"),
            dictionary.clone().into_bytes(),
            dictionary.into_bytes(),
            b"<< /Type /Font /Subtype /Type3 /Resources << /ExtGState << /G << /ca 0.5 >> >> >> >>"
                .to_vec(),
            format!("<< /I 4 0 R {} >>", names("A", 51, xobjects)).into_bytes(),
        ];
        let more = if shared {
            "7 0 R"
        } else {
            "<< /XObject 10 0 R >>"
        };
        objects.extend((0..40).map(|_| tile(more)));
        objects.extend((0..100).map(|_| common::stream("/Subtype /Image", b"")));
        let page = pdf(
            "/Pattern cs /P scn 0 0 100 100 re f /Q scn 100 0 100 100 re f",
            "/Pattern << /P 5 0 R /Q 6 0 R >> /ExtGState << /G << /ca 0.5 >> >>",
            &objects,
            (200, 100),
        );
        let mut options = options();
        options.gs_mode = true;
        options.content.items = items;
        options.limits.work = work;
        let doc = common::open(&page);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let (r, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        let hash = r.map(|r| common::plates_hash(&common::to_gsref(&r.plates)));
        (hash, spent.work)
    };
    let (items, work) = (options().content.items, options().limits.work);
    let page = |shared: bool, items: usize| render(shared, false, items, work).0.expect("drawn");
    let placed = page(false, items);
    assert_eq!(page(false, 6000), placed, "two cells within the limit");
    assert_eq!(page(true, 3000), placed, "a dictionary that names itself");
    let opaque = page(false, 3000);
    assert_ne!(opaque, placed, "a walk over the limit finds no sign");

    let (hash, spent) = render(false, true, items, work);
    assert_eq!(hash.expect("drawn"), placed, "the same page, few names");
    for items in [items, 3000] {
        let (r, _) = render(false, false, items, spent + 1000);
        let limited = matches!(r, Err(ifpdf_render::Error::Limit { what: "work", .. }));
        assert!(limited, "{items}: the walks are work of the page");
    }
}

/// The spent of a page whose pattern `p` (its objects from 5) is laid in 800 tiles of 5 px.
fn spent_of_tiles(p: Pat, objects: &[Vec<u8>]) -> ifpdf_render::Spent {
    let page = group_page(&p.matrix("0.25 0 0 0.25 0 0"), objects, false);
    let doc = common::open(&page);
    let page = doc.page(1).expect("page").expect("the page can be read");
    let r = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72));
    r.expect("own render").spent
}

/// A group whose `/BBox` is far over the cell costs the page what the group of the cell's size
/// costs, however many tiles there are. Catches a frame not cut to the tile: the compositor then
/// walks the rows of the page for every tile.
#[test]
fn group_of_a_cell_costs_its_tile() {
    let spent = |bbox: &str| {
        let form = common::stream(
            &format!("/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency >>"),
            format!("{K}3 2 12 15 re f").as_bytes(),
        );
        let p = pat("/Fm Do").res("/XObject << /Fm 5 0 R >>");
        spent_of_tiles(p, &[form])
    };
    assert_eq!(spent("-900 -900 900 900"), spent("0 0 20 20"));
}

/// The knockout groups of the text of a cell (`TK` true at `ca` 0.5) add less work than the page
/// takes without them (`TK` false opens none): each is a tile, all of them the painted area once.
/// Catches a group on the frame of the page in every tile.
#[test]
fn text_group_of_a_cell_costs_its_tile() {
    let pixels = |knockout: bool| {
        let p = pat(&format!("/G gs {K}BT /F 20 Tf 2 3 Td (H) Tj ET")).res(&format!(
            "/ExtGState << /G << /ca 0.5 /TK {knockout} >> >> \
             /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"
        ));
        spent_of_tiles(p, &[]).pixels
    };
    let (with, without) = (pixels(true), pixels(false));
    assert!(
        without < with && with < 2 * without,
        "{with} with the groups, {without} without"
    );
}

// ---------------------------------------------------------------- A10, A11

/// A10 pages: by the pixel-writing path: (an A3 scene, the rollback `tiling_raster_off`). Tiles one
/// by one without the compositor and in a group, acceleration (with overlap and a step smaller than
/// a pixel), an uncoloured pattern, a stroke, text; the repeated cell on a turned lattice, without
/// and with the compositor.
const A10: [(&str, bool); 10] = [
    ("grid_tt1@72", true),
    ("grid_tt1@72", false),
    ("ovl_tt2@300", false),
    ("fine_tt2@72", false),
    ("cmp_nov_ca@72", false),
    ("pt2_cmyk@72", false),
    ("stroke@72", false),
    ("text_tr0@72", false),
    ("turned_tt2", false),
    ("turned_ca", false),
];

fn scene(name: &str) -> Case {
    all()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no scene {name}"))
}

fn scene_options(ppi: u32, sixteen: bool, raster_off: bool) -> ifpdf_render::Options {
    // Compared with gs: explicit `bpc: true`.
    let mut options = common::gs_options(ppi);
    options.profiles = common::Set::Gsref.render();
    options.rollback.tiling_raster_off = raster_off;
    if sixteen {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    options
}

/// The plates and `Spent` without `memory`.
fn view(r: &ifpdf_render::Rendered) -> (String, String) {
    let mut spent = r.spent;
    spent.memory = 0;
    (
        common::plates_hash(&common::to_gsref_psd(&r.plates)),
        format!("{spent:?} {:?}", r.content),
    )
}

/// A10: strips of 1, 2, 3, 7, 64 rows, threads, passes (`common::A2::Full`) and strips at 18
/// threads: the plates and `Spent` (without `memory`) are the same as with one strip; the strip
/// boundary passes both inside the sample raster and along the tile seam.
#[test]
fn a10_bands() {
    for (name, raster_off) in A10 {
        let sample = sample_scenes().into_iter().find(|s| s.0 == name);
        let (pdf, ppi) = sample.map_or_else(
            || {
                let case = scene(name);
                (case.pdf, case.ppi)
            },
            |(_, pdf, ppi)| (pdf, ppi),
        );
        let doc = common::open(&pdf);
        let page = doc.page(1).expect("page").expect("the page can be read");
        for sixteen in [false, true] {
            let options = scene_options(ppi, sixteen, raster_off);
            let one = common::render_with(&doc, &page, &options, common::A2::Full)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let want = view(&one);
            for (rows, threads) in [(1, 18), (3, 18), (7, 18), (2, 1)] {
                let mut banded = options.clone();
                banded.band_rows = rows;
                banded.threads = threads;
                let got = ifpdf_render::render(&doc, &page, &banded).expect("bands");
                assert_eq!(
                    view(&got),
                    want,
                    "{name} {sixteen}: bands {rows}, threads {threads}"
                );
            }
        }
    }
}

/// A11 (determinism): three scenes (acceleration, tiles one by one in a group, text): two processes
/// give the same plates (the hash of this process is `PDFE_TILING_A11` or the test output),
/// `threads` 1 and 18 byte for byte.
#[test]
fn a11_determinism() {
    let mut line = String::new();
    for name in ["ovl_tt2@300", "cmp_nov_ca@72", "text_tr0@72"] {
        let case = scene(name);
        let doc = common::open(&case.pdf);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let mut options = scene_options(case.ppi, false, false);
        options.threads = 1;
        options.band_rows = 5;
        let one = ifpdf_render::render(&doc, &page, &options).expect("render");
        options.threads = 18;
        let many = ifpdf_render::render(&doc, &page, &options).expect("render");
        assert_eq!(view(&one), view(&many), "{name}: threads 1 and 18");
        line.push_str(&format!("{name} {} ", view(&one).0));
    }
    eprintln!("A11: {line}");
    if let Ok(want) = std::env::var("PDFE_TILING_A11") {
        assert_eq!(line.trim(), want.trim(), "A11: another process");
    }
}
