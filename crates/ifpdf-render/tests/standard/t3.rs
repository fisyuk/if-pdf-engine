//! Pages of the `t3.` rows (brief S1-263 P3-4): a `d1` Type 3 glyph is executed only for its
//! shape, the union of its fills and image masks painted once with the show's fill (ISO 32000-2
//! 9.6.4), here an axial shading pattern or a solid cyan (`t3_d1_*`, `pd_d1_*` of
//! `docs/tasks/S1-263/method/p3_pages.py`). The glyph is 10 by 10 units, shown at 12 pt from
//! (2, 2): the square of [`crate::SQUARE`]. The opaque pages hold no `/ExtGState`, so `Plates`
//! draws without the compositor (the glyph not collected) and `Rgb` with it (collected).

use crate::common::stream;
use crate::{Objs, Page, page};

/// The fill of the whole glyph.
const FILL: &[u8] = b"0 0 10 10 re f";

/// The image mask over the whole glyph (all samples 0: painted).
const MASK: &[u8] = b"q 10 0 0 10 0 0 cm BI /IM true /W 2 /H 2 /BPC 1 ID \x00\x00\nEI Q";

/// The head of a `d1` glyph (the cache collects it under the compositor) and of a `d0` one.
const D1: &str = "10 0 0 0 10 10 d1 ";
const D0: &str = "10 0 d0 ";

/// The page showing the glyph `proc` with the fill `paint` (`/P` is the shading pattern), under
/// `/ca 0.5` where `ca`.
fn glyph(cell: &str, proc: &[u8], paint: &str, ca: bool) -> Page {
    let ext = if ca { "/ca 0.5" } else { "" };
    shown(cell, D1, proc, "", paint, ext)
}

/// The page showing the glyph of `head` and `proc`, whose resources are `res`, with `paint`
/// (`/P` is the shading pattern), under the `/ExtGState` entries `ext` (none where empty).
fn shown(cell: &str, head: &str, proc: &[u8], res: &str, paint: &str, ext: &str) -> Page {
    shown_with(cell, (head, proc, res), paint, ext, Vec::new())
}

/// [`shown`] with the objects `extra` first (numbered from 5, so `res` names them).
fn shown_with(
    cell: &str,
    (head, proc, res): (&str, &[u8], &str),
    paint: &str,
    ext: &str,
    extra: Vec<Vec<u8>>,
) -> Page {
    let mut objs = Objs::default();
    for object in extra {
        objs.add(object);
    }
    let mut body = head.as_bytes().to_vec();
    body.extend_from_slice(proc);
    let proc = objs.add(stream("", &body));
    let font = objs.add(
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
             /CharProcs << /a {proc} >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
             /FirstChar 97 /LastChar 97 /Widths [10] /Resources << {res}>> >>"
        )
        .into_bytes(),
    );
    let pattern = "/Pattern << /P << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace \
                   /DeviceCMYK /Coords [2 0 14 0] /Function << /FunctionType 2 /Domain [0 1] \
                   /C0 [1 0 0 0] /C1 [0 0 1 0] /N 1 >> /Extend [true true] >> >> >>";
    let (gs, ext) = if ext.is_empty() {
        (String::new(), String::new())
    } else {
        (
            "/A gs ".to_string(),
            format!(" /ExtGState << /A << {ext} >> >>"),
        )
    };
    page(
        cell.into(),
        &format!("/Font << /F {font} >> {pattern}{ext}"),
        format!("{gs}{paint} BT /F 12 Tf 2 2 Td (a) Tj ET").as_bytes(),
        objs,
        "",
    )
}

/// `t3.d1.sh_path`, `t3.d1.sh_mask`: a fill, an image mask painted with the pattern (opaque);
/// `t3.d1.sh_union_ca`: the left half filled and the image mask over the whole glyph under
/// `/ca 0.5`, its union the whole glyph, so it equals `t3.twin.sh_square_ca` (the fill of the
/// whole glyph, the same pattern and `/ca`) where the union is painted once; `t3.d1.mask_ca`: an
/// image mask in solid cyan under `/ca 0.5`.
pub fn pages() -> Vec<Page> {
    let shade = "/Pattern cs /P scn";
    let mut both = b"0 0 5 10 re f ".to_vec();
    both.extend_from_slice(MASK);
    vec![
        glyph("t3.d1.sh_path", FILL, shade, false),
        glyph("t3.d1.sh_mask", MASK, shade, false),
        glyph("t3.d1.sh_union_ca", &both, shade, true),
        glyph("t3.twin.sh_square_ca", FILL, shade, true),
        glyph("t3.d1.mask_ca", MASK, "1 0 0 0 k", true),
    ]
}

