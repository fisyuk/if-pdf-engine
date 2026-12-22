//! Pages of the `blend.` rows (brief S1-263 P4-5): a fill and stroke by one operator under `/BM
//! /CompatibleOverprint`, a name none of ISO 32000-2 Tables 134 and 135 holds (11.6.3), drawn as
//! its fill, then its stroke, with the 11.6.3 note (`co_b` of
//! `docs/tasks/S1-263/method/p3_pages.py`, on the table's square).

use crate::{Objs, Page, common::stream, page};

/// `blend.compat.b`: `B` with a cyan fill and a magenta `4 w` stroke under `/BM
/// /CompatibleOverprint`; the stroke's outer edge is the square 2…14 pt.
///
/// S1-295 item 10: `mask.nog.stroke` — `/SMask` without `/G` with `CA != ca` strokes with `CA`
/// (Table 57) in default mode and emits `pdf.by_standard`; twin `mask.nog.twin_stroke` has no
/// `/SMask`.
///
/// S1-295 item 11: an isolated group with only a `ca 0` fill inside a knockout group knocks out to
/// the initial backdrop (`blend.ko.twin_bd`, §11.4.6): painted at `ca 0.5` (`blend.ko.iso_ca0`), where
/// gs keeps the pixel before it, and at `ca 1` (`blend.ko.iso_ca0_ca1`), where gs does the same, so
/// there is no note (measure `m6_ko_ca0`).
///
/// S1-295 item 12: a soft mask first used under `q … Q` holds for the next object
/// (`mask.q.stay`, §8.4.2, §11.6.4.3); its twin has the same objects without that `q … Q`. gs loses
/// the mask at the `Q` (measurement S1-20, rule 2).
pub fn pages() -> Vec<Page> {
    vec![
        page(
            "blend.compat.b".into(),
            "/ExtGState << /X << /BM /CompatibleOverprint >> >>",
            b"/X gs 1 0 0 0 k 0 1 0 0 K 4 w 4 4 8 8 re B",
            Objs::default(),
            "",
        ),
        page(
            "mask.nog.stroke".into(),
            "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity >> /CA 0.5 /ca 1 >> >>",
            b"/GS gs 0 1 0 0 K 4 w 2 8 m 14 8 l S",
            Objs::default(),
            "",
        ),
        page(
            "mask.nog.twin_stroke".into(),
            "/ExtGState << /GS << /CA 0.5 /ca 1 >> >>",
            b"/GS gs 0 1 0 0 K 4 w 2 8 m 14 8 l S",
            Objs::default(),
            "",
        ),
        ko_iso_page("blend.ko.iso_ca0", "/ca 0", Some("/ca 0.5")),
        ko_iso_page("blend.ko.iso_ca0_ca1", "/ca 0", None),
        page(
            "blend.ko.twin_bd".into(),
            "",
            b"1 0 0 0 k 0 0 16 16 re f 0 1 0 0 k 2 2 12 2 re f 2 12 12 2 re f 2 4 2 8 re f 12 4 2 8 re f",
            Objs::default(),
            "",
        ),
        mask_page("mask.q.stay", UNDER_Q),
        mask_page(
            "mask.q.twin",
            b"/GS gs 1 0 0 0 k 2 2 5 12 re f 0 1 0 0 k 8 2 6 12 re f",
        ),
    ]
}

/// A cyan page, a magenta box in a knockout group and over it an isolated group, painted under the
/// graphics state entries `state`, with a fill under the entries `fill`.
fn ko_iso_page(cell: &str, fill: &str, state: Option<&str>) -> Page {
    let mut o = Objs::default();
    let inner = o.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency /I true >> \
             /Resources << /ExtGState << /A0 << {fill} >> >> >>"
        ),
        b"0 0 1 0 k /A0 gs 4 4 8 8 re f",
    ));
    let (state, op) = match state {
        Some(entries) => (format!("/ExtGState << /A << {entries} >> >>"), "/A gs "),
        None => (String::new(), ""),
    };
    let outer = o.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency /K true >> \
             /Resources << /XObject << /FmI {inner} >> {state} >>"
        ),
        format!("0 1 0 0 k 2 2 12 12 re f {op}/FmI Do").as_bytes(),
    ));
    page(
        cell.into(),
        &format!("/XObject << /FmK {outer} >>"),
        b"1 0 0 0 k 0 0 16 16 re f /FmK Do",
        o,
        "",
    )
}

