//! Printer's keys of the render: a page under a rule gives the plates of its twin page, byte for
//! byte, at 8 and 16 bit.
//!
//!

mod common;

use std::sync::Arc;

use common::{PSO, Pdf, gs_options, open, stream};
use ifpdf_color::{Intent, Kind, Overrides};
use ifpdf_content::Force;
use ifpdf_render::{Bits, Error, Keys, Options, Plates, Samples};

const FONTS: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
     /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
     0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] \
     >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >>";
/// The Type 3 glyph of `/F3`: a fill.
const GLYPH: &str = "1000 0 d0 0 0 1000 1000 re f";
/// A glyph procedure that paints nothing.
const GLYPH_EMPTY: &str = "1000 0 d0";
const SPOT: &str = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
     /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >>";
const INLINE: &str = "BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 1AE633> EI";
const STENCIL: &str = "BI /W 1 /H 1 /IM true /D [1 0] /F /AHx ID 80> EI";

const VECTOR: Force = Force {
    drop_vector: true,
    drop_image: false,
    drop_text: false,
    overprint_off: false,
    opaque: false,
};
const IMAGE: Force = Force {
    drop_image: true,
    drop_vector: false,
    ..VECTOR
};
const TEXT: Force = Force {
    drop_text: true,
    drop_vector: false,
    ..VECTOR
};
const OVER: Force = Force {
    overprint_off: true,
    drop_vector: false,
    ..VECTOR
};
const OPAQUE: Force = Force {
    opaque: true,
    drop_vector: false,
    ..VECTOR
};
const PLAIN: Force = Force {
    drop_vector: false,
    ..VECTOR
};

/// A page 240 × 100 of a request: resources, content lines, objects from number 5.
fn page(resources: &str, lines: &[&str], objects: &[Vec<u8>]) -> Pdf {
    let mut pdf = Pdf::new("0 0 240 100", &lines.join("\n"));
    pdf.resources = resources.into();
    pdf.objects = objects.to_vec();
    pdf
}

fn glyph(body: &str) -> Vec<u8> {
    stream("", body.as_bytes())
}

fn cell(resources: &str, body: &str) -> Vec<u8> {
    stream(
        &format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
             /XStep 10 /YStep 10 /Resources << {resources} >>"
        ),
        body.as_bytes(),
    )
}

fn try_render(pdf: &Pdf, force: Force, bits: Bits) -> Result<Plates, Error> {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = gs_options(72);
    options.bits = bits;
    options.keys = Keys {
        force,
        ..Keys::default()
    };
    ifpdf_render::render(&doc, &page, &options).map(|rendered| rendered.plates)
}

fn render(pdf: &Pdf, force: Force, bits: Bits) -> Plates {
    try_render(pdf, force, bits).unwrap_or_else(|error| panic!("{error:?}"))
}

fn inked(plates: &Plates, name: &[u8]) -> bool {
    let plane = plates
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(name)));
    match &plane.samples {
        Samples::U8(samples) => samples.iter().any(|&v| v != 0),
        Samples::U16(samples) => samples.iter().any(|&v| v != 0),
    }
}

/// The relation of the file: `page` under `force` = `twin` without keys, at 8 and 16 bit;
/// and the rule acts — `page` without keys differs from the twin.
#[track_caller]
fn equal(what: &str, page: &Pdf, force: Force, twin: &Pdf) {
    for bits in [Bits::Eight, Bits::Sixteen] {
        let forced = render(page, force, bits);
        let expected = render(twin, PLAIN, bits);
        assert!(
            forced == expected,
            "{what}, {bits:?}: the page under the rule ≠ its twin"
        );
        assert!(
            render(page, PLAIN, bits) != expected,
            "{what}, {bits:?}: the page without keys equals the twin — nothing is checked"
        );
    }
}

// ---------------------------------------------------------------- K1, case `kinds`

const KINDS_SHADING: &str = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB \
     /Coords [94 0 114 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.9 0.2] /C1 \
     [0.1 0.9 0.2] /N 1 >> /Extend [true true] >> >>";

/// Case `kinds` of `p3_filter`: text, fill, image, shading, stencil mask, stroke, Type 3
/// glyph. `skip` — kinds whose operators the twin does not have.
fn kinds(vector: bool, image: bool, text: bool) -> Pdf {
    let inline = format!("q 20 0 0 70 64 15 cm {INLINE} Q");
    let stencil = format!("q 20 0 0 70 124 15 cm {STENCIL} Q");
    let mut lines = vec!["0.1 0.9 0.2 rg", "0.1 0.9 0.2 RG"];
    if text {
        lines.push("BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET");
    }
    lines.push(if vector {
        "34 15 20 70 re f"
    } else {
        "34 15 20 70 re n"
    });
    if image {
        lines.push(&inline);
    }
    lines.push(if vector {
        "q 94 15 20 70 re W n /Sh0 sh Q"
    } else {
        "q 94 15 20 70 re W n Q"
    });
    if image {
        lines.push(&stencil);
    }
    lines.push(if vector {
        "20 w 164 15 m 164 85 l S"
    } else {
        "20 w 164 15 m 164 85 l n"
    });
    if text {
        lines.push("BT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET");
    }
    page(
        &format!("{FONTS} {KINDS_SHADING}"),
        &lines,
        &[glyph(if vector { GLYPH } else { GLYPH_EMPTY })],
    )
}

#[test]
fn k1_kinds_each_drop_equals_the_twin() {
    let all = kinds(true, true, true);
    equal(
        "kinds, drop_vector",
        &all,
        VECTOR,
        &kinds(false, true, true),
    );
    equal("kinds, drop_image", &all, IMAGE, &kinds(true, false, true));
    equal("kinds, drop_text", &all, TEXT, &kinds(true, true, false));
}

// ---------------------------------------------------------------- K1, case `order2`

/// Case `order2` of `p3_kinds2`: text, polygon fill, rectangle `B`, stencil mask, shading,
/// rectangle fill, Type 3 glyph, rectangle fill.
fn order2(vector: bool, image: bool, text: bool) -> Pdf {
    let shading = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [124 0 \
                   144 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.9 0.2] /C1 \
                   [0.1 0.9 0.2] /N 1 >> /Extend [true true] >> >>";
    let stencil = format!("q 20 0 0 70 94 15 cm {STENCIL} Q");
    let paint = |on: &'static str, off: &'static str| if vector { on } else { off };
    let mut lines = vec!["0.1 0.9 0.2 rg", "0.1 0.9 0.2 RG"];
    if text {
        lines.push("BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET");
    }
    lines.push(paint(
        "34 15 m 54 15 l 54 85 l 39 85 l h f",
        "34 15 m 54 15 l 54 85 l 39 85 l h n",
    ));
    lines.push(paint("2 w 66 17 16 66 re B", "2 w 66 17 16 66 re n"));
    if image {
        lines.push(&stencil);
    }
    lines.push(paint(
        "q 124 15 20 70 re W n /Sh0 sh Q",
        "q 124 15 20 70 re W n Q",
    ));
    lines.push(paint("154 15 20 70 re f", "154 15 20 70 re n"));
    if text {
        lines.push("BT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET");
    }
    lines.push(paint("214 15 20 70 re f", "214 15 20 70 re n"));
    page(
        &format!("{FONTS} {shading}"),
        &lines,
        &[glyph(if vector { GLYPH } else { GLYPH_EMPTY })],
    )
}

#[test]
fn k1_order2_each_drop_equals_the_twin() {
    let all = order2(true, true, true);
    equal(
        "order2, drop_vector",
        &all,
        VECTOR,
        &order2(false, true, true),
    );
    equal(
        "order2, drop_image",
        &all,
        IMAGE,
        &order2(true, false, true),
    );
    equal("order2, drop_text", &all, TEXT, &order2(true, true, false));
}

// ---------------------------------------------------------------- K1, case `clipv`

/// Which twin of `clipv` is built.
#[derive(Clone, Copy, PartialEq)]
enum Twin {
    /// The case as measured.
    Page,
    Vector,
    Image,
    Text,
}