/// The glyph resources of a text glyph: a non-embedded Helvetica as `/H`.
const HELV: &str = "/Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> ";

/// A text fill and a text stroke (`1 Tr`, `1 w`) inside a glyph.
const TEXT: &[u8] = b"BT /H 8 Tf 2 1 Td (I) Tj ET";
const TEXT_STROKE: &[u8] = b"BT /H 8 Tf 1 Tr 1 w 2 1 Td (I) Tj ET";
/// The fill of the whole glyph and text inside it.
const FILL_TEXT: &[u8] = b"0 0 10 10 re f BT /H 8 Tf 2 1 Td (I) Tj ET";
/// A text fill and stroke (`2 Tr`) of an `I` widened four times, its stem far wider than the line.
const TEXT_FS: &[u8] = b"BT /H 8 Tf 2 Tr 0.1 w 4 0 0 1 0 1 Tm (I) Tj ET";

/// The rows of brief S1-263 P4 step 1 (P4-1, P4-2, P4-4; measures `p4`, `p4d`): the paints of a
/// `d1` glyph join its shape, painted with the show's fill. `t3.d1.sh_stroke`: a stroke with the
/// pattern, as the ring it strokes (`t3.twin.sh_ring`); `t3.d1.sh_text`, `t3.d1.sh_text_stroke`:
/// text filled, stroked (fill and stroke both the pattern, so the `d0` twin strokes with it) as
/// the same glyph in `d0`; `t3.d1.sh_text_ca`: a fill and text inside it under `/ca 0.5`, its union
/// the fill, so it equals `t3.twin.sh_square_ca` where the text joins the union (not painted at
/// once); `t3.d1.sh_text_fs`: text filled and stroked (`2 Tr`, a stroke far thinner than the stem,
/// so the fill part shows) as the same glyph in `d0`; `t3.d1.sh_op`: `sh` in the glyph, ignored
/// (8.6.8); `t3.d1.text_stroke` (a cyan fill and a magenta stroke: the inner stroke takes the
/// show's fill, measure `p4e`) and `t3.d1.text_stroke_ca` (`/ca 0.5 /CA 0.5`, collected on both
/// targets): a text stroke as the same glyph in `d0` in solid cyan.
pub fn paints() -> Vec<Page> {
    let shade = "/Pattern cs /P scn";
    let both = "/Pattern cs /P scn /Pattern CS /P SCN";
    let cyan = "1 0 0 0 k 1 0 0 0 K";
    let sh = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 0] \
              /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> \
              /Extend [true true] >> >> ";
    let ca = "/ca 0.5 /CA 0.5";
    vec![
        shown("t3.d1.sh_stroke", D1, b"2 w 1 1 8 8 re S", "", shade, ""),
        shown(
            "t3.twin.sh_ring",
            D1,
            b"0 0 10 10 re 2 2 6 6 re f*",
            "",
            shade,
            "",
        ),
        shown("t3.d1.sh_text", D1, TEXT, HELV, shade, ""),
        shown("t3.twin.sh_text", D0, TEXT, HELV, shade, ""),
        shown("t3.d1.sh_text_stroke", D1, TEXT_STROKE, HELV, both, ""),
        shown("t3.twin.sh_text_stroke", D0, TEXT_STROKE, HELV, both, ""),
        shown("t3.d1.sh_text_ca", D1, FILL_TEXT, HELV, shade, "/ca 0.5"),
        shown("t3.d1.sh_text_fs", D1, TEXT_FS, HELV, both, ""),
        shown("t3.twin.sh_text_fs", D0, TEXT_FS, HELV, both, ""),
        shown(
            "t3.d1.sh_op",
            D1,
            b"q 0 0 10 10 re W n /S sh Q",
            sh,
            cyan,
            "",
        ),
        shown(
            "t3.d1.text_stroke",
            D1,
            TEXT_STROKE,
            HELV,
            "1 0 0 0 k 0 1 0 0 K",
            "",
        ),
        shown("t3.twin.text_stroke", D0, TEXT_STROKE, HELV, cyan, ""),
        shown("t3.d1.text_stroke_ca", D1, TEXT_STROKE, HELV, cyan, ca),
        shown("t3.twin.text_stroke_ca", D0, TEXT_STROKE, HELV, cyan, ca),
    ]
}