/// A cyan box under the state mask in `q … Q`, a magenta one under the same state after it.
const UNDER_Q: &[u8] = b"/GS gs q 1 0 0 0 k 2 2 5 12 re f Q 0 1 0 0 k 8 2 6 12 re f";

/// The page of `content` with `/GS`, a luminosity soft mask of 0.5, and `/N`, `/SMask /None`.
fn mask_page(cell: &str, content: &[u8]) -> Page {
    let mut o = Objs::default();
    let group = o.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.5 g 0 0 16 16 re f",
    ));
    let res = format!(
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity /G {group} >> >> \
         /N << /SMask /None >> >>"
    );
    page(cell.into(), &res, content, o, "")
}

/// S1-295 item 11: under `/AIS true` the alpha of the isolated group is its shape, and the default
/// mode keeps the gs reading of opacity 0, with no note, in both depths. Without `/AIS` the same
/// page tells the modes apart. ISO 32000-2, 11.4.6 asks for a partial knockout under `/AIS true`:
/// a known departure, so it is not a cell of the table. The fill takes `/AIS false`: a group
/// inherits `/AIS` (11.6.6 resets only the blend mode, the constants and the mask), and under
/// `/AIS true` the fill would have shape 0 and never reach the rule.
#[test]
fn ko_iso_ca0_ais_as_gs() {
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let run = |state: &str, gs_mode: bool| {
            let mut options = crate::options(crate::Target::Plates);
            options.bits = bits;
            options.gs_mode = gs_mode;
            let pdf = ko_iso_page("blend.ko.iso_ca0_ais", "/ca 0 /AIS false", Some(state)).pdf;
            crate::run(&pdf, &options).expect("the page renders")
        };
        let shape = "/AIS true /ca 0.5";
        let (standard, gs) = (run(shape, false), run(shape, true));
        assert_eq!(standard.planes, gs.planes, "{bits:?}");
        assert_eq!(standard.warnings, gs.warnings, "{bits:?}");
        let opacity = "/ca 0.5";
        assert_ne!(
            run(opacity, false).planes,
            run(opacity, true).planes,
            "{bits:?}"
        );
    }
}

/// S1-295 item 12: under `gs_mode` the mask of `mask.q.stay` is lost at the `Q`, as in gs
/// (measurement S1-20, rule 2): the magenta box paints as after `/SMask /None`, with no note.
#[test]
fn mask_after_q_gs_mode() {
    let mut options = crate::options(crate::Target::Plates);
    options.gs_mode = true;
    let run = |content: &[u8]| {
        crate::run(&mask_page("mask.q.gs", content).pdf, &options).expect("the page renders")
    };
    let lost = run(UNDER_Q);
    let none = run(b"/GS gs q 1 0 0 0 k 2 2 5 12 re f Q /N gs 0 1 0 0 k 8 2 6 12 re f");
    assert_eq!(lost.planes, none.planes);
    assert_eq!(lost.warnings, none.warnings);
}