/// Case `clipv` of `p3_kinds2`, slots: 0 page-wide image under a rectangle clip; 2 the
/// same under a text clip (`Tr` 7); 3 stroked text (`Tr` 1); 4 Type 3 glyph made of a
/// stencil mask; 5 fill with a tiling pattern whose cell is a fill; 6 the same, the cell
/// is an image; 7 image under a luminosity soft mask whose group is a gray fill.
fn clipv(twin: Twin) -> Pdf {
    let wide = format!("q 240 0 0 100 0 0 cm {INLINE} Q");
    let wide = if twin == Twin::Image {
        ""
    } else {
        wide.as_str()
    };
    let mut lines = Vec::new();
    // Slot 0: the clip of the path stays under `drop_vector`.
    let slot0 = format!("q 4 15 20 70 re W n {wide} Q");
    lines.push(slot0.as_str());
    // Slot 2: under `drop_text` the clip is empty — nothing is painted under it.
    let slot2 = format!("q BT /F1 100 Tf 7 Tr 1 0 0 1 60 15 Tm (I) Tj ET {wide} Q");
    if twin != Twin::Text {
        lines.push(slot2.as_str());
    }
    // Slot 3: text with a stroke goes with `drop_vector` too.
    if twin != Twin::Text && twin != Twin::Vector {
        lines.push("0.1 0.9 0.2 RG 12 w BT /F1 100 Tf 1 Tr 1 0 0 1 90 15 Tm (I) Tj 0 Tr ET");
    } else {
        lines.push("0.1 0.9 0.2 RG 12 w");
    }
    // Slot 4: the glyph is a stencil mask — an image inside the glyph procedure.
    if twin != Twin::Text {
        lines.push("0.1 0.9 0.2 rg BT /F4 20 Tf 1 0 0 3.5 124 15 Tm (a) Tj ET");
    } else {
        lines.push("0.1 0.9 0.2 rg");
    }
    // Slots 5, 6: the operator painted with the pattern goes by its own kind.
    if twin != Twin::Vector {
        lines.push("/Pattern cs /P0 scn 154 15 20 70 re f");
        lines.push("/Pattern cs /P1 scn 184 15 20 70 re f");
    }
    // Slot 7: the keys act inside the soft mask group.
    let slot7 = format!("q /GS3 gs q 20 0 0 70 214 15 cm {INLINE} Q Q");
    if twin != Twin::Image {
        lines.push(slot7.as_str());
    }
    let type3 = |number: u32| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
             0.001 0 0] /CharProcs << /a {number} 0 R >> /Encoding << /Type /Encoding \
             /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >>"
        )
    };
    let resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /F3 {} /F4 {} >> \
         /Pattern << /P0 7 0 R /P1 8 0 R >> /ExtGState << /GS3 << /SMask << /Type /Mask /S \
         /Luminosity /G 9 0 R >> >> >>",
        type3(5),
        type3(6)
    );
    let stencil_glyph = format!("1000 0 d0 q 1000 0 0 1000 0 0 cm {STENCIL} Q");
    page(
        &resources,
        &lines,
        &[
            glyph(GLYPH),
            glyph(if twin == Twin::Image {
                GLYPH_EMPTY
            } else {
                &stencil_glyph
            }),
            cell("", "0.1 0.9 0.2 rg 0 0 10 10 re f"),
            cell("", &format!("q 10 0 0 10 0 0 cm {INLINE} Q")),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 240 100] /Group << /S /Transparency \
                 /CS /DeviceGray >>",
                if twin == Twin::Vector {
                    b"0.5 g 0 0 240 100 re n"
                } else {
                    b"0.5 g 0 0 240 100 re f"
                },
            ),
        ],
    )
}

#[test]
fn k1_clipv_each_drop_equals_the_twin() {
    let all = clipv(Twin::Page);
    equal("clipv, drop_vector", &all, VECTOR, &clipv(Twin::Vector));
    equal("clipv, drop_image", &all, IMAGE, &clipv(Twin::Image));
    equal("clipv, drop_text", &all, TEXT, &clipv(Twin::Text));
}

/// A path that both clips and paints (`W f`, `W* B`): under `drop_vector` the paint is
/// gone and the clip stays — the page-wide image shows inside it, as on the twin with
/// `W n`.
#[test]
fn k1_drop_vector_keeps_the_clip_of_a_painted_path() {
    let wide = format!("q 240 0 0 100 0 0 cm {INLINE} Q");
    let page_of = |first: &str, second: &str| {
        page(
            "",
            &[
                "0 1 0 0 k 0 0 1 0 K 6 w",
                &format!("q 4 15 20 70 re {first} {wide} Q"),
                &format!("q 64 15 20 70 re {second} {wide} Q"),
            ],
            &[],
        )
    };
    equal(
        "clip with paint, drop_vector",
        &page_of("W f", "W* B"),
        VECTOR,
        &page_of("W n", "W* n"),
    );
}

// ---------------------------------------------------------------- K1, case `edge`

/// Case `edge` of `p3_edge`, slots: 0 text `Tr` 2; 1 stencil mask painted with a tiling
/// pattern whose cell is text; 2 the same, the cell is a fill; 3 Separation `/Spot` fill.
fn edge(twin: Twin) -> Pdf {
    let mut lines = Vec::new();
    if twin != Twin::Text && twin != Twin::Vector {
        lines
            .push("0.1 0.9 0.2 rg 0 0 1 RG 12 w BT /F1 100 Tf 2 Tr 1 0 0 1 0 15 Tm (I) Tj 0 Tr ET");
    }
    let stencil1 = format!("/Pattern cs /P2 scn q 20 0 0 70 34 15 cm {STENCIL} Q");
    let stencil2 = format!("/Pattern cs /P0 scn q 20 0 0 70 64 15 cm {STENCIL} Q");
    if twin != Twin::Image {
        lines.push(stencil1.as_str());
        lines.push(stencil2.as_str());
    }
    // The twin of `drop_vector` keeps the colour operators: the Spot plate stays.
    lines.push(if twin == Twin::Vector {
        "/CS0 cs 1 scn 94 15 20 70 re n"
    } else {
        "/CS0 cs 1 scn 94 15 20 70 re f"
    });
    page(
        &format!("{FONTS} {SPOT} /Pattern << /P2 6 0 R /P0 7 0 R >>"),
        &lines,
        &[
            glyph(GLYPH),
            cell(
                "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
                "0.1 0.9 0.2 rg BT /F1 100 Tf 1 0 0 1 -12 -20 Tm (I) Tj ET",
            ),
            cell("", "0.1 0.9 0.2 rg 0 0 10 10 re f"),
        ],
    )
}

#[test]
fn k1_edge_each_drop_equals_the_twin() {
    let all = edge(Twin::Page);
    equal("edge, drop_vector", &all, VECTOR, &edge(Twin::Vector));
    equal("edge, drop_image", &all, IMAGE, &edge(Twin::Image));
    equal("edge, drop_text", &all, TEXT, &edge(Twin::Text));
}

/// The set of plates does not change (item 2): the Spot plate whose only object is dropped is there
/// and empty; without the key it has ink.
#[test]
fn k1_edge_keeps_the_spot_plate() {
    let all = edge(Twin::Page);
    for bits in [Bits::Eight, Bits::Sixteen] {
        assert!(inked(&render(&all, PLAIN, bits), b"Spot"));
        assert!(!inked(&render(&all, VECTOR, bits), b"Spot"));
    }
}

// ---------------------------------------------------------------- K2, case `over`

/// Case `over` of `p3_over_transp`; `gs` — the two `gs` operators are there; `extra` —
/// one more line and one more ExtGState entry.
fn over(gs: bool, state: &str, line: &str) -> Pdf {
    let (gs0, gs1) = if gs {
        ("/GS0 gs", "/GS1 gs ")
    } else {
        ("", "")
    };
    let last = format!("{gs1}0.5 0 0 0 k 94 15 20 70 re f");
    let lines = [
        "/CS0 cs 1 scn 184 15 20 70 re f",
        "0 0 1 0 k 0 15 30 70 re f",
        "0 0.6 0 0 k 30 15 150 70 re f",
        gs0,
        "0 0 0 1 k BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET",
        "0.5 0 0 0 k 34 15 20 70 re f",
        "/CS0 cs 1 scn 64 15 20 70 re f",
        "0.5 g 124 15 20 70 re f",
        "0.5 0 0 0 K 20 w 164 15 m 164 85 l S",
        last.as_str(),
        line,
    ];
    page(
        &format!(
            "{FONTS} {SPOT} /ExtGState << /GS0 << /OP true /op true /OPM 1 >> /GS1 << /OP true \
             /op true /OPM 0 >> {state} >>"
        ),
        &lines,
        &[glyph(GLYPH)],
    )
}