/// The rows of brief S1-263 P4 step 2 (P4-3; measure `p4`): transparency inside a `d1` glyph is
/// ignored (ISO 32000-2 9.6.4). `t3.d1.group`: a form whose `/Group` is a transparency group, as
/// the same form without `/Group` (`t3.twin.group`) with the `pdf.by_standard` note;
/// `t3.d1.smask`: a luminosity soft mask of a gray 0.5 group set by `gs`, as the glyph without it
/// (`t3.twin.smask`). Solid cyan.
pub fn transparency() -> Vec<Page> {
    let cyan = "1 0 0 0 k 1 0 0 0 K";
    let form = |group: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] {group}"),
            FILL,
        )
    };
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS \
         /DeviceGray >>",
        b"0.5 g 0 0 10 10 re f",
    );
    let do_form = (D1, &b"/Fm Do"[..], "/XObject << /Fm 5 0 R >> ");
    let masked = (
        D1,
        &b"/M gs 0 0 10 10 re f"[..],
        "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >> ",
    );
    vec![
        shown_with(
            "t3.d1.group",
            do_form,
            cyan,
            "",
            vec![form("/Group << /S /Transparency >>")],
        ),
        shown_with("t3.twin.group", do_form, cyan, "", vec![form("")]),
        shown_with("t3.d1.smask", masked, cyan, "", vec![mask]),
        shown("t3.twin.smask", D1, FILL, "", cyan, ""),
    ]
}

/// The rows of brief S1-263 P5 step 2 (P5-2; measure `p4` `t3_d0_parts_sm`): at `/TK false` each
/// glyph is one elementary object (ISO 32000-2 9.3.8), so two overlapping fills of a `d0` glyph
/// shown under a luminosity soft mask (a gray 0.5 group) compose as one object, as the one-square
/// glyph (`t3.twin.parts_one`): the overlap masked once. `t3.d0.parts_own` (the coordinator's
/// ruling on the P5 step 3 stop): the same two fills under a mask the glyph sets itself, no mask
/// at the show, as the one-square glyph under it (`t3.twin.parts_own_one`). Solid cyan.
pub fn parts() -> Vec<Page> {
    let cyan = "1 0 0 0 k";
    let mask = || {
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency /CS \
             /DeviceGray >>",
            b"0.5 g 0 0 16 16 re f",
        )
    };
    let ext = "/TK false /SMask << /S /Luminosity /G 5 0 R >>";
    let own = "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >> ";
    vec![
        shown_with(
            "t3.d0.parts_sm",
            (D0, &b"0 0 6 10 re f 4 0 6 10 re f"[..], ""),
            cyan,
            ext,
            vec![mask()],
        ),
        shown_with("t3.twin.parts_one", (D0, FILL, ""), cyan, ext, vec![mask()]),
        shown_with(
            "t3.d0.parts_own",
            (D0, &b"/M gs 0 0 6 10 re f 4 0 6 10 re f"[..], own),
            cyan,
            "/TK false",
            vec![mask()],
        ),
        shown_with(
            "t3.twin.parts_own_one",
            (D0, &b"/M gs 0 0 10 10 re f"[..], own),
            cyan,
            "/TK false",
            vec![mask()],
        ),
    ]
}

/// A luminosity soft mask group of the gray `gray` over a box far wider than the page, so the
/// mask is uniform wherever the CTM at `gs` puts it (the glyph's and the twin's agree).
fn even_mask(gray: &str) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Form /BBox [-50 -50 50 50] /Group << /S /Transparency /CS \
         /DeviceGray >>",
        format!("{gray} g -50 -50 100 100 re f").as_bytes(),
    )
}