/// S1-295 item 10: `/SMask /None` and `Q` clear `mask_no_g` (no `pdf.by_standard`); prepared-page
/// windowed `render_rows` preserves `mask_no_g`; `gs_mode` paints `mask.nog.stroke` and `B`
/// fill-and-stroke with `ca`.
#[test]
fn mask_nog_cleared_and_gs_mode() {
    let nog_pdf = page(
        "nog".into(),
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity >> /CA 0.5 /ca 1 >> >>",
        b"/GS gs 0 1 0 0 K 4 w 2 8 m 14 8 l S",
        Objs::default(),
        "",
    )
    .pdf;
    let cleared_none = page(
        "mask.nog.cleared".into(),
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity >> >> \
         /C << /SMask /None /CA 0.5 /ca 1 >> >>",
        b"/GS gs /C gs 0 1 0 0 K 4 w 2 8 m 14 8 l S",
        Objs::default(),
        "",
    )
    .pdf;
    let cleared_q = page(
        "mask.nog.cleared_q".into(),
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity >> >> \
         /C << /CA 0.5 /ca 1 >> >>",
        b"q /GS gs Q /C gs 0 1 0 0 K 4 w 2 8 m 14 8 l S",
        Objs::default(),
        "",
    )
    .pdf;
    let ca1_twin = page(
        "ca1".into(),
        "/ExtGState << /GS << /CA 1 /ca 1 >> >>",
        b"/GS gs 0 1 0 0 K 4 w 2 8 m 14 8 l S",
        Objs::default(),
        "",
    )
    .pdf;
    let b_nog = page(
        "b_nog".into(),
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity >> /CA 0.5 /ca 1 >> >>",
        b"/GS gs 0 0 0 0 k 0 1 0 0 K 4 w 2 2 12 12 re B",
        Objs::default(),
        "",
    )
    .pdf;
    let b_ca1 = page(
        "b_ca1".into(),
        "/ExtGState << /GS << /CA 1 /ca 1 >> >>",
        b"/GS gs 0 0 0 0 k 0 1 0 0 K 4 w 2 2 12 12 re B",
        Objs::default(),
        "",
    )
    .pdf;

    let std_opts = crate::options(crate::Target::Plates);
    let mut gs_opts = crate::options(crate::Target::Plates);
    gs_opts.gs_mode = true;

    for cleared in [&cleared_none, &cleared_q] {
        let out = crate::run(cleared, &std_opts).expect("cleared");
        assert!(
            !out.warnings
                .iter()
                .any(|(c, t)| *c == ifpdf_content::BY_STANDARD && t.contains("Table 57")),
            "mask_no_g leaked across /None or Q: {:?}",
            out.warnings
        );
        let gs_cleared = crate::run(cleared, &gs_opts).expect("gs cleared");
        assert!(
            !gs_cleared
                .warnings
                .iter()
                .any(|(c, t)| *c == ifpdf_content::BY_STANDARD && t.contains("Table 57")),
            "mask_no_g leaked into gs_mode across /None or Q: {:?}",
            gs_cleared.warnings
        );
    }

    // Windowed replay (`render_rows` with `pass_rows`) preserves `mask_no_g` via `GStateOwned`.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(nog_pdf.clone()),
        &ifpdf_model::Limits::default(),
    )
    .expect("open");
    let pg = doc.page(1).expect("page 1").expect("some page");
    let full = ifpdf_render::render(&doc, &pg, &std_opts).expect("full");
    let mut band_opts = std_opts.clone();
    band_opts.pass_rows = 4;
    let mut got_bands: Vec<u8> = Vec::new();
    let band = ifpdf_render::render_rows(&doc, &pg, &band_opts, &mut |_y0, part| {
        if let ifpdf_render::Samples::U8(bytes) = &part.planes[1].samples {
            got_bands.extend_from_slice(bytes);
        }
        Ok(())
    })
    .expect("band");
    let ifpdf_render::Samples::U8(full_m) = &full.plates.planes[1].samples else {
        panic!("expected U8 magenta plane");
    };
    assert_eq!(full_m, &got_bands);
    assert!(
        band.warnings
            .iter()
            .any(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains("Table 57")),
        "render_rows lost mask_no_g note: {:?}",
        band.warnings
    );

    // `gs_mode` paints both plain `S` and `B` with `ca` (= 1.0).
    let gs_nog = crate::run(&nog_pdf, &gs_opts).expect("gs nog");
    let gs_ca1 = crate::run(&ca1_twin, &gs_opts).expect("gs ca1");
    assert_eq!(gs_nog.planes, gs_ca1.planes);
    let gs_b_nog = crate::run(&b_nog, &gs_opts).expect("gs b nog");
    let gs_b_ca1 = crate::run(&b_ca1, &gs_opts).expect("gs b ca1");
    assert_eq!(gs_b_nog.planes, gs_b_ca1.planes);
}