#[test]
fn k2_overprint_off_equals_the_twin_without_the_gs_operators() {
    equal(
        "over, overprint_off",
        &over(true, "", ""),
        OVER,
        &over(false, "", ""),
    );
}

// ---------------------------------------------------------------- K3

/// Case `transp` of `p3_over_transp`; `on` — the transparency keys are in the
/// dictionaries (ExtGState `/ca`, `/BM`, `/SMask`, `/CA`, form `/Group`, image `/SMask`).
fn transp(on: bool) -> Pdf {
    let states = if on {
        "/GS1 << /ca 0.5 >> /GS2 << /BM /Multiply >> /GS3 << /SMask << /Type /Mask /S \
         /Luminosity /G 6 0 R >> >> /GS4 << /CA 0.5 >>"
    } else {
        "/GS1 << >> /GS2 << >> /GS3 << >> /GS4 << >>"
    };
    let group = if on {
        "/Group << /S /Transparency /CS /DeviceGray >>"
    } else {
        ""
    };
    let smask = if on { "/SMask 8 0 R" } else { "" };
    page(
        &format!("{FONTS} /ExtGState << {states} >> /XObject << /Im0 7 0 R >>"),
        &[
            "1 0 0 0 k 0 15 120 70 re f",
            "q /GS1 gs 0 1 0 0 k 4 15 20 70 re f Q",
            "q /GS2 gs 0 0 1 0 k 34 15 20 70 re f Q",
            "q /GS4 gs 0 1 0 0 K 20 w 74 15 m 74 85 l S Q",
            "q /GS3 gs 0 0 0 1 k 124 15 20 70 re f Q",
            "q 20 0 0 70 154 15 cm /Im0 Do Q",
            "q /GS1 gs 0 0 0 1 k BT /F1 100 Tf 1 0 0 1 180 15 Tm (I) Tj ET Q",
        ],
        &[
            glyph(GLYPH),
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 240 100] {group}"),
                b"0.5 g 0 0 240 100 re f",
            ),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK \
                     /BitsPerComponent 8 /Filter /ASCIIHexDecode {smask}"
                ),
                b"000000FF>",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Filter /ASCIIHexDecode",
                b"80>",
            ),
        ],
    )
}

/// Case `group` of `p3_more`: an isolated group form under `ca`, objects, a group form.
fn group(on: bool) -> Pdf {
    let state = if on {
        "/GS1 << /ca 0.5 /CA 0.5 >>"
    } else {
        "/GS1 << >>"
    };
    let (isolated, plain) = if on {
        (
            "/Group << /S /Transparency /I true >>",
            "/Group << /S /Transparency >>",
        )
    } else {
        ("", "")
    };
    let inline = format!("q 20 0 0 70 94 15 cm {INLINE} Q");
    page(
        &format!("{FONTS} /ExtGState << {state} >> /XObject << /Fm0 6 0 R /Fm1 7 0 R >>"),
        &[
            "1 0 0 0 k 0 15 30 70 re f",
            "q /GS1 gs /Fm0 Do Q",
            "0.1 0.9 0.2 rg",
            "0.1 0.9 0.2 RG",
            "20 w 74 15 m 74 85 l S",
            inline.as_str(),
            "BT /F1 100 Tf 1 0 0 1 120 15 Tm (I) Tj ET",
            "/Fm1 Do",
            "q /GS1 gs 20 w 194 15 m 194 85 l S Q",
        ],
        &[
            glyph(GLYPH),
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 240 100] {isolated}"),
                b"0 1 0 0 k 4 15 20 70 re f",
            ),
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 240 100] {plain}"),
                b"0.1 0.9 0.2 RG 20 w 164 15 m 164 85 l S",
            ),
        ],
    )
}

#[test]
fn k3_opaque_equals_the_twin_without_transparency_keys() {
    equal("transp, opaque", &transp(true), OPAQUE, &transp(false));
    equal("group, opaque", &group(true), OPAQUE, &group(false));
}

/// Overprint is unchanged under `opaque`, also beside an object with `ca`.
#[test]
fn k3_opaque_keeps_overprint() {
    let plain = over(true, "", "");
    for bits in [Bits::Eight, Bits::Sixteen] {
        assert!(render(&plain, OPAQUE, bits) == render(&plain, PLAIN, bits));
    }
    let line = "q /GS2 gs 0 1 0 0 k 214 15 20 70 re f Q";
    equal(
        "over with ca, opaque",
        &over(true, "/GS2 << /ca 0.5 >>", line),
        OPAQUE,
        &over(true, "/GS2 << >>", line),
    );
}

/// A PDF 2.0 page with a printed annotation; `opacity` — its `/CA`.
fn annotated(opacity: &str) -> Pdf {
    let mut pdf = page("", &["0 0 1 0 k 0 15 120 70 re f"], &[]);
    pdf.catalog = " /Version /2.0".into();
    pdf.page.push_str(" /Annots [5 0 R]");
    pdf.objects = vec![
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [20 20 100 80] /F 4 {opacity} /AP << /N 6 0 \
             R >> >>"
        )
        .into_bytes(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 80 60]",
            b"0 1 0 0 k 0 0 80 60 re f",
        ),
    ];
    pdf
}

/// An annotation with `/CA` and an appearance stream: the key is not used (ISO 32000-2 Table
/// 166), so the page is its twin without `/CA`, with and without `opaque`.
#[test]
fn k3_annotation_ca_unused_equals_its_twin() {
    let page = annotated("/CA 0.5");
    let twin = annotated("");
    for bits in [Bits::Eight, Bits::Sixteen] {
        assert!(render(&page, PLAIN, bits) == render(&twin, PLAIN, bits));
        assert!(render(&page, OPAQUE, bits) == render(&twin, PLAIN, bits));
    }
}

/// The default keys change nothing, and each rule is independent of the others on a page
/// it has nothing to act on.
#[test]
fn rules_without_their_objects_change_nothing() {
    let page = kinds(true, false, true);
    for bits in [Bits::Eight, Bits::Sixteen] {
        let plain = render(&page, PLAIN, bits);
        for force in [IMAGE, OVER, OPAQUE] {
            assert!(render(&page, force, bits) == plain, "{force:?}");
        }
    }
}

/// A fill under ExtGState `state` beside a plain fill: with `/ca` below 1 the page goes to
/// the compositor.
fn ca_page(state: &str) -> Pdf {
    page(
        &format!("/ExtGState << /GS1 << {state} >> >>"),
        &[
            "q /GS1 gs 0 0 1 0 k 4 15 20 70 re f Q",
            "1 0 0 0 k 74 15 60 70 re f",
            "0 g 154 15 20 70 re f",
        ],
        &[],
    )
}

/// The compositor under `opaque` is decided as for the twin. The probe is DeviceGray under a
/// proof profile: K alone on a page that is not composed, an ink of the proof profile and so four inks
/// on a composed one. Without the keys the page with `/ca` has the four; under `opaque` it has K
/// alone and the plates of its twin without the `/ca`, under the same proof.
#[test]
fn k3_opaque_page_is_not_composed() {
    let page = ca_page("/ca 0.5");
    let twin = ca_page("");
    let run = |pdf: &Pdf, force: Force, bits: Bits| {
        render_with(pdf, bits, |o| {
            o.keys = Keys {
                force,
                ..proof(PSO)
            };
        })
    };
    for bits in [Bits::Eight, Bits::Sixteen] {
        assert_eq!(
            gray_inks(&run(&page, PLAIN, bits), 164),
            [true; 4],
            "{bits:?}: the page with /ca is not composed — nothing is checked"
        );
        let opaque = run(&page, OPAQUE, bits);
        assert_eq!(gray_inks(&opaque, 164), K_ALONE, "{bits:?}");
        assert!(
            opaque == run(&twin, PLAIN, bits),
            "{bits:?}: the page under opaque ≠ its twin, both under the proof"
        );
    }
}

/// Which process plates have ink in the column `x`.
fn gray_inks(plates: &Plates, x: usize) -> [bool; 4] {
    let columns = columns(plates, x, x + 1);
    std::array::from_fn(|plate| columns[plate].iter().any(|&v| v != 0))
}

const K_ALONE: [bool; 4] = [false, false, false, true];

// ---------------------------------------------------------------- K4, K5: colour keys