/// The twin of a glyph by the decision "Type 3 glyph as one object" (brief S1-280 P3, M2): the
/// glyph's paints `proc` in a form at the glyph's place (the glyph space of [`shown_with`]) whose
/// group is non-isolated and knockout (`/K true`), its `/ExtGState` entries `ext` set inside the
/// form, painted at alpha 1, Normal and no mask; the objects `extra` first (numbered from 5).
fn knockout_twin(cell: &str, proc: &[u8], ext: &str, extra: Vec<Vec<u8>>, paint: &str) -> Page {
    let mut objs = Objs::default();
    for object in extra {
        objs.add(object);
    }
    let form = objs.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /K true \
             >> /Resources << /ExtGState << {ext} >> >>"
        ),
        proc,
    ));
    page(
        cell.into(),
        &format!("/XObject << /Fm {form} >>"),
        format!("{paint} q 1.2 0 0 1.2 2 2 cm /Fm Do Q").as_bytes(),
        objs,
        "",
    )
}

/// The rows of brief S1-280 P3 M2 (D3; ISO 32000-2 9.3.8, 11.4.6, 11.6.5.1): a `d0` glyph shown
/// at `/TK false` and `/ca 0.5` under a uniform luminosity mask of 0.5 paints the left fill, sets
/// its own uniform mask of 0.8 and paints the right fill, the two overlapping. The glyph is one
/// object: its paints form a knockout group, each under the mask of its own state, so it equals
/// the form twin (`t3.twin.mask.own`). It catches the second fill left out, the overlap
/// composited twice (darker) and the show's mask applied over the glyph's own. Solid cyan.
pub fn masks() -> Vec<Page> {
    let cyan = "1 0 0 0 k";
    let proc: &[u8] = b"0 0 6 10 re f /M gs 4 0 6 10 re f";
    let own = "/M << /SMask << /S /Luminosity /G 6 0 R >> >>";
    let show = "/ca 0.5 /SMask << /S /Luminosity /G 5 0 R >>";
    let masks = || vec![even_mask("0.5"), even_mask("0.8")];
    vec![
        shown_with(
            "t3.mask.own",
            (D0, proc, &format!("/ExtGState << {own} >> ")),
            cyan,
            &format!("/TK false {show}"),
            masks(),
        ),
        knockout_twin(
            "t3.twin.mask.own",
            &[b"/S gs ".as_slice(), proc].concat(),
            &format!("/S << {show} >> {own}"),
            masks(),
            cyan,
        ),
        uncached(cyan, show),
        knockout_twin(
            "t3.twin.mask.parts",
            &[b"/S gs ".as_slice(), PARTS].concat(),
            &format!("/S << {show} >>"),
            vec![even_mask("0.5")],
            cyan,
        ),
        shown("t3.image.ca", D0, FILL_IMAGE, "", cyan, "/TK false /ca 0.5"),
        knockout_twin(
            "t3.twin.image.ca",
            &[b"/S gs ".as_slice(), FILL_IMAGE].concat(),
            "/S << /ca 0.5 >>",
            Vec::new(),
            cyan,
        ),
    ]
}

/// `t3.image.ca` (D9; ISO 32000-2 9.3.8, 11.4.6): a `d0` glyph shown at `/TK false` and
/// `/ca 0.5` fills its left part, then paints a gray image over the whole glyph. The glyph is one
/// object, so it equals the knockout form twin (`t3.twin.image.ca`); it catches the image left
/// out and the overlap composited twice (darker). (In a `d1` glyph the image is ignored, 8.6.8.)
const FILL_IMAGE: &[u8] =
    b"0 0 6 10 re f q 10 0 0 10 0 0 cm BI /W 2 /H 2 /BPC 8 /CS /DeviceGray ID \x00\x80\x40\xff\nEI Q";

/// The two overlapping fills of the `t3.mask.parts` glyph.
const PARTS: &[u8] = b"0 0 6 10 re f 4 0 6 10 re f";

/// `t3.mask.parts` (D4; ISO 32000-2 9.3.8, 9.6.4, 11.4.6): a `d1` glyph whose frame is too large
/// for the glyph cache (its fills not collected into one shape), shown at `/TK false` with the
/// `/ExtGState` entries `show` (`/ca 0.5` under a uniform 0.5 mask), paints two overlapping fills
/// ([`PARTS`]). The glyph is one object, so it equals the knockout form twin
/// (`t3.twin.mask.parts`); it catches the glyph's later fill left out and the overlap composited
/// twice (darker).
fn uncached(paint: &str, show: &str) -> Page {
    shown_with(
        "t3.mask.parts",
        ("10 0 0 0 1000 1000 d1 ", PARTS, ""),
        paint,
        &format!("/TK false {show}"),
        vec![even_mask("0.5")],
    )
}