/// A render at 72 ppi with the options changed by `set`.
fn render_with(pdf: &Pdf, bits: Bits, set: impl Fn(&mut Options)) -> Plates {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = gs_options(72);
    options.bits = bits;
    set(&mut options);
    ifpdf_render::render(&doc, &page, &options)
        .unwrap_or_else(|error| panic!("{error:?}"))
        .plates
}

fn color(set: impl Fn(&mut Overrides)) -> Keys {
    let mut overrides = Overrides::default();
    set(&mut overrides);
    Keys {
        color: Some(Arc::new(overrides)),
        ..Keys::default()
    }
}

/// The built-in profiles with PSO Uncoated as the output profile.
fn pso_output() -> ifpdf_render::Profiles {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    ifpdf_render::Profiles::new(
        Arc::from(b.gray),
        Arc::from(b.rgb),
        Arc::from(b.cmyk),
        Arc::from(PSO),
    )
}

/// Case `kinds` by the kind of the colour keys: `only` — the objects of `kind` alone,
/// otherwise all the others. Text is the Helvetica glyph and the Type 3 glyph, whose
/// procedure is a fill; image is the inline image and the stencil mask; vector is the
/// fill, the shading and the stroke. `state` is the first line of the content.
fn kinds_of(kind: Kind, only: bool, state: &str) -> Pdf {
    let has = |k: Kind| (k == kind) == only;
    let inline = format!("q 20 0 0 70 64 15 cm {INLINE} Q");
    let stencil = format!("q 20 0 0 70 124 15 cm {STENCIL} Q");
    let mut lines = vec![state, "0.1 0.9 0.2 rg", "0.1 0.9 0.2 RG"];
    if has(Kind::Text) {
        lines.push("BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET");
        lines.push("BT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET");
    }
    if has(Kind::Vector) {
        lines.push("34 15 20 70 re f");
        lines.push("q 94 15 20 70 re W n /Sh0 sh Q");
        lines.push("20 w 164 15 m 164 85 l S");
    }
    if has(Kind::Image) {
        lines.push(&inline);
        lines.push(&stencil);
    }
    page(&format!("{FONTS} {KINDS_SHADING}"), &lines, &[glyph(GLYPH)])
}

type Key = Box<dyn Fn(&mut Overrides)>;
type Wide = Box<dyn Fn(&mut Options)>;

/// K5: with a key of a kind, a page of objects of that kind only equals the page-wide run with the
/// value of the key (an output profile, an intent named by `ri`, `bpc`), and a page of all the
/// other objects equals the run without keys. The fill of a Type 3 glyph procedure is among the
/// text objects.
#[test]
fn k5_a_kind_gets_the_page_wide_run_and_the_others_the_plain_run() {
    for kind in Kind::ALL {
        let keys: [(&str, Key, Wide, &str); 3] = [
            (
                "profile",
                Box::new(move |o| o.kind_mut(kind).output = Some(Arc::from(PSO))),
                Box::new(|o| o.profiles = pso_output()),
                "",
            ),
            (
                "intent",
                Box::new(move |o| o.kind_mut(kind).intent = Some(Intent::Perceptual)),
                Box::new(|_| {}),
                "/Perceptual ri",
            ),
            (
                "bpc",
                Box::new(move |o| o.kind_mut(kind).bpc = Some(false)),
                Box::new(|o| o.bpc = false),
                "",
            ),
        ];
        for (name, key, wide, state) in &keys {
            for bits in [Bits::Eight, Bits::Sixteen] {
                let what = format!("{name} of {kind:?}, {bits:?}");
                let only = kinds_of(kind, true, "");
                let keyed = render_with(&only, bits, |o| o.keys = color(key));
                let wide = render_with(&kinds_of(kind, true, state), bits, wide);
                assert!(
                    keyed == wide,
                    "{what}: objects of the kind ≠ the page-wide run"
                );
                assert!(
                    keyed != render_with(&only, bits, |_| {}),
                    "{what}: the key changes nothing — nothing is checked"
                );
                let others = kinds_of(kind, false, "");
                assert!(
                    render_with(&others, bits, |o| o.keys = color(key))
                        == render_with(&others, bits, |_| {}),
                    "{what}: objects of the other kinds ≠ the run without keys"
                );
            }
        }
    }
}

/// The samples of the columns `from..to` of every plate.
fn columns(plates: &Plates, from: usize, to: usize) -> Vec<Vec<u16>> {
    let width = plates.width as usize;
    let pick = |i: &usize| (from..to).contains(&(i % width));
    plates
        .planes
        .iter()
        .map(|plane| {
            let all: Vec<u16> = match &plane.samples {
                Samples::U8(samples) => samples.iter().map(|&v| u16::from(v)).collect(),
                Samples::U16(samples) => samples.clone(),
            };
            let kept = (0..all.len()).filter(pick).map(|i| all[i]);
            kept.collect()
        })
        .collect()
}

/// K5: one colour painted as text, then as a stroke, with a text profile — the text is the
/// page-wide run with that profile, the stroke is the run without keys.
#[test]
fn k5_a_stroke_after_text_of_the_same_colour_is_not_text() {
    let page = page(
        FONTS,
        &[
            "0.1 0.9 0.2 rg 0.1 0.9 0.2 RG",
            "BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET",
            "20 w 164 15 m 164 85 l S",
        ],
        &[glyph(GLYPH)],
    );
    for bits in [Bits::Eight, Bits::Sixteen] {
        let keyed = render_with(&page, bits, |o| {
            o.keys = color(|ov| ov.kind_mut(Kind::Text).output = Some(Arc::from(PSO)));
        });
        let plain = render_with(&page, bits, |_| {});
        let wide = render_with(&page, bits, |o| o.profiles = pso_output());
        let (text, stroke) = ((0, 30), (150, 180));
        assert!(columns(&wide, stroke.0, stroke.1) != columns(&plain, stroke.0, stroke.1));
        assert!(columns(&keyed, text.0, text.1) == columns(&wide, text.0, text.1));
        assert!(columns(&keyed, stroke.0, stroke.1) == columns(&plain, stroke.0, stroke.1));
    }
}

/// The samples of slot `i` of a request page: the columns 30·i … 30·i + 30.
fn slot(plates: &Plates, i: usize) -> Vec<Vec<u16>> {
    columns(plates, 30 * i, 30 * i + 30)
}

/// Case `kindsk` of `p3_color` (`colour` 0.2 0.7 0.1 0.3, image `33B31A4D`) and case
/// `kindsg` of `p3_color2` (0 0 0 0.5, `00000080`): the page `kinds` in DeviceCMYK.
fn kinds_cmyk(colour: &str, image: &str) -> Pdf {
    let shading = format!(
        "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [94 0 114 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [{colour}] /C1 [{colour}] /N 1 >> \
         /Extend [true true] >> >>"
    );
    let inline =
        format!("q 20 0 0 70 64 15 cm BI /W 1 /H 1 /CS /CMYK /BPC 8 /F /AHx ID {image}> EI Q");
    let stencil = format!("q 20 0 0 70 124 15 cm {STENCIL} Q");
    page(
        &format!("{FONTS} {shading}"),
        &[
            &format!("{colour} k"),
            &format!("{colour} K"),
            "BT /F1 100 Tf 1 0 0 1 0 15 Tm (I) Tj ET",
            "34 15 20 70 re f",
            &inline,
            "q 94 15 20 70 re W n /Sh0 sh Q",
            &stencil,
            "20 w 164 15 m 164 85 l S",
            "BT /F3 20 Tf 1 0 0 3.5 184 15 Tm (a) Tj ET",
        ],
        &[glyph(GLYPH)],
    )
}

/// Text, fill, image, shading, stencil mask, stroke, Type 3 glyph.
///
const KINDS_SLOTS: [Kind; 7] = [
    Kind::Text,
    Kind::Vector,
    Kind::Image,
    Kind::Vector,
    Kind::Image,
    Kind::Vector,
    Kind::Text,
];

/// Case `kinds3` of `p3_link2`: a stencil mask first on the page; fills with a tiling
/// pattern whose cell is a fill, an image, text; an image, a fill, text; a fill with the
/// image-cell pattern after the text.
fn kinds3() -> Pdf {
    let first = format!("0.1 0.9 0.2 rg q 20 0 0 70 4 15 cm {STENCIL} Q");
    let image = format!("q 20 0 0 70 124 15 cm {INLINE} Q");
    page(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
         /Pattern << /P0 5 0 R /P1 6 0 R /P2 7 0 R >>",
        &[
            &first,
            "/Pattern cs /P0 scn 34 15 20 70 re f",
            "/Pattern cs /P1 scn 64 15 20 70 re f",
            "/Pattern cs /P2 scn 94 15 20 70 re f",
            &image,
            "0.1 0.9 0.2 rg 154 15 20 70 re f",
            "BT /F1 100 Tf 1 0 0 1 180 15 Tm (I) Tj ET",
            "/Pattern cs /P1 scn 214 15 20 70 re f",
        ],
        &[
            cell("", "0.1 0.9 0.2 rg 0 0 10 10 re f"),
            cell("", &format!("q 10 0 0 10 0 0 cm {INLINE} Q")),
            cell(
                "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
                "0.1 0.9 0.2 rg BT /F1 100 Tf 1 0 0 1 -12 -20 Tm (I) Tj ET",
            ),
        ],
    )
}

/// The kinds of the slots of `kinds3`: an object of a tiling cell goes by its own kind.
const KINDS3_SLOTS: [Kind; 8] = [
    Kind::Image,
    Kind::Vector,
    Kind::Image,
    Kind::Text,
    Kind::Image,
    Kind::Vector,
    Kind::Text,
    Kind::Image,
];

/// K5: on the whole pages `kinds`, `kindsk`, `kinds3` with the profile of a kind, each slot equals
/// the slot of the page-wide run with that profile when its object is of the kind, and the slot of
/// the run without keys otherwise. `kindsk`: DeviceCMYK under a kind profile other than its own is
/// converted.
#[test]
fn k5_on_whole_pages_each_slot_follows_its_kind() {
    let pages: [(&str, Pdf, &[Kind]); 3] = [
        ("kinds", kinds(true, true, true), &KINDS_SLOTS),
        (
            "kindsk",
            kinds_cmyk("0.2 0.7 0.1 0.3", "33B31A4D"),
            &KINDS_SLOTS,
        ),
        ("kinds3", kinds3(), &KINDS3_SLOTS),
    ];
    for (name, page, slots) in &pages {
        for bits in [Bits::Eight, Bits::Sixteen] {
            let plain = render_with(page, bits, |_| {});
            let wide = render_with(page, bits, |o| o.profiles = pso_output());
            for kind in Kind::ALL {
                let keyed = render_with(page, bits, |o| {
                    o.keys = color(|ov| ov.kind_mut(kind).output = Some(Arc::from(PSO)));
                });
                for (i, of) in slots.iter().enumerate() {
                    let what = format!("{name}, profile of {kind:?}, {bits:?}, slot {i}");
                    assert!(
                        slot(&wide, i) != slot(&plain, i),
                        "{what}: the profile changes nothing — nothing is checked"
                    );
                    let expected = if *of == kind { &wide } else { &plain };
                    assert!(
                        slot(&keyed, i) == slot(expected, i),
                        "{what}: an object of {of:?}"
                    );
                }
            }
        }
    }
}

/// K5, case `kindsg` with `-dKPreserve=1 -dVectorKPreserve=0`: the black mode of a kind is stronger
/// than the page-wide one — the vector slots equal the run without a black mode, the others the run
/// with the page-wide mode. PSO output, as in `p3_color2`.
#[test]
fn k5_kindsg_black_mode_of_a_kind_is_stronger_than_the_page_wide() {
    use ifpdf_color::{KeepBlack, KeepCmyk};
    let page = kinds_cmyk("0 0 0 0.5", "00000080");
    // Outside `ifpdf-color` only `..KeepBlack::OFF`, fields will be added.
    #[allow(clippy::needless_update)]
    let k_only = KeepBlack {
        cmyk: KeepCmyk::LcmsKOnly,
        ..KeepBlack::OFF
    };
    for bits in [Bits::Eight, Bits::Sixteen] {
        let off = render_with(&page, bits, |o| o.profiles = pso_output());
        let kept = render_with(&page, bits, |o| {
            o.profiles = pso_output();
            o.keep_black = k_only;
        });
        let keyed = render_with(&page, bits, |o| {
            o.profiles = pso_output();
            o.keep_black = k_only;
            o.keys = color(|ov| ov.kind_mut(Kind::Vector).keep = Some(KeepCmyk::Off));
        });
        for (i, of) in KINDS_SLOTS.iter().enumerate() {
            let what = format!("{bits:?}, slot {i}");
            assert!(
                slot(&off, i) != slot(&kept, i),
                "{what}: the black mode changes nothing — nothing is checked"
            );
            let expected = if *of == Kind::Vector { &off } else { &kept };
            assert!(
                slot(&keyed, i) == slot(expected, i),
                "{what}: an object of {of:?}"
            );
        }
    }
}

/// Case `rik` of `p3_color2`: three strokes (no intent, `/Perceptual ri`,
/// `/AbsoluteColorimetric ri`), two images (no `/Intent`, `/Intent /Perceptual`), two
/// texts (no intent, `/Perceptual ri`). `all` — the twin that names one intent everywhere.
fn rik(all: Option<&str>) -> Pdf {
    let name = |own: &'static str| all.unwrap_or(own).to_owned();
    let first = all.map_or(String::new(), |n| format!("/{n} ri"));
    let lines = [
        first,
        "0.1 0.9 0.2 rg".into(),
        "0.1 0.9 0.2 RG".into(),
        "20 w 14 15 m 14 85 l S".into(),
        format!("q /{} ri 20 w 44 15 m 44 85 l S Q", name("Perceptual")),
        format!(
            "q /{} ri 20 w 74 15 m 74 85 l S Q",
            name("AbsoluteColorimetric")
        ),
        format!("q 20 0 0 70 94 15 cm {INLINE} Q"),
        format!(
            "q 20 0 0 70 124 15 cm BI /W 1 /H 1 /CS /RGB /BPC 8 /Intent /{} /F /AHx ID \
             1AE633> EI Q",
            name("Perceptual")
        ),
        "BT /F1 100 Tf 1 0 0 1 150 15 Tm (I) Tj ET".into(),
        format!(
            "q /{} ri BT /F1 100 Tf 1 0 0 1 180 15 Tm (I) Tj ET Q",
            name("Perceptual")
        ),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    page(FONTS, &lines, &[glyph(GLYPH)])
}

/// K5, case `rik` with `-dRenderIntent=0 -dVectorIntent=3`: the intent of a kind is stronger than
/// the page-wide key and than the intents of the page — the strokes equal the twin with
/// AbsoluteColorimetric everywhere, the images and texts the Perceptual twin.
#[test]
fn k5_rik_intent_of_a_kind_is_stronger_than_the_page_wide_key() {
    let page = rik(None);
    for bits in [Bits::Eight, Bits::Sixteen] {
        let absolute = render_with(&rik(Some("AbsoluteColorimetric")), bits, |_| {});
        let perceptual = render_with(&rik(Some("Perceptual")), bits, |_| {});
        let keyed = render_with(&page, bits, |o| {
            o.keys = color(|ov| {
                ov.intent = Some(Intent::Perceptual);
                ov.kind_mut(Kind::Vector).intent = Some(Intent::AbsoluteColorimetric);
            });
        });
        for i in 0..7 {
            let what = format!("{bits:?}, slot {i}");
            assert!(
                slot(&absolute, i) != slot(&perceptual, i),
                "{what}: the twins are equal — nothing is checked"
            );
            let expected = if i < 3 { &absolute } else { &perceptual };
            assert!(slot(&keyed, i) == slot(expected, i), "{what}");
        }
    }
}

/// Case of K4: a fill under the `ri` operator, a fill under ExtGState `/RI`, an image with
/// `/Intent`, then text; `names` — the three intents.
fn ri(names: [&str; 3]) -> Pdf {
    let [operator, state, image] = names;
    let first = format!("/{operator} ri 0.1 0.9 0.2 rg 4 15 20 70 re f");
    page(
        &format!("{FONTS} /ExtGState << /GS0 << /RI /{state} >> >> /XObject << /Im0 6 0 R >>"),
        &[
            &first,
            "/GS0 gs 34 15 20 70 re f",
            "q 20 0 0 70 64 15 cm /Im0 Do Q",
            "BT /F1 100 Tf 1 0 0 1 90 15 Tm (I) Tj ET",
        ],
        &[
            glyph(GLYPH),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
                     /BitsPerComponent 8 /Intent /{image}"
                ),
                &[0x1A, 0xE6, 0x33],
            ),
        ],
    )
}

/// K4: with the intent key N the page equals the twin whose `ri`, ExtGState and image name N, for
/// the four intents (ISO 32000-2 §8.6.5.8).
#[test]
fn k4_intent_key_equals_the_twin_that_names_the_intent() {
    let page = ri(["AbsoluteColorimetric", "Perceptual", "RelativeColorimetric"]);
    for (intent, name) in [
        (Intent::Perceptual, "Perceptual"),
        (Intent::RelativeColorimetric, "RelativeColorimetric"),
        (Intent::Saturation, "Saturation"),
        (Intent::AbsoluteColorimetric, "AbsoluteColorimetric"),
    ] {
        let twin = ri([name; 3]);
        for bits in [Bits::Eight, Bits::Sixteen] {
            let expected = render_with(&twin, bits, |_| {});
            let keyed = render_with(&page, bits, |o| {
                o.keys = color(|ov| ov.intent = Some(intent));
            });
            assert!(
                keyed == expected,
                "{name}, {bits:?}: the page under the key ≠ its twin"
            );
            assert!(
                render_with(&page, bits, |_| {}) != expected,
                "{name}, {bits:?}: the page without the key equals the twin"
            );
        }
    }
}

// ---------------------------------------------------------------- K6: proof profile

/// The 8-bit samples of the first four plates at the pixel (`x`, 50).
fn probe(plates: &Plates, x: usize) -> [u8; 4] {
    let at = 50 * plates.width as usize + x;
    let mut out = [0u8; 4];
    for (slot, plane) in out.iter_mut().zip(&plates.planes) {
        *slot = match &plane.samples {
            Samples::U8(samples) => samples[at],
            Samples::U16(_) => panic!("an 8-bit render is probed"),
        };
    }
    out
}

fn proof(bytes: &[u8]) -> Keys {
    color(|ov| ov.proof = Some(Arc::from(bytes)))
}

/// K6, the chain of item 6 on flat fills: sRGB DeviceRGB, ISO Coated v2 DeviceCMYK and output (the
/// built-in profiles), PSO Uncoated proof.
///
///
#[test]
fn k6_flat_fills_under_a_proof_are_the_gs_rows() {
    use ifpdf_color::{KeepBlack, KeepCmyk};
    const RGB: &str = "0.1 0.9 0.2 rg";
    const CMYK: &str = "0.2 0.7 0.1 0.3 k";
    const BLACK: &str = "0 0 0 1 k";
    let p = Some(Intent::Perceptual);
    let s = Some(Intent::Saturation);
    let a = Some(Intent::AbsoluteColorimetric);
    // variant, colour, intent key, bpc, K only, gs
    type Row = (
        &'static str,
        &'static str,
        Option<Intent>,
        bool,
        bool,
        [u8; 4],
    );
    let rows: [Row; 13] = [
        ("e_proof", RGB, None, true, false, [163, 10, 226, 0]),
        ("e_proof_ri0", RGB, p, true, false, [151, 9, 219, 0]),
        ("e_proof_ri2", RGB, s, true, false, [148, 9, 218, 0]),
        ("e_proof_ri3", RGB, a, true, false, [157, 10, 227, 0]),
        ("e_proof_ri0_bp0", RGB, p, false, false, [141, 8, 195, 0]),
        ("e_proof_ri3_bp0", RGB, a, false, false, [147, 9, 201, 0]),
        ("e_proof_k1", RGB, None, true, true, [163, 10, 226, 0]),
        ("e_proof", CMYK, None, true, false, [93, 190, 63, 31]),
        ("e_proof_ri0_bp0", CMYK, p, false, false, [77, 168, 51, 18]),
        ("e_proof_ri3_bp0", CMYK, a, false, false, [93, 186, 63, 32]),
        ("e_proof_ri0_k1", CMYK, p, true, true, [81, 188, 50, 19]),
        ("e_proof_ri0", BLACK, p, true, false, [181, 163, 164, 198]),
        ("e_proof_ri0_k1", BLACK, p, true, true, [169, 168, 177, 197]),
    ];
    for (variant, colour, intent, bpc, k_only, gs) in rows {
        let fill = page("", &[colour, "34 15 20 70 re f"], &[]);
        let plates = render_with(&fill, Bits::Eight, |o| {
            o.bpc = bpc;
            // gs rows: compensation by the lcms flag, kind C12 in the colour set.
            //
            o.color_gs = ifpdf_render::ColorGs::NONE.with(ifpdf_render::ColorKind::BpcIso);
            if k_only {
                // Outside `ifpdf-color` only `..KeepBlack::OFF`.
                #[allow(clippy::needless_update)]
                let keep = KeepBlack {
                    cmyk: KeepCmyk::LcmsKOnly,
                    ..KeepBlack::OFF
                };
                o.keep_black = keep;
            }
            o.keys = color(|ov| {
                ov.proof = Some(Arc::from(PSO));
                ov.intent = intent;
            });
        });
        let own = probe(&plates, 44);
        let near = own.iter().zip(&gs).all(|(a, b)| a.abs_diff(*b) <= 1);
        assert!(near, "{variant}, {colour}: {own:?}, gs {gs:?}");
    }
}

/// K6, S = R: `kindsk` with the DeviceCMYK profile byte-equal to the proof equals the run without
/// the key — with PSO as both (`e_proof_dpso`) and with the built-in ISO profile as DeviceCMYK,
/// output and proof (`e_proof_iso`). Another proof changes the page: S equal to D alone is no skip.
#[test]
fn k6_a_source_equal_to_the_proof_goes_as_without_the_key() {
    let page = kinds_cmyk("0.2 0.7 0.1 0.3", "33B31A4D");
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let iso: Arc<[u8]> = Arc::from(b.cmyk);
    let dpso = || {
        ifpdf_render::Profiles::new(
            Arc::from(b.gray),
            Arc::from(b.rgb),
            Arc::from(PSO),
            iso.clone(),
        )
    };
    for bits in [Bits::Eight, Bits::Sixteen] {
        let plain = render_with(&page, bits, |o| o.profiles = dpso());
        let same = render_with(&page, bits, |o| {
            o.profiles = dpso();
            o.keys = proof(PSO);
        });
        let other = render_with(&page, bits, |o| {
            o.profiles = dpso();
            o.keys = proof(&iso);
        });
        assert!(same == plain, "{bits:?}: DeviceCMYK = proof = PSO");
        assert!(
            other != plain,
            "{bits:?}: an ISO proof under PSO DeviceCMYK"
        );

        let plain = render_with(&page, bits, |_| {});
        let same = render_with(&page, bits, |o| o.keys = proof(&iso));
        let other = render_with(&page, bits, |o| o.keys = proof(PSO));
        assert!(same == plain, "{bits:?}: DeviceCMYK = output = proof = ISO");
        assert!(
            other != plain,
            "{bits:?}: a PSO proof on the DeviceCMYK identity"
        );
    }
}

/// Case `gray` of `p3_proof2` and a fill in ICCBased with the gray profile of the engine;
/// `rgb` — one more fill in DeviceRGB.
fn gray_page(rgb: bool) -> Pdf {
    let mut lines = vec![
        "0 g 4 15 20 70 re f",
        "0.5 g 34 15 20 70 re f",
        "0.25 g 64 15 20 70 re f",
        "0.9 g 94 15 20 70 re f",
        "0.5 G 20 w 134 15 m 134 85 l S",
        "q 20 0 0 70 154 15 cm BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 80> EI Q",
        "1 g 184 15 20 70 re f",
        "/Perceptual ri 0.5 g 214 15 20 70 re f",
        "/CS1 cs 0.5 sc 4 90 20 8 re f",
    ];
    if rgb {
        lines.push("0.1 0.9 0.2 rg 34 90 20 8 re f");
    }
    page(
        "/ColorSpace << /CS1 [/ICCBased 5 0 R] >>",
        &lines,
        &[stream("/N 1", common::GREY)],
    )
}

/// K6, DeviceGray and ICCBased with the gray profile: under a proof the page equals the run with
/// the same keys less the proof (`e_proof`, `e_proof_ri0`, `e_proof_iso`, `e_proof_vri0`), with the
/// gs rules of colour and without them; the same page with one DeviceRGB fill does change.
#[test]
fn k6_device_gray_goes_as_without_the_key() {
    let builtin = ifpdf_render::Profiles::default();
    let iso: Arc<[u8]> = Arc::from(builtin.bytes().cmyk);
    type Set = Box<dyn Fn(&mut Overrides)>;
    let sets: [(&str, Set, &[u8]); 4] = [
        ("e_proof", Box::new(|_| {}), PSO),
        (
            "e_proof_ri0",
            Box::new(|ov| ov.intent = Some(Intent::Perceptual)),
            PSO,
        ),
        ("e_proof_iso", Box::new(|_| {}), &iso),
        (
            "e_proof_vri0",
            Box::new(|ov| ov.kind_mut(Kind::Vector).intent = Some(Intent::Perceptual)),
            PSO,
        ),
    ];
    for (name, set, r) in &sets {
        for gs in [true, false] {
            for bits in [Bits::Eight, Bits::Sixteen] {
                let run = |page: &Pdf, with_proof: bool| {
                    render_with(page, bits, |o| {
                        common::gs_rules(o, gs);
                        o.keys = color(|ov| {
                            set(ov);
                            if with_proof {
                                ov.proof = Some(Arc::from(*r));
                            }
                        });
                    })
                };
                let what = format!("{name}, gs rules {gs}, {bits:?}");
                let page = gray_page(false);
                assert!(
                    run(&page, true) == run(&page, false),
                    "{what}: gray changed"
                );
                let page = gray_page(true);
                assert!(
                    run(&page, true) != run(&page, false),
                    "{what}: the proof changes nothing — nothing is checked"
                );
            }
        }
    }
}

/// K6, overprint under a proof is decided as without it: a cyan fill with OPM 1 over a magenta fill
/// (slot 1 of `over`) paints the plate of its one source component — C as on the page with the cyan
/// fill alone — and M, Y, K stay those of the magenta fill alone, though the chain gives the cyan
/// fill ink there. The whole case `over`: the spot plate equals the run without the key.
#[test]
fn k6_overprint_under_a_proof_tests_the_source_components() {
    let resources = "/ExtGState << /GS0 << /OP true /op true /OPM 1 >> >>";
    let (back, top) = (
        "0 0.6 0 0 k 30 15 30 70 re f",
        "/GS0 gs 0.5 0 0 0 k 34 15 20 70 re f",
    );
    let run = |lines: &[&str]| {
        let pdf = page(resources, lines, &[]);
        probe(&render_with(&pdf, Bits::Eight, |o| o.keys = proof(PSO)), 44)
    };
    let (both, back, top) = (run(&[back, top]), run(&[back]), run(&[top]));
    assert!(
        top[1] != back[1] && top[2] != back[2],
        "the chain of the cyan fill gives the M and Y of the backdrop — nothing is checked"
    );
    assert_eq!(both, [top[0], back[1], back[2], back[3]]);

    let over = over(true, "", "");
    for bits in [Bits::Eight, Bits::Sixteen] {
        let plain = render_with(&over, bits, |_| {});
        let proofed = render_with(&over, bits, |o| o.keys = proof(PSO));
        assert!(proofed != plain, "{bits:?}: the proof changes nothing");
        let spot = |plates: &Plates| {
            let plane = plates.planes.iter().find(|p| p.name.as_bytes() == b"Spot");
            plane.expect("the Spot plate").clone()
        };
        assert!(
            spot(&proofed) == spot(&plain),
            "{bits:?}: the Spot plate changed"
        );
    }
}

// ---------------------------------------------------------------- K6 on a composed page

/// Opaque RGB and CMYK fills, a CMYK fill at `/ca` 0.5, a Multiply, a luminosity mask, a Separation
/// fill at `/ca` 0.5 with a plate of its own. `group` is the page's `/Group` (empty: none), `first`
/// the first line of the content, `profile` object 6.
fn composed_page(group: &str, first: &str, profile: Vec<u8>) -> Pdf {
    let mut pdf = page(
        &format!(
            "{SPOT} /ExtGState << /GS1 << /ca 0.5 >> /GS2 << /BM /Multiply >> /GS3 << /SMask << \
             /Type /Mask /S /Luminosity /G 5 0 R >> >> >>"
        ),
        &[
            first,
            "0.1 0.9 0.2 rg 4 15 20 70 re f",
            "0.2 0.7 0.1 0.3 k 34 15 20 70 re f",
            "0.6 0.1 0 0 k 60 15 120 30 re f",
            "q /GS1 gs 0 0.8 0.3 0 k 64 15 20 70 re f Q",
            "q /GS2 gs 0.1 0.2 0.9 0 k 94 15 20 70 re f Q",
            "q /GS3 gs 0.2 0.9 0.4 rg 124 15 20 70 re f Q",
            "q /GS1 gs /CS0 cs 1 scn 154 15 20 70 re f Q",
        ],
        &[
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 240 100] /Group << /S /Transparency \
                 /CS /DeviceGray >>",
                b"0.3 g 0 0 240 100 re f",
            ),
            profile,
        ],
    );
    pdf.page.push_str(group);
    pdf
}

const ICC_GROUP: &str = " /Group << /S /Transparency /CS [/ICCBased 6 0 R] >>";

/// `profiles` of the engine with the output (and, where given, the DeviceCMYK) profile replaced.
fn with_output(output: &[u8], cmyk: Option<&[u8]>) -> ifpdf_render::Profiles {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    ifpdf_render::Profiles::new(
        Arc::from(b.gray),
        Arc::from(b.rgb),
        Arc::from(cmyk.unwrap_or(b.cmyk)),
        Arc::from(output),
    )
}

/// The values of four process plates through the link PSO → ISO, RelativeColorimetric with black
/// point compensation; 8 bits by the lcms formats (×257, ⌊(v·65281 + 2²³) / 2²⁴⌋).
fn pso_to_iso(plates: [Vec<u16>; 4], bits: Bits) -> [Vec<u16>; 4] {
    let space = |bytes: &[u8]| ifpdf_color::Space::from_bytes(Arc::from(bytes)).unwrap();
    let link = ifpdf_color::Link::new(
        &space(PSO),
        &space(common::ISOCOATED),
        Intent::RelativeColorimetric,
    )
    .unwrap();
    let eight = bits == Bits::Eight;
    let input: Vec<u16> = (0..plates[0].len())
        .flat_map(|i| plates.each_ref().map(|plate| plate[i]))
        .map(|v| if eight { v * 257 } else { v })
        .collect();
    let mut output = vec![0; input.len()];
    link.apply(&input, &mut output).unwrap();
    let narrow = |v: u16| match eight {
        true => ((u32::from(v) * 65281 + (1 << 23)) >> 24) as u16,
        false => v,
    };
    std::array::from_fn(|c| {
        (output.iter().skip(c).step_by(4))
            .map(|&v| narrow(v))
            .collect()
    })
}

/// T1, a CMYK proof profile (ISO 32000-2 §11.4.7, NOTE 1): a composed page under the proof PSO is the
/// page of a device with the output profile PSO, its finished process channels taken through the link
/// PSO → ISO; the spot plate is as it is, paper stays paper. The equivalent of the spot plate is that
/// of the run without the proof.
#[test]
fn k6_a_composed_page_is_the_page_of_the_proof_device() {
    let pdf = composed_page("", "", Vec::new());
    for bits in [Bits::Eight, Bits::Sixteen] {
        let all = |plates: &Plates| columns(plates, 0, 240);
        let proofed = render_with(&pdf, bits, |o| o.keys = proof(PSO));
        let device = render_with(&pdf, bits, |o| o.profiles = pso_output());
        let (ours, device) = (all(&proofed), all(&device));
        assert_eq!((ours.len(), device.len()), (5, 5), "{bits:?}: the plates");
        let expected = pso_to_iso(std::array::from_fn(|c| device[c].clone()), bits);
        for (plate, expected) in expected.iter().enumerate() {
            assert!(ours[plate] == *expected, "{bits:?}: process plate {plate}");
        }
        assert!(ours[4] == device[4], "{bits:?}: the spot plate");
        assert!(ours[4].iter().any(|&v| v != 0), "{bits:?}: no spot ink");
        assert!(ours.iter().all(|plate| plate[0] == 0), "{bits:?}: paper");
        if bits == Bits::Eight {
            let plain = render_with(&pdf, bits, |_| {});
            let of = |plates: &Plates| plates.planes[4].equivalent;
            assert!(of(&plain).is_some());
            assert_eq!(of(&proofed), of(&plain), "the equivalent of the spot plate");
        }
    }
}

/// T1, an RGB proof profile: the page without a `/Group` under the proof sRGB is the page whose
/// `/Group /CS` is that profile, without a proof. The intent by kind acts in the page space
/// (`/Perceptual ri` on the other side: the keys do not act in a group space).
#[test]
fn k6_a_composed_page_under_an_rgb_proof_is_a_page_of_that_group_space() {
    let srgb = stream("/N 3", common::SRGB);
    let pdf = composed_page("", "", Vec::new());
    let of = |ri: &str| composed_page(ICC_GROUP, ri, srgb.clone());
    for bits in [Bits::Eight, Bits::Sixteen] {
        let proofed = render_with(&pdf, bits, |o| {
            o.keys = color(|ov| {
                ov.proof = Some(Arc::from(common::SRGB));
                ov.kind_mut(Kind::Vector).intent = Some(Intent::Perceptual);
            });
        });
        let perceptual = render_with(&of("/Perceptual ri"), bits, |_| {});
        assert!(
            perceptual != render_with(&of(""), bits, |_| {}),
            "{bits:?}: the intent changes nothing — nothing is checked"
        );
        assert!(proofed == perceptual, "{bits:?}");
    }
}

/// T4: OPM 1 on a composed page under the proof PSO acts when the profile of the source is the output
/// profile (ISO: S = D) and when it is the proof profile (S = R), ISO 32000-2 §8.6.7. The backdrop
/// `0 0.6 0 0 k` keeps the components the overprinting `0.5 0 0 0 k` leaves at 0; the sum goes
/// PSO → ISO. The operands of the sum are pages of a device with the output PSO.
#[test]
fn k6_overprint_on_a_composed_page() {
    let (back, top) = (
        "0 0.6 0 0 k 30 15 30 70 re f",
        "/GS0 gs 0.5 0 0 0 k 34 15 20 70 re f",
    );
    let run = |lines: [&str; 2], cmyk: &[u8], output: &[u8], keys: Keys| {
        let states = "/ExtGState << /GS0 << /OP true /op true /OPM 1 >> /GS1 << /ca 0.5 >> >>";
        let glass = "q /GS1 gs 0 0 1 0 k 94 15 20 70 re f Q";
        let pdf = page(states, &[glass, lines[0], lines[1]], &[]);
        let plates = render_with(&pdf, Bits::Eight, |o| {
            o.profiles = with_output(output, Some(cmyk));
            o.keys = keys.clone();
        });
        probe(&plates, 44)
    };
    let plain = Keys::default;
    let returned = |ink: [u8; 4]| {
        pso_to_iso(ink.map(|v| vec![u16::from(v)]), Bits::Eight).map(|plate| plate[0] as u8)
    };
    let iso = common::ISOCOATED;

    let under = run([back, ""], iso, PSO, plain());
    let over = run(["", top], iso, PSO, plain());
    let sum = returned([over[0], under[1], under[2], under[3]]);
    assert_ne!(sum, returned(over), "S = D: no test");
    assert_eq!(run([back, top], iso, iso, proof(PSO)), sum, "S = D");

    let both = run(["", "0.5 0.6 0 0 k 34 15 20 70 re f"], PSO, PSO, plain());
    let knocked = run(["", top], PSO, PSO, plain());
    assert_ne!(returned(both), returned(knocked), "S = R: no test");
    assert_eq!(
        run([back, top], PSO, iso, proof(PSO)),
        returned(both),
        "S = R"
    );
}

/// T5: under a proof the page `/Group /CS` is compared with the proof profile. An opaque page whose
/// `/CS` is that profile is not composed (DeviceGray stays K alone, the plates are those of the page
/// without a `/Group`); one whose `/CS` is the output profile is. A `/Group` without a `/CS` changes
/// nothing on a composed page.
#[test]
fn k6_the_page_group_is_compared_with_the_proof() {
    let opaque = |cs: Option<&[u8]>| {
        let mut pdf = page(
            "",
            &["0 g 4 15 20 70 re f", "0.2 0.7 0.1 0.3 k 34 15 20 70 re f"],
            &[],
        );
        if let Some(profile) = cs {
            pdf.objects = vec![stream("/N 4", profile)];
            pdf.page
                .push_str(" /Group << /S /Transparency /CS [/ICCBased 5 0 R] >>");
        }
        render_with(&pdf, Bits::Eight, |o| o.keys = proof(PSO))
    };
    let plain = opaque(None);
    assert_eq!(gray_inks(&plain, 14), K_ALONE);
    assert!(opaque(Some(PSO)) == plain, "/CS equal to the proof profile");
    let composed = opaque(Some(common::ISOCOATED));
    assert_eq!(gray_inks(&composed, 14), [true; 4], "/CS of the output");

    let shared = |group: &str| {
        let pdf = composed_page(group, "", Vec::new());
        render_with(&pdf, Bits::Eight, |o| o.keys = proof(PSO))
    };
    assert!(
        shared(" /Group << /S /Transparency >>") == shared(""),
        "a /Group without /CS"
    );
}

/// T6, what a proof does not render: a composed page together with an output profile of an object
/// kind, and any page of an RGB device, are `render.not_ready`, each with its own text. The opaque
/// twin of the first renders. In draft the first is drawn without the output profile of the kind and
/// the item is named in `skipped`. Under `opaque` the page equals its twin without the transparency
/// keys, both with the proof.
#[test]
fn k6_what_a_proof_refuses_on_a_compositor_page() {
    // A third profile by its bytes: the output profile with another creation date (ICC.1:2022,
    // 7.2.8), so that its colours are neither those of the proof nor an equality with the output.
    let mut kind = common::ISOCOATED.to_vec();
    kind[25] ^= 1;
    let kind: Arc<[u8]> = Arc::from(kind);
    let with_kind = || {
        color(|ov| {
            ov.proof = Some(Arc::from(PSO));
            ov.kind_mut(Kind::Vector).output = Some(kind.clone());
        })
    };
    let try_with = |pdf: &Pdf, set: &dyn Fn(&mut Options)| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = gs_options(72);
        set(&mut options);
        ifpdf_render::render(&doc, &page, &options)
    };
    let refused = |outcome: Result<ifpdf_render::Rendered, Error>, text: &str| match outcome {
        Err(Error::NotReady(missing)) => {
            let item = missing.iter().find(|m| m.task == ifpdf_render::PROOF_TASK);
            assert_eq!(item.expect("the item of the proof").kinds, [text]);
        }
        other => panic!("{text}: {:?}", other.map(|_| ())),
    };
    let text = ifpdf_render::PROOF_WITH_TRANSPARENCY;
    refused(try_with(&transp(true), &|o| o.keys = with_kind()), text);
    try_with(&transp(false), &|o| o.keys = with_kind()).expect("the opaque twin");
    let draft = try_with(&transp(true), &|o| {
        o.keys = with_kind();
        o.draft = true;
    })
    .expect("the draft");
    assert!(
        draft.plates == render_with(&transp(true), Bits::Eight, |o| o.keys = proof(PSO)),
        "the draft ≠ the run without the output profile of the kind"
    );
    let named = |m: &ifpdf_render::Missing| m.task == ifpdf_render::PROOF_TASK && m.kinds == [text];
    assert!(draft.skipped.iter().any(named), "{:?}", draft.skipped);

    refused(
        try_with(&transp(true), &|o| {
            o.process = ifpdf_render::Process::Rgb;
            o.profiles = with_output(common::SRGB, None);
            o.keys = proof(PSO);
        }),
        ifpdf_render::PROOF_ON_DEVICE,
    );

    let force = |force: Force| {
        move |o: &mut Options| {
            o.keys = Keys {
                force,
                ..proof(PSO)
            }
        }
    };
    let opaque = render_with(&transp(true), Bits::Eight, force(OPAQUE));
    let twin = render_with(&transp(false), Bits::Eight, force(PLAIN));
    assert!(
        opaque == twin,
        "opaque with a proof ≠ the twin with the proof"
    );
    assert!(
        twin != render(&transp(false), PLAIN, Bits::Eight),
        "the proof changes nothing on the twin — nothing is checked"
    );
}
