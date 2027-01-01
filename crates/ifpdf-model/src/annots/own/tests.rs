//! The text of every own appearance of D2 equals the twin content that gs 10.08 draws the
//! annotation equal to (the rows below are its page 1 annotation and its page 2 twin, inside the
//! outer `q … Q`), numbers to 1e-6.
//!
use super::{
    BorderNote, OWN_CIRCLE, OWN_FREETEXT, OWN_FREETEXT_DA, OWN_INK, OWN_LINE, OWN_LOOP,
    OWN_LOOP_DRAWN, OWN_NULL_KEY, OWN_OPACITY, OWN_POLYGON, OWN_POLYLINE, OWN_RD_ORDER, OWN_SQUARE,
    OWN_SQUIGGLY, OWN_STRIKEOUT, OWN_TEXT, OWN_UNDERLINE, OWN_WIDGET, OwnAppearance, OwnDrawing,
    OwnFont, OwnKind, OwnLayout, OwnPiece, OwnText, OwnTextFont,
};
use crate::Document;
use ifpdf_cos::{Bytes, Limits};

const READ: &str = "pdf.gs_reading";
const BY: &str = "pdf.by_standard";
const REP: &str = "pdf.gs_repair";

enum Font {
    None,
    Field,
    Named(&'static str),
}

struct Row {
    name: &'static str,
    annot: &'static str,
    twin: &'static str,
    note: Option<(&'static str, &'static str)>,
    font: Font,
}

/// The own appearance of the annotation object `annot` on a 200 × 200 page.
pub(crate) fn own(annot: &str) -> OwnAppearance {
    own_noted(annot).0
}

/// [`own`] with the notes beside the drawing; object 5 is a reference to itself, 99 is missing.
fn own_noted(annot: &str) -> (OwnAppearance, Vec<BorderNote>) {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
        annot.as_bytes().to_vec(),
        b"5 0 R".to_vec(),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the file opens");
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let annotations = page.annotations().expect("the annotations read").value;
    annotations[0]
        .own_appearance_notes(&mut &doc, false)
        .expect("no error")
}

/// The pieces as the generator writes the twin: each without its outer `q … Q`; a piece at
/// opacity 0.5 starts with `/Ga gs` (the twin's `/CA 0.5 /ca 0.5` state), inside `q … Q` unless
/// it is the last.
fn as_twin(drawing: &OwnDrawing) -> String {
    let count = drawing.pieces.len();
    let mut out = Vec::new();
    for (index, piece) in drawing.pieces.iter().enumerate() {
        let inner = piece
            .text
            .strip_prefix("q ")
            .and_then(|text| text.strip_suffix(" Q"))
            .expect("a piece is inside q … Q");
        match piece.opacity {
            None => out.push(inner.to_string()),
            Some(alpha) => {
                assert_eq!(alpha, 0.5, "the twins are measured at opacity 0.5");
                if index + 1 == count {
                    out.push(format!("/Ga gs {inner}"));
                } else {
                    out.push(format!("q /Ga gs {inner} Q"));
                }
            }
        }
    }
    out.join(" ")
}

/// Whether two content texts are equal token by token, numbers to 1e-6.
fn same(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (
        a.split_whitespace().collect(),
        b.split_whitespace().collect(),
    );
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(x, y)| match (x.parse::<f64>(), y.parse::<f64>()) {
                (Ok(x), Ok(y)) => (x - y).abs() <= 1e-6,
                _ => x == y,
            })
}

const ROWS: &[Row] = &[
    Row {
        name: "sq_c",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_c_gray",
        annot: "<< /Type /Annot /Subtype /Square /C [0.5] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0.5 G 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_c_rgb",
        annot: "<< /Type /Annot /Subtype /Square /C [1 0 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 RG 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic_c",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 40 40 120 120 re f",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic_cempty",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 40 40 120 120 re f",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_rd",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /RD [10 5 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 50 45 100 110 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ic_rd",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /RD [10 5 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 50 45 100 110 re f 0 1 1 0 K 2 w 51 46 98 108 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_dash",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /BS << /W 2 /S /D /D [6 3] >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w [6 3] 0 d 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_border",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /Border [0 0 3 [4 2]] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w [4 2] 0 d 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_ca",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "sq_rd_asym",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /RD [10 20 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 50 45 100 95 re S",
        note: Some((BY, OWN_RD_ORDER)),
        font: Font::None,
    },
    Row {
        name: "p0_sq_ca_only",
        annot: "<< /Type /Annot /Subtype /Square /IC [1 1 0 0] /C [0 1 1 0] /ca 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "q /Ga gs 1 1 0 0 k 40 40 120 120 re f Q 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "p0_sq_ca_noic",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 0 1 1 0 K 4 w 40 40 120 120 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "ci_c",
        annot: "<< /Type /Annot /Subtype /Circle /C [0 1 1 0] /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 4 w 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c S",
        note: Some((READ, OWN_CIRCLE)),
        font: Font::None,
    },
    Row {
        name: "ci_ic_c",
        annot: "<< /Type /Annot /Subtype /Circle /IC [1 1 0 0] /C [0 1 1 0] /BS << /W 3 >> /Rect [30 60 170 140] /F 4 >>",
        twin: "1 1 0 0 k 30 100 m 30 122.07339 61.371567 140 100 140 c 138.628433 140 170 122.07339 170 100 c 170 77.92661 138.628433 60 100 60 c 61.371567 60 30 77.92661 30 100 c f 0 1 1 0 K 3 w 30 100 m 30 122.07339 61.371567 140 100 140 c 138.628433 140 170 122.07339 170 100 c 170 77.92661 138.628433 60 100 60 c 61.371567 60 30 77.92661 30 100 c S",
        note: Some((READ, OWN_CIRCLE)),
        font: Font::None,
    },
    Row {
        name: "ci_ca",
        annot: "<< /Type /Annot /Subtype /Circle /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 1 1 0 0 k 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c f 0 1 1 0 K 4 w 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c S",
        note: Some((READ, OWN_CIRCLE)),
        font: Font::None,
    },
    Row {
        name: "p0_ci_rd_asym",
        annot: "<< /Type /Annot /Subtype /Circle /C [0 1 1 0] /RD [10 20 10 5] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 50 92.5 m 50 118.712151 72.408263 140 100 140 c 127.591737 140 150 118.712151 150 92.5 c 150 66.287849 127.591737 45 100 45 c 72.408263 45 50 66.287849 50 92.5 c S",
        note: Some((BY, OWN_RD_ORDER)),
        font: Font::None,
    },
    Row {
        name: "pg_c",
        annot: "<< /Type /Annot /Subtype /Polygon /Vertices [50 50 150 60 100 150] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 50 50 m 150 60 l 100 150 l h S",
        note: Some((READ, OWN_POLYGON)),
        font: Font::None,
    },
    Row {
        name: "pg_ic_c",
        annot: "<< /Type /Annot /Subtype /Polygon /Vertices [50 50 150 60 100 150] /IC [1 1 0 0] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 0 k 50 50 m 150 60 l 100 150 l h f 0 1 1 0 K 3 w 50 50 m 150 60 l 100 150 l h S",
        note: Some((READ, OWN_POLYGON)),
        font: Font::None,
    },
    Row {
        name: "pg_ca",
        annot: "<< /Type /Annot /Subtype /Polygon /Vertices [50 50 150 60 100 150] /IC [1 1 0 0] /C [0 1 1 0] /CA 0.5 /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 1 1 0 0 k 50 50 m 150 60 l 100 150 l h f 0 1 1 0 K 3 w 50 50 m 150 60 l 100 150 l h S",
        note: Some((READ, OWN_POLYGON)),
        font: Font::None,
    },
    Row {
        name: "pl_c",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 40 50 m 100 150 l 160 60 l S",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "pl_plain",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 w 40 50 m 100 150 l 160 60 l S",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "li_c",
        annot: "<< /Type /Annot /Subtype /Line /L [50 60 150 140] /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 50 60 m 150 140 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_plain",
        annot: "<< /Type /Annot /Subtype /Line /L [50 60 150 140] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 w 50 60 m 150 140 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_oa",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/OpenArrow /OpenArrow] /C [0 1 1 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_ca",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /None] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_sq",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Square /Diamond] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 1 0 0 k -5 -5 10 10 re f -6 -6 12 12 re S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 1 1 0 0 k 0 -5 m 5 0 l 0 5 l -5 0 l h f 0 -6 m 6 0 l 0 6 l -6 0 l h S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_ci",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Circle /Butt] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 1 0 0 k -5 0 m -5 2.761423 -2.761423 5 0 5 c 2.761423 5 5 2.761423 5 0 c 5 -2.761423 2.761423 -5 0 -5 c -2.761423 -5 -5 -2.761423 -5 0 c f -6 0 m -6 3.313708 -3.313708 6 0 6 c 3.313708 6 6 3.313708 6 0 c 6 -3.313708 3.313708 -6 0 -6 c -3.313708 -6 -6 -3.313708 -6 0 c S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 0 -6 m 0 6 l S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_sl",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Slash /ROpenArrow] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 0 0 1 0 0 cm 0.866025 -0.5 0.5 0.866025 0 0 cm 0 -6 m 0 6 l S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l S Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_diag",
        annot: "<< /Type /Annot /Subtype /Line /L [50 60 150 140] /LE [/OpenArrow /Square] /C [0 1 1 0] /BS << /W 3 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w q 1 0 0 1 50 60 cm -0.780869 -0.624695 0.624695 -0.780869 0 0 cm -18 -12 m -2.5 0 l -18 12 l S Q q 1 0 0 1 150 140 cm 0.780869 0.624695 -0.624695 0.780869 0 0 cm 1 1 0 0 k -7.5 -7.5 15 15 re f -9 -9 18 18 re S Q 50 60 m 150 140 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "li_le_rca",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/None /RClosedArrow] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "p0_li_rca",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/RClosedArrow /None] /C [0 1 1 0] /BS << /W 2 >> /IC [1 1 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm Q 50 100 m 150 100 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "p0_li_nol",
        annot: "<< /Type /Annot /Subtype /Line /C [0 1 1 0] /BS << /W 3 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 3 w 0 0 m 1 1 l S",
        note: Some((READ, OWN_LINE)),
        font: Font::None,
    },
    Row {
        name: "ink_c",
        annot: "<< /Type /Annot /Subtype /Ink /InkList [[40 50 80 150 120 60 160 140]] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l 120 60 l 160 140 l S",
        note: Some((READ, OWN_INK)),
        font: Font::None,
    },
    Row {
        name: "ink_two",
        annot: "<< /Type /Annot /Subtype /Ink /InkList [[40 50 80 150] [120 60 160 140]] /C [0 1 1 0] /BS << /W 5 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l S 120 60 m 160 140 l S",
        note: Some((READ, OWN_INK)),
        font: Font::None,
    },
    Row {
        name: "p0_ink_ca",
        annot: "<< /Type /Annot /Subtype /Ink /InkList [[40 50 80 150 120 60 160 140]] /C [0 1 1 0] /CA 0.5 /Rect [40 40 160 160] /F 4 >>",
        twin: "/Ga gs 0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l 120 60 l 160 140 l S",
        note: Some((READ, OWN_INK)),
        font: Font::None,
    },
    Row {
        name: "ul_c",
        annot: "<< /Type /Annot /Subtype /Underline /QuadPoints [50 120 150 120 50 80 150 80] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2.5 w 50 85.714286 m 150 85.714286 l S",
        note: Some((READ, OWN_UNDERLINE)),
        font: Font::None,
    },
    Row {
        name: "ul_ccw",
        annot: "<< /Type /Annot /Subtype /Underline /QuadPoints [50 80 150 80 150 120 50 120] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 6.731456 w 64.285714 85.714286 m 164.285714 85.714286 l S",
        note: Some((READ, OWN_UNDERLINE)),
        font: Font::None,
    },
    Row {
        name: "so_c",
        annot: "<< /Type /Annot /Subtype /StrikeOut /QuadPoints [50 120 150 120 50 80 150 80] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2.5 w 50 97.142857 m 150 97.142857 l S",
        note: Some((READ, OWN_STRIKEOUT)),
        font: Font::None,
    },
    Row {
        name: "sg_c",
        annot: "<< /Type /Annot /Subtype /Squiggly /QuadPoints [50 120 150 120 50 80 150 80] /C [0 1 1 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "150 80 m 50 80 l 50 120 l 150 120 l h W n 0 1 1 0 K 1 0 0 0.555556 50 81.269841 cm 1 w 1 J 1 j 0 0 m 5 10 l 10 0 l 15 10 l 20 0 l 25 10 l 30 0 l 35 10 l 40 0 l 45 10 l 50 0 l 55 10 l 60 0 l 65 10 l 70 0 l 75 10 l 80 0 l 85 10 l 90 0 l 95 10 l 100 0 l 105 10 l 110 0 l 115 10 l 120 0 l S",
        note: Some((READ, OWN_SQUIGGLY)),
        font: Font::None,
    },
    Row {
        name: "tx_icon",
        annot: "<< /Type /Annot /Subtype /Text /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 1 40.5 141.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        note: Some((READ, OWN_TEXT)),
        font: Font::None,
    },
    Row {
        name: "tx_c_name",
        annot: "<< /Type /Annot /Subtype /Text /C [1 0 0] /Name /Comment /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 1 40.5 141.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        note: Some((READ, OWN_TEXT)),
        font: Font::None,
    },
    Row {
        name: "tx_zero",
        annot: "<< /Type /Annot /Subtype /Text /Border [0 0 0] /Rect [50 110 50 110] /F 4 >>",
        twin: "1 0 0 1 50.5 91.5 cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        note: None,
        font: Font::None,
    },
    Row {
        name: "wd_btn",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /MK << /BG [0 0 1 0] /BC [1 0 0 0] >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 0 1 0 k 40 40 120 120 re f 1 0 0 0 K 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::None,
    },
    Row {
        name: "wd_sig_bs",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /MK << /BC [0 1 0 0] >> /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 0 0 K 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::None,
    },
    Row {
        name: "wd_tx_nov",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Tx /T (t) /MK << /BG [0.75] >> /DA (/Helv 0 Tf 0 g) /Rect [40 40 160 160] /F 4 >>",
        twin: "0.75 g 40 40 120 120 re f",
        note: Some((READ, OWN_WIDGET)),
        font: Font::Field,
    },
    Row {
        name: "wd_btn_rgb",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /MK << /BG [1 1 0] /BC [0 0 1] >> /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 rg 40 40 120 120 re f 0 0 1 RG 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::None,
    },
    Row {
        name: "p0_wd_ch",
        annot: "<< /Type /Annot /Subtype /Widget /FT /Ch /T (c) /MK << /BG [0.75] /BC [1 0 0 0] >> /DA (/Helv 0 Tf 0 g) /Rect [40 40 160 160] /F 4 >>",
        twin: "0.75 g 40 40 120 120 re f 1 0 0 0 K 1 w 40 40 120 120 re S",
        note: Some((READ, OWN_WIDGET)),
        font: Font::Field,
    },
    Row {
        name: "ft_da_bad",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (Some Text) /Border [0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "",
        note: Some((REP, OWN_FREETEXT_DA)),
        font: Font::None,
    },
    Row {
        name: "ft_da_bad_c",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (Some Text) /Border [0 0 0] /C [1 0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 0 k 40 40 120 120 re f",
        note: Some((REP, OWN_FREETEXT_DA)),
        font: Font::None,
    },
    Row {
        name: "ft_da_bad_b1",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (Some Text) /Rect [40 40 160 160] /F 4 >>",
        twin: "1 w 40.5 40.5 119 119 re S",
        note: Some((REP, OWN_FREETEXT_DA)),
        font: Font::None,
    },
    Row {
        name: "ft_da_ok_b0c",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 0 k) /Border [0 0 0] /C [1 0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 0 k 40 40 120 120 re f",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::Named("Helv"),
    },
    // P2 E12: the endings with the polyline as one more subpath of each paint (`pl_le`
    // is P1's `p0_pl_le`, not drawn there).
    Row {
        name: "pl_le",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /LE [/ClosedArrow /OpenArrow] /C [0 1 1 0] /IC [1 1 0 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 40 50 m 100 150 l 160 60 l S q 1 0 0 1 40 50 cm -0.514496 -0.857493 0.857493 -0.514496 0 0 cm 0 0 m -116.619038 0 l -70.31442 97.754194 l -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k 2.6 0 m -114.019038 0 l -67.71442 97.754194 l -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q q 1 0 0 1 160 60 cm 0.5547 -0.83205 0.83205 0.5547 0 0 cm -58.243521 -105.393037 m -108.166538 0 l 0 0 l -12 -8 m -1.666667 0 l -12 8 l S Q",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "pl_le_noic",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /LE [/ClosedArrow /OpenArrow] /C [0 1 1 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 40 50 m 100 150 l 160 60 l S q 1 0 0 1 40 50 cm -0.514496 -0.857493 0.857493 -0.514496 0 0 cm 0 0 m -116.619038 0 l -70.31442 97.754194 l -12 -8 m -1.666667 0 l -12 8 l h S Q q 1 0 0 1 160 60 cm 0.5547 -0.83205 0.83205 0.5547 0 0 cm -58.243521 -105.393037 m -108.166538 0 l 0 0 l -12 -8 m -1.666667 0 l -12 8 l S Q",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "pl_le_sq_ci",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /LE [/Square /Circle] /C [0 1 1 0] /IC [1 1 0 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 40 50 m 100 150 l 160 60 l S q 1 0 0 1 40 50 cm -0.514496 -0.857493 0.857493 -0.514496 0 0 cm 1 1 0 0 k 0 0 m -116.619038 0 l -70.31442 97.754194 l -5 -5 10 10 re f 0 0 m -116.619038 0 l -70.31442 97.754194 l -6 -6 12 12 re S Q q 1 0 0 1 160 60 cm 0.5547 -0.83205 0.83205 0.5547 0 0 cm 1 1 0 0 k -58.243521 -105.393037 m -108.166538 0 l 0 0 l -5 0 m -5 2.761423 -2.761423 5 0 5 c 2.761423 5 5 2.761423 5 0 c 5 -2.761423 2.761423 -5 0 -5 c -2.761423 -5 -5 -2.761423 -5 0 c f -58.243521 -105.393037 m -108.166538 0 l 0 0 l -6 0 m -6 3.313708 -3.313708 6 0 6 c 3.313708 6 6 3.313708 6 0 c 6 -3.313708 3.313708 -6 0 -6 c -3.313708 -6 -6 -3.313708 -6 0 c S Q",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    Row {
        name: "pl_le_sl_rca",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /LE [/Slash /RClosedArrow] /C [0 1 1 0] /IC [1 1 0 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 40 50 m 100 150 l 160 60 l S q 1 0 0 1 40 50 cm -0.514496 -0.857493 0.857493 -0.514496 0 0 cm 1 0 0 1 0 0 cm 0.866025 -0.5 0.5 0.866025 0 0 cm 0 0 m -100.995049 -58.309519 l -109.771171 49.500405 l 0 -6 m 0 6 l S Q q 1 0 0 1 160 60 cm 0.5547 -0.83205 0.83205 0.5547 0 0 cm 1 0 0 1 0 0 cm -1 0 0 -1 0 0 cm 58.243521 105.393037 m 108.166538 0 l 0 0 l -12 -8 m -1.666667 0 l -12 8 l h S 1 0 0 1 -2.6 0 cm 1 1 0 0 k 60.843521 105.393037 m 110.766538 0 l 2.6 0 l -8.4 -5.9 m -0.833333 0 l -8.4 5.9 l h f Q",
        note: Some((READ, OWN_POLYLINE)),
        font: Font::None,
    },
    // P2 E4: the border in T (A60).
    Row {
        name: "ft_bc_rg",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (1 0 0 rg) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 RG 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
    Row {
        name: "ft_bc_RG",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (1 0 0 RG) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
    Row {
        name: "ft_bc_rg_RG",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (1 0 0 rg 0 0 1 RG) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 RG 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
    Row {
        name: "ft_bc_k",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (0 0 1 0 k) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 0 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
    Row {
        name: "ft_bc_c_tf",
        annot: "<< /Type /Annot /Subtype /FreeText /C [1 1 0] /DA (/Helv 12 Tf) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 rg 40 40 120 120 re f 1 1 0 RG 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::Named("Helv"),
    },
    Row {
        name: "ft_bc_c_RG",
        annot: "<< /Type /Annot /Subtype /FreeText /C [1 1 0] /DA (0 0 1 RG) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 rg 40 40 120 120 re f 1 1 0 RG 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
    Row {
        name: "ft_bc_c_noda",
        annot: "<< /Type /Annot /Subtype /FreeText /C [1 1 0] /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 1 0 rg 40 40 120 120 re f 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
    Row {
        name: "ft_da_tc",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (/Helv 12 Tf 2 Tc 1 0 0 rg) /Border [0 0 4] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 RG 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::Named("Helv"),
    },
    Row {
        name: "ft_da_color",
        annot: "<< /Type /Annot /Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg) /Border [0 0 1] /Rect [40 40 160 160] /F 4 >>",
        twin: "0 0 1 RG 1 w 40.5 40.5 119 119 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::Named("Helv"),
    },
    // P2 E11: a line ending's wrong `/IC` (A64).
    Row {
        name: "li_ic_c2",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/Circle /Square] /C [0 1 1 0] /IC [1 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm Q 50 100 m 150 100 l S",
        note: Some((READ, super::OWN_LINE_IC)),
        font: Font::None,
    },
    Row {
        name: "li_carr_ic2",
        annot: "<< /Type /Annot /Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /Circle] /C [0 1 1 0] /IC [1 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w q 1 0 0 1 50 100 cm -1 0 0 -1 0 0 cm -12 -8 m -1.666667 0 l -12 8 l h S Q q 1 0 0 1 150 100 cm 1 0 0 1 0 0 cm Q 50 100 m 150 100 l S",
        note: Some((READ, super::OWN_LINE_IC)),
        font: Font::None,
    },
    Row {
        name: "pl_ic2",
        annot: "<< /Type /Annot /Subtype /PolyLine /Vertices [40 50 100 150 160 60] /LE [/Circle /ClosedArrow] /C [0 1 1 0] /IC [1 0] /BS << /W 2 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 2 w 40 50 m 100 150 l 160 60 l S q 1 0 0 1 40 50 cm -0.514496 -0.857493 0.857493 -0.514496 0 0 cm Q q 1 0 0 1 160 60 cm 0.5547 -0.83205 0.83205 0.5547 0 0 cm -58.243521 -105.393037 m -108.166538 0 l 0 0 l -12 -8 m -1.666667 0 l -12 8 l h S Q",
        note: Some((READ, super::OWN_POLYLINE_IC)),
        font: Font::None,
    },
    Row {
        name: "p0_ft_noda",
        annot: "<< /Type /Annot /Subtype /FreeText /C [1 0 0 0] /Rect [40 40 160 160] /F 4 >>",
        twin: "1 0 0 0 k 40 40 120 120 re f 1 w 40.5 40.5 119 119 re S",
        note: Some((READ, OWN_FREETEXT)),
        font: Font::None,
    },
];

#[test]
fn own_appearance_is_the_twin_content() {
    for row in ROWS {
        let OwnAppearance::Drawn(drawing) = own(row.annot) else {
            panic!("{}: drawn", row.name);
        };
        let text = as_twin(&drawing);
        assert!(
            same(&text, row.twin),
            "{}:\n  {text}\n  {}",
            row.name,
            row.twin
        );
        let note = drawing.note.map(|note| (note.code, note.text));
        assert_eq!(note, row.note, "{}: the note", row.name);
        let font = match &row.font {
            Font::None => None,
            Font::Field => Some(OwnFont {
                name: None,
                missing: super::OWN_WIDGET_FONT,
            }),
            Font::Named(name) => Some(OwnFont {
                name: Some(name.as_bytes().to_vec()),
                missing: super::OWN_FREETEXT_FONT,
            }),
        };
        assert_eq!(drawing.font, font, "{}: the font", row.name);
    }
    // A key gs does not read gives the drawing of the dictionary without it; one row per class,
    // on one subtype of its class.
    let annot = |body: &str| format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
    for (name, with, without) in [
        (
            "be_ci",
            "/Subtype /Circle /C [1 0 0] /Border [0 0 4] /BE << /S /C /I 2 >>",
            "/Subtype /Circle /C [1 0 0] /Border [0 0 4]",
        ),
        (
            "rd_ink",
            "/Subtype /Ink /C [1 0 0] /InkList [[50 50 100 150 150 50]] /RD [10 10 10 10]",
            "/Subtype /Ink /C [1 0 0] /InkList [[50 50 100 150 150 50]]",
        ),
        (
            "wd_mkr90",
            "/Subtype /Widget /FT /Btn /T (b) /MK << /BG [0 1 0] /BC [1 0 0] /R 90 >>",
            "/Subtype /Widget /FT /Btn /T (b) /MK << /BG [0 1 0] /BC [1 0 0] >>",
        ),
        (
            "ft_it_foo",
            "/Subtype /FreeText /Border [0 0 2] /DA (0 0 1 rg) /CL [10 10 40 40] /IT /Foo",
            "/Subtype /FreeText /Border [0 0 2] /DA (0 0 1 rg) /CL [10 10 40 40]",
        ),
        (
            "ce_pl",
            "/Subtype /PolyLine /Border [0 0 3] /Vertices [50 50 100 150 150 50] /C []",
            "/Subtype /PolyLine /Border [0 0 3] /Vertices [50 50 100 150 150 50]",
        ),
        (
            "ic_e_sq_n",
            "/Subtype /Square /C [1 0 0] /Border [0 0 4] /IC []",
            "/Subtype /Square /C [1 0 0] /Border [0 0 4]",
        ),
        (
            "path_pg_v",
            "/Subtype /Polygon /C [1 0 0] /Border [0 0 3] /Vertices [50 50 150 60 100 150] /IC [0 0 1] /Path [[50 50] [100 150] [150 50]]",
            "/Subtype /Polygon /C [1 0 0] /Border [0 0 3] /Vertices [50 50 150 60 100 150] /IC [0 0 1]",
        ),
    ] {
        let drawn = own(&annot(with));
        assert!(
            matches!(drawn, OwnAppearance::Drawn(_)),
            "{name}: {drawn:?}"
        );
        assert_eq!(drawn, own(&annot(without)), "{name}");
    }
    // `FreeText` `/DA` (D5: `ft_da_w`, `ft_da_2tf`, `ft_da_cs`, `ft_da_tfstr`; D9 `eq`:
    // `ft_da_join_cl`, the operator read as absent).
    let ft = |da: &str, more: &str| {
        annot(&format!(
            "/Subtype /FreeText /Contents (Hy) /Border [0 0 2] /DA ({da}){more} \
             /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
             /TiBo << /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >> >> >>"
        ))
    };
    for (name, with, without, more) in [
        (
            "ft_da_w",
            "/Helv 12 Tf 0 0 1 rg 5 w",
            "/Helv 12 Tf 0 0 1 rg",
            "",
        ),
        (
            "ft_da_2tf",
            "/Helv 12 Tf /TiBo 20 Tf 0 0 1 rg",
            "/TiBo 20 Tf 0 0 1 rg",
            "",
        ),
        (
            "ft_da_cs",
            "/Helv 12 Tf /DeviceRGB cs 0 0 1 sc",
            "/Helv 12 Tf 0 0 1 rg",
            "",
        ),
        // The initial colour of a space (ISO 32000-2 Table 73, `cs`), and of a page.
        (
            "cs alone",
            "/Helv 12 Tf 1 0 0 rg /DeviceCMYK cs",
            "/Helv 12 Tf 0 0 0 1 k",
            "",
        ),
        ("sc alone", "/Helv 12 Tf 0.5 sc", "/Helv 12 Tf 0.5 g", ""),
        // The colour for strokes, as `RG` (A60).
        (
            "CS",
            "/Helv 12 Tf 0 0 1 rg /S CS 1 SCN",
            "/Helv 12 Tf 0 0 1 rg",
            "",
        ),
        ("ft_da_tfstr", "(Helv) 12 Tf 0 0 1 rg", "0 0 1 rg", ""),
        (
            "ft_da_join_cl",
            "/Helv 12 Tf 0 0 1 rg 1 j",
            "/Helv 12 Tf 0 0 1 rg",
            " /CL [10 10 40 40]",
        ),
    ] {
        let drawn = own(&ft(with, more));
        assert!(
            matches!(drawn, OwnAppearance::Drawn(_)),
            "{name}: {drawn:?}"
        );
        assert_eq!(drawn, own(&ft(without, more)), "{name}");
    }
    // `/Rotate 90.0` (`ft_rot_real`): the drawing of `/Rotate 90`, with its note.
    let (OwnAppearance::Drawn(real), OwnAppearance::Drawn(whole)) = (
        own(&ft("/Helv 12 Tf 0 0 1 rg", " /Rotate 90.0")),
        own(&ft("/Helv 12 Tf 0 0 1 rg", " /Rotate 90")),
    ) else {
        panic!("ft_rot_real: not drawn");
    };
    assert_eq!(real.pieces, whole.pieces, "ft_rot_real");
    assert_eq!(
        real.note.map(|note| (note.code, note.text)),
        Some((REP, super::OWN_FREETEXT_ROTATE)),
        "ft_rot_real: the note"
    );
    // Widget field text (D5: `wd_da_w`, `wd_da_2tf`; D9 `eq`: `wd_bom8`):
    // the text the run lays out, of the field read with the key and without it.
    let field = |v: &str| {
        let OwnAppearance::Drawn(drawing) = own(&annot(&format!(
            "/Subtype /Widget /FT /Tx /T (f) /V {v} /DA (/Helv 12 Tf 0 0 1 rg)"
        ))) else {
            panic!("{v}: not drawn");
        };
        drawing
            .pieces
            .into_iter()
            .find_map(|piece| match piece.kind {
                OwnKind::Field(field) => Some(field),
                _ => None,
            })
            .expect("a field piece")
    };
    let plain = field("(Hy field)");
    let da = b"/Helv 12 Tf 0 0 1 rg".as_slice();
    for (name, got, want) in [
        (
            "wd_da_w",
            plain.text(b"/Helv 12 Tf 0 0 1 rg 3 w", 0, 0, None),
            plain.text(da, 0, 0, None),
        ),
        (
            "wd_da_2tf",
            plain.text(b"/Helv 12 Tf /TiBo 20 Tf 0 0 1 rg", 0, 0, None),
            plain.text(b"/TiBo 20 Tf 0 0 1 rg", 0, 0, None),
        ),
        (
            "a device cs of a widget",
            plain.text(
                b"/Helv 12 Tf /S cs 1 scn /DeviceRGB cs 0 0 1 sc",
                0,
                0,
                None,
            ),
            plain.text(da, 0, 0, None),
        ),
    ] {
        assert!(got.is_some(), "{name}: drawn");
        assert_eq!(got, want, "{name}");
    }
    // `wd_comb`: the cells are those of the run, which reads the flag.
    let comb = plain.text(da, 1, 1 << 24, Some(12)).expect("wd_comb");
    assert!(
        matches!(comb.layout, OwnLayout::Comb { field, cells: 12, q: 1 } if field == plain.rect),
        "wd_comb: {:?}",
        comb.layout
    );
    let bom8 = field("<EFBBBF4879>")
        .text(da, 0, 0, None)
        .expect("wd_bom8: drawn");
    assert_eq!(
        bom8.bytes, b"\xEF\xBB\xBFHy",
        "wd_bom8: three WinAnsi codes, then Hy"
    );
    // The run drops a UTF-16BE mark, by a rule of its own for a multi-line field; here the
    // value stays whole for both (`wd_bom16`).
    for ff in [0, 1 << 12] {
        let bom16 = field("<FEFF00480079>")
            .text(da, 0, ff, None)
            .expect("wd_bom16: drawn");
        assert_eq!(bom16.bytes, b"\xFE\xFF\x00H\x00y", "wd_bom16");
    }
    // Nothing, silently (D5: `ce_ink`, `w0_ln`); with a note (D7: `st_unk`, `path_pg`).
    for (name, body, note) in [
        (
            "ce_ink",
            "/Subtype /Ink /InkList [[50 50 100 150 150 50]] /C []",
            None,
        ),
        (
            "w0_ln",
            "/Subtype /Line /C [1 0 0] /BS << /W 0 >> /L [50 50 150 150] /LE [/Circle /Square] /IC [0 0 1]",
            None,
        ),
        (
            "st_unk",
            "/Subtype /Stamp /Name /Foo",
            Some((REP, super::OWN_STAMP_UNKNOWN)),
        ),
        (
            "path_pg",
            "/Subtype /Polygon /C [1 0 0] /Path [[50 50] [100 150] [150 50]] /IC [0 0 1]",
            Some((READ, super::OWN_POLYGON_PATH)),
        ),
    ] {
        let note = note.map(|(code, text)| super::BorderNote { code, text });
        assert_eq!(own(&annot(body)), OwnAppearance::Empty(note), "{name}");
    }
    // A vertex outside `/Rect`, drawn unclipped.
    let OwnAppearance::Drawn(drawing) = own(&annot(
        "/Subtype /Polygon /C [1 0 0] /Border [0 0 3] /Vertices [20 50 150 60 100 190] /IC [0 0 1]",
    )) else {
        panic!("pg_ic_out: not drawn");
    };
    // The twin of `pg_ic_out_c`.
    let twin =
        "0 0 1 rg 20 50 m 150 60 l 100 190 l h f 1 0 0 RG 3 w 20 50 m 150 60 l 100 190 l h S";
    assert!(same(&as_twin(&drawing), twin), "pg_ic_out: no clip");
}

/// The shapes left *not drawn here* (P2): P1's `p0_pl_le` is drawn now (the `pl_le` row), a single
/// `/LE` name of a `PolyLine` is not; `/BE`, `/Path`, `/MK /R` not 0; P2 E4: a `FreeText` `/DA`
/// with `w`, two `Tf` or a fill colour of 2 numbers (the `ft_da_color` row of P1 is drawn now,
/// above); one row per P2 rule the model decides. P1's `hl_c` is drawn now
/// (`highlight_is_one_group_per_quadrilateral`), `sq_c2` stops after its fill
/// (`a_wrong_colour_stops_after_the_drawing`), `ft_contents` is drawn
/// (`text_pieces_are_the_twin_layout`, `ft_text_ca`).
#[test]
fn own_appearance_leaves_the_unmeasured_shapes() {
    for (name, body) in [
        (
            "ft_it_nocl",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /IT /FreeTextCallout",
        ),
        (
            "ft_cl_notes",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /CL [10 10 100 100] /IT /FreeTextCallout /LE [/Circle] /IC [1 0]",
        ),
        (
            "wd_v_name",
            "/Subtype /Widget /FT /Tx /T (f) /V /x /DA (/Helv 12 Tf)",
        ),
        ("pp_closed", "/Subtype /Popup /Contents (x) /T (Me)"),
        (
            "ft_da_rg2",
            "/Subtype /FreeText /DA (/Helv 12 Tf 0 1 rg) /Border [0 0 1]",
        ),
    ] {
        let annot = format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
        assert_eq!(own(&annot), OwnAppearance::Other, "{name}");
    }
    // A `FreeText` is drawn at every size, with a `Tz` too.
    for size in [52.0, 300.0] {
        let OwnAppearance::Drawn(drawing) = own(&format!(
            "<< /Type /Annot /Subtype /FreeText /DA (/Helv {size} Tf 50 Tz) /Contents (x) /Rect [40 \
             40 160 160] /F 4 >>"
        )) else {
            panic!("{size}: not drawn");
        };
        assert!(
            (drawing.pieces.iter())
                .any(|piece| matches!(&piece.kind, OwnKind::Text(text) if text.size == size)),
            "{size}: {:?}",
            drawing.pieces
        );
    }
}

/// The own appearance of `annot` with the objects `extra` from number 5 on; the page has the
/// content stream 5 when `contents`.
fn own_with(annot: &str, extra: &[&str]) -> OwnAppearance {
    own_read(annot, extra, false)
}

/// [`own_with`] of a document opened with the gs reading when `gs`.
fn own_read(annot: &str, extra: &[&str], gs: bool) -> OwnAppearance {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] /Contents 5 0 R >>"
            .to_vec(),
        annot.as_bytes().to_vec(),
    ];
    objects.extend(extra.iter().map(|object| object.as_bytes().to_vec()));
    let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
    let doc = if gs {
        Document::open_gs_reading(bytes, &Limits::default(), ifpdf_cos::Repair::off())
    } else {
        Document::open(bytes, &Limits::default())
    }
    .expect("the file opens");
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let annotations = page.annotations().expect("the annotations read").value;
    annotations[0].own_appearance(&mut &doc).expect("no error")
}

/// The inner text of a plain piece.
fn inner(piece: &OwnPiece) -> &str {
    assert_eq!(piece.kind, OwnKind::Plain, "a plain piece");
    piece
        .text
        .strip_prefix("q ")
        .and_then(|text| text.strip_suffix(" Q"))
        .expect("a piece is inside q … Q")
}

/// A colour of a wrong form keeps what the subtype drew before it (the twin of what gs draws),
/// then stops, its text naming the subtype and the key; nothing drawn before it: no piece.
///
#[test]
fn a_wrong_colour_stops_after_the_drawing() {
    for (name, body, twin, key) in [
        (
            "sq_ic_c2",
            "/Subtype /Square /IC [1 1 0 0] /C [1 0] /BS << /W 4 >>",
            "1 1 0 0 k 40 40 120 120 re f",
            0,
        ),
        (
            "sq_c2",
            "/Subtype /Square /IC [1 1 0 0] /C [1 0 0 0 0] /BS << /W 4 >>",
            "1 1 0 0 k 40 40 120 120 re f",
            0,
        ),
        (
            "ci_ic_c2",
            "/Subtype /Circle /IC [1 1 0 0] /C [1 0] /BS << /W 4 >>",
            "1 1 0 0 k 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c f",
            2,
        ),
        (
            "pg_ic_c2",
            "/Subtype /Polygon /Vertices [50 50 150 60 100 150] /IC [1 1 0 0] /C [1 0] /BS << /W 3 >>",
            "1 1 0 0 k 50 50 m 150 60 l 100 150 l h f",
            4,
        ),
        (
            "wd_bc_c2",
            "/Subtype /Widget /FT /Btn /T (b) /MK << /BG [0.75] /BC [1 0] >>",
            "0.75 g 40 40 120 120 re f",
            16,
        ),
        ("sq_c2_ic", "/Subtype /Square /IC [1 0] /C [1 0 0]", "", 1),
        ("sq_c_name", "/Subtype /Square /C /Red", "", 0),
        (
            "ci_c2_ic",
            "/Subtype /Circle /IC [(a) 0 0] /C [1 0 0]",
            "",
            3,
        ),
        (
            "pg_c2_ic",
            "/Subtype /Polygon /Vertices [50 50 150 60 100 150] /IC [1 0]",
            "",
            5,
        ),
        (
            "li_c2",
            "/Subtype /Line /L [50 100 150 100] /C [1 0]",
            "",
            6,
        ),
        (
            "pl_c2",
            "/Subtype /PolyLine /Vertices [40 50 100 150] /C [1 0]",
            "",
            7,
        ),
        (
            "ink_c2",
            "/Subtype /Ink /InkList [[50 50 150 150]] /C [1 0]",
            "",
            8,
        ),
        (
            "hl_c2",
            "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80] /C [1 0]",
            "",
            9,
        ),
        (
            "ul_c2",
            "/Subtype /Underline /QuadPoints [50 120 150 120 50 80 150 80] /C [1 0]",
            "",
            10,
        ),
        (
            "so_c2",
            "/Subtype /StrikeOut /QuadPoints [50 120 150 120 50 80 150 80] /C [1 0]",
            "",
            11,
        ),
        (
            "sg_c2",
            "/Subtype /Squiggly /QuadPoints [50 120 150 120 50 80 150 80] /C [1 0]",
            "",
            12,
        ),
        (
            "ft_c2",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /C [1 0]",
            "",
            13,
        ),
        (
            "pp_self_c2",
            "/Subtype /Popup /Open true /Contents (x) /C [1 0]",
            "",
            14,
        ),
        (
            "wd_bg_c2",
            "/Subtype /Widget /FT /Btn /T (b) /MK << /BG [1 0] /BC [0 0 1] >>",
            "",
            15,
        ),
    ] {
        let annot = format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
        let OwnAppearance::Halted(drawing, stop) = own(&annot) else {
            panic!("{name}: drawn, then a stop");
        };
        let text: Vec<&str> = drawing.pieces.iter().map(inner).collect();
        assert!(same(&text.join(" "), twin), "{name}: {text:?}");
        assert_eq!(stop, super::OWN_WRONG_COLOR[key], "{name}: the text");
    }
    // A65: the page as D, its `/Contents` a stream: the window and its frame, then the stop.
    let OwnAppearance::Halted(drawing, stop) = own_with(
        "<< /Type /Annot /Subtype /Popup /Open true /P 3 0 R /Contents (Own) /T (Me) /C [1 0 0] /Rect [40 40 160 160] /F 4 >>",
        &["<< /Length 0 >>\nstream\n\nendstream"],
    ) else {
        panic!("pp_page: drawn, then a stop");
    };
    assert!(
        same(
            inner(&drawing.pieces[0]),
            "0.05 w 1 g 40 40 120 120 re f 0 G 40 40 120 120 re S"
        ),
        "pp_page"
    );
    assert_eq!(
        (drawing.pieces.len(), stop),
        (1, super::OWN_POPUP_PAGE),
        "pp_page"
    );
}

/// The drawing equals the twin content or the drawing of the twin dictionary gs draws equal; the
/// `FreeText` `/RD` by ISO 32000-2 Table 177 equals the dictionary with `/Rect` cut in that order.
///
///
#[test]
fn own_geometry_is_the_twin_content() {
    let annot = |body: &str| format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
    // `path_pl_c`, `path_ink_round`: the content twins. Those of `s316_gen.py` and
    // `s316_more_gen.py`, a rotated ending as two `cm`.
    for (name, body, twin) in [
        (
            "ple1",
            "/Subtype /PolyLine /C [1 0 0] /Path [[50 50] [100 150] [150 50]] /IC [0 0 1] /LE [/Square /Diamond] /BS << /W 1 >>",
            "1 0 0 RG 1 w 50 50 m 100 150 l 150 50 l S 1 w q 1 0 0 1 50 50 cm -0.4472136 -0.8944272 0.8944272 -0.4472136 0 0 cm 0 0 1 rg -2.5 -2.5 5 5 re f -3 -3 6 6 re S Q q 1 0 0 1 150 50 cm 0.4472136 -0.8944272 0.8944272 0.4472136 0 0 cm 0 0 1 rg 0 -2.5 m 2.5 0 l 0 2.5 l -2.5 0 l h f 0 -3 m 3 0 l 0 3 l -3 0 l h S Q",
        ),
        (
            "ple3",
            "/Subtype /PolyLine /C [1 0 0] /Path [[50 50] [100 150] [150 50]] /IC [0 0 1] /LE [/Square /Diamond] /BS << /W 3 >>",
            "1 0 0 RG 1 w 50 50 m 100 150 l 150 50 l S 3 w q 1 0 0 1 50 50 cm -0.4472136 -0.8944272 0.8944272 -0.4472136 0 0 cm 0 0 1 rg -7.5 -7.5 15 15 re f -9 -9 18 18 re S Q q 1 0 0 1 150 50 cm 0.4472136 -0.8944272 0.8944272 0.4472136 0 0 cm 0 0 1 rg 0 -7.5 m 7.5 0 l 0 7.5 l -7.5 0 l h f 0 -9 m 9 0 l 0 9 l -9 0 l h S Q",
        ),
        (
            "plc",
            "/Subtype /PolyLine /C [1 0 0] /Path [[50 50] [60 150 140 150 150 50]] /IC [0 0 1] /LE [/Square /Diamond]",
            "1 0 0 RG 1 w 50 50 m 60 150 140 150 150 50 c S 1 w q 1 0 0 1 50 50 cm -0.0995037 -0.9950372 0.9950372 -0.0995037 0 0 cm 0 0 1 rg -2.5 -2.5 5 5 re f -3 -3 6 6 re S Q q 1 0 0 1 150 50 cm 0.0995037 -0.9950372 0.9950372 0.0995037 0 0 cm 0 0 1 rg 0 -2.5 m 2.5 0 l 0 2.5 l -2.5 0 l h f 0 -3 m 3 0 l 0 3 l -3 0 l h S Q",
        ),
        (
            "sh_ink_nobs",
            "/Subtype /Ink /C [1 0 0] /Path [[50 50] [100 150] [150 50]]",
            "1 0 0 RG 1 w 1 J 1 j 50 50 m 100 150 l 150 50 l S",
        ),
        (
            "sh_ink_border",
            "/Subtype /Ink /C [1 0 0] /Path [[50 50] [100 150] [150 50]] /Border [0 0 3]",
            "1 0 0 RG 3 w 1 J 1 j 50 50 m 100 150 l 150 50 l S",
        ),
        (
            "sh_ink_curve",
            "/Subtype /Ink /C [1 0 0] /BS << /W 3 >> /Path [[50 50] [60 150 140 150 150 50]]",
            "1 0 0 RG 3 w 1 J 1 j 50 50 m 60 150 140 150 150 50 c S",
        ),
        (
            "sh_ln0_bd_le_f",
            "/Subtype /Line /L [50 50 150 150] /C [1 0 0] /Border [0 0 0] /IC [0 0 1] /LE [/Square /Diamond]",
            "1 0 0 1 50 50 cm -0.7071068 -0.7071068 0.7071068 -0.7071068 0 0 cm 0 0 1 rg -2.5 -2.5 5 5 re f 1 0 0 1 150 150 cm 0.7071068 0.7071068 -0.7071068 0.7071068 0 0 cm 0 0 1 rg 0 -2.5 m 2.5 0 l 0 2.5 l -2.5 0 l h f",
        ),
        (
            "sh_ln0_bd_le_nc_f",
            "/Subtype /Line /L [50 50 150 150] /Border [0 0 0] /IC [0 0 1] /LE [/Square /Diamond]",
            "1 0 0 1 50 50 cm -0.7071068 -0.7071068 0.7071068 -0.7071068 0 0 cm 0 0 1 rg -2.5 -2.5 5 5 re f 1 0 0 1 150 150 cm 0.7071068 0.7071068 -0.7071068 0.7071068 0 0 cm 0 0 1 rg 0 -2.5 m 2.5 0 l 0 2.5 l -2.5 0 l h f",
        ),
        (
            "ln_neg",
            "/Subtype /Line /L [50 50 150 150] /BS << /W -2 >> /IC [0 0 1] /LE [/Square /Diamond]",
            "1 0 0 1 50 50 cm -0.7071068 -0.7071068 0.7071068 -0.7071068 0 0 cm 0 0 1 rg -5 -5 10 10 re f 1 0 0 1 150 150 cm 0.7071068 0.7071068 -0.7071068 0.7071068 0 0 cm 0 0 1 rg 0 -5 m 5 0 l 0 5 l -5 0 l h f",
        ),
        (
            "path_pl_c",
            "/Subtype /PolyLine /C [1 0 0] /Path [[50 50] [60 150 140 150 150 50]]",
            "1 0 0 RG 1 w 50 50 m 60 150 140 150 150 50 c S",
        ),
        (
            "path_ink_round",
            "/Subtype /Ink /C [1 0 0] /BS << /W 3 >> /Path [[50 50] [100 150] [150 50]]",
            "1 0 0 RG 3 w 1 J 1 j 50 50 m 100 150 l 150 50 l S",
        ),
    ] {
        let OwnAppearance::Drawn(drawing) = own(&annot(body)) else {
            panic!("{name}: drawn");
        };
        assert!(
            same(&as_twin(&drawing), twin),
            "{name}: {}",
            as_twin(&drawing)
        );
    }
    // The note of a negative width; nothing, silently, and nothing with that note without an
    // ending that fills.
    let line = "/Subtype /Line /L [50 50 150 150]";
    let le = "/IC [0 0 1] /LE [/Square /Diamond]";
    let negative = BorderNote {
        code: REP,
        text: super::OWN_LINE_NEGATIVE,
    };
    let OwnAppearance::Drawn(drawing) = own(&annot(&format!("{line} /BS << /W -2 >> {le}"))) else {
        panic!("ln_neg: drawn");
    };
    assert_eq!(drawing.note, Some(negative), "ln_neg: the note");
    for (body, note) in [
        ("/C [1 0 0] /Border [0 0 0]".to_string(), None),
        ("/Border [0 0 0]".to_string(), None),
        ("/BS << /W 0 >>".to_string(), None),
        (format!("/BS << /W 0 >> {le}"), None),
        (
            "/BS << /W -2 >> /IC [0 0 1] /LE [/Butt /None]".to_string(),
            Some(negative),
        ),
    ] {
        let found = own(&annot(&format!("{line} {body}")));
        assert_eq!(found, OwnAppearance::Empty(note), "{body}");
    }
    // `sh_hl_*`: an arc of length 0 is its point; `sh_hls_*`: the same contour stroked.
    for (name, quads, contour) in [
        (
            "r",
            "110 140 190 140 110 60 190 140",
            "190 140 m 190 140 l 110 60 l 103.434367 72.310563 100 86.048029 100 100 c 100 113.951971 103.434367 127.689437 110 140 c h",
        ),
        (
            "l",
            "110 140 190 140 110 140 190 60",
            "190 140 m 196.565633 127.689437 200 113.951971 200 100 c 200 86.048029 196.565633 72.310563 190 60 c 110 140 l 110 140 l h",
        ),
        (
            "both",
            "110 140 190 60 110 140 190 60",
            "190 60 m 190 60 l 110 140 l 110 140 l h",
        ),
    ] {
        let body = format!("/Subtype /Highlight /C [1 1 0] /QuadPoints [{quads}]");
        let OwnAppearance::Drawn(drawing) = own(&annot(&body)) else {
            panic!("hl_{name}: drawn");
        };
        let [group] = drawing.pieces.as_slice() else {
            panic!("hl_{name}: one group");
        };
        let twin = format!("q 1 1 0 rg {contour} f Q");
        assert!(same(&group.text, &twin), "hl_{name}: {}", group.text);
        let stroked = group.opaque().expect("a group");
        let twin = format!("1 1 0 RG 1 w 1 J {contour} S");
        assert!(same(inner(&stroked), &twin), "hls_{name}: {}", stroked.text);
    }
    // `sh_teeth`: 160,000 teeth are drawn, two `l` each; above 1,000,000 none is, and none is
    // written before they are counted (4e12).
    let squiggly = |y: &str| {
        own(&annot(&format!(
            "/Subtype /Squiggly /C [1 0 0] /QuadPoints [20 {y} 180 {y} 20 100 180 100]"
        )))
    };
    let OwnAppearance::Drawn(drawing) = squiggly("100.004") else {
        panic!("sh_teeth: drawn");
    };
    let words = drawing
        .pieces
        .iter()
        .flat_map(|piece| piece.text.split(' '));
    let lines = words.filter(|word| *word == "l").count();
    assert!((320_000..320_010).contains(&lines), "sh_teeth: {lines}");
    for y in ["100.0006", "100.00000000016"] {
        assert_eq!(squiggly(y), OwnAppearance::Other, "{y}");
    }
    // `ft_da_w_cl`, `ft_da_d_cl`, `ft_da_cap_cl`: as without the operator, with the note;
    // `sh_rot_*`: a `/Rotate` with a fraction as a name.
    let ft = |da: &str, rest: &str| {
        own_noted(&annot(&format!(
            "/Subtype /FreeText /DA (/Helv 12 Tf {da} 0 0 1 rg) /Contents (Hy) {rest}"
        )))
    };
    let cl = "/BS << /W 2 >> /IT /FreeTextCallout /CL [10 10 40 40]";
    let (twin, silent) = ft("", cl);
    assert!(matches!(twin, OwnAppearance::Drawn(_)) && silent.is_empty());
    for op in ["5 w", "[3] 0 d", "2 J"] {
        let (found, notes) = ft(op, cl);
        assert_eq!(found, twin, "{op}");
        let notes: Vec<_> = notes.iter().map(|note| (note.code, note.text)).collect();
        assert_eq!(notes, [(BY, super::OWN_FREETEXT_DA_LINE)], "{op}");
    }
    let (name, _) = ft("", "/Rotate /a");
    assert!(matches!(name, OwnAppearance::Halted(..)), "{name:?}");
    for turn in ["45.5", "90.5"] {
        assert_eq!(ft("", &format!("/Rotate {turn}")).0, name, "{turn}");
    }
    // `le1_pl`: one `/LE` name as `[name /None]`, its note.
    let pl = "/Subtype /PolyLine /C [1 0 0] /Border [0 0 3] /Vertices [50 50 100 150 150 50] /IC [0 0 1]";
    let (OwnAppearance::Drawn(one), OwnAppearance::Drawn(twin)) = (
        own(&annot(&format!("{pl} /LE /Circle"))),
        own(&annot(&format!("{pl} /LE [/Circle /None]"))),
    ) else {
        panic!("le1_pl: drawn");
    };
    assert_eq!(one.pieces, twin.pieces, "le1_pl");
    let note = one.note.map(|note| (note.code, note.text));
    assert_eq!(
        note,
        Some((READ, super::OWN_POLYLINE_LE)),
        "le1_pl: the note"
    );
    // `ca_ln_le_t`: each ending fill under the opacity of fills, the strokes under theirs (the
    // parts of the twin `LINE_CA`, which draws the strokes at 100 % as gs).
    let state = "1 0 0 RG 3 w";
    let at1 = "1 0 0 1 50 50 cm -0.707107 -0.707107 0.707107 -0.707107 0 0 cm";
    let at2 = "1 0 0 1 150 150 cm 0.707107 0.707107 -0.707107 0.707107 0 0 cm";
    let circle_fill = "0 0 1 rg -2.5 0 m -2.5 1.380712 -1.380712 2.5 0 2.5 c 1.380712 2.5 2.5 1.380712 2.5 0 c 2.5 -1.380712 1.380712 -2.5 0 -2.5 c -1.380712 -2.5 -2.5 -1.380712 -2.5 0 c f";
    let circle = "-3 0 m -3 1.656854 -1.656854 3 0 3 c 1.656854 3 3 1.656854 3 0 c 3 -1.656854 1.656854 -3 0 -3 c -1.656854 -3 -3 -1.656854 -3 0 c S";
    let closed = "-6 -4 m -0.833333 0 l -6 4 l h S";
    let closed_fill = "1 0 0 1 -1.3 0 cm 0 0 1 rg -4.2 -2.95 m -0.416667 0 l -4.2 2.95 l h f";
    let twin = [
        (format!("{state} {at1} {circle_fill}"), Some(0.5)),
        (format!("{state} {at1} {circle}"), None),
        (format!("{state} {at2} {closed}"), None),
        (format!("{state} {at2} {closed_fill}"), Some(0.5)),
        (format!("{state} 50 50 m 150 150 l S"), None),
    ];
    for (key, stroke) in [("/CA", Some(0.5)), ("/ca", None)] {
        let OwnAppearance::Drawn(drawing) = own(&annot(&format!(
            "/Subtype /Line /C [1 0 0] /Border [0 0 3] /L [50 50 150 150] /LE [/Circle /ClosedArrow] /IC [0 0 1] {key} 0.5"
        ))) else {
            panic!("ca_ln_le {key}: drawn");
        };
        assert_eq!(drawing.pieces.len(), twin.len(), "ca_ln_le {key}");
        for (piece, (text, opacity)) in drawing.pieces.iter().zip(&twin) {
            assert!(same(inner(piece), text), "ca_ln_le {key}: {}", piece.text);
            let opacity = opacity.or(stroke);
            assert_eq!(piece.opacity, opacity, "ca_ln_le {key}: {}", piece.text);
        }
    }
    // `rd_ft_std`: `/RD [10 20 30 5]` in Table 177 order is `/Rect [50 45 130 140]`.
    let ft =
        "/Subtype /FreeText /Contents (Hy) /Border [0 0 2] /DA (/Helv 12 Tf 0 0 1 rg) /C [1 1 0]";
    let (OwnAppearance::Drawn(rd), OwnAppearance::Drawn(cut)) = (
        own(&annot(&format!("{ft} /RD [10 20 30 5]"))),
        own(&format!(
            "<< /Type /Annot {ft} /Rect [50 45 130 140] /F 4 >>"
        )),
    ) else {
        panic!("rd_ft_std: drawn");
    };
    assert_eq!(rd.pieces, cut.pieces, "rd_ft_std");
    let note = rd.note.map(|note| (note.code, note.text));
    assert_eq!(
        note,
        Some((BY, super::OWN_FREETEXT_RD_ORDER)),
        "rd_ft_std: the note"
    );
    // `wd_kid_t`: a kid without its own `/FT` and `/T`, the `/MK /BG` fill alone, as a widget
    // without `/V`.
    let (OwnAppearance::Drawn(kid), OwnAppearance::Drawn(twin)) = (
        own_with(
            "<< /Type /Annot /Subtype /Widget /Parent 6 0 R /MK << /BG [0 1 0] >> /Rect [40 40 160 160] /F 4 >>",
            &[
                "<< /Length 0 >>\nstream\n\nendstream",
                "<< /FT /Tx /T (f) /V (Hy field) /DA (/Helv 12 Tf 0 0 1 rg) /Kids [4 0 R] >>",
            ],
        ),
        own(&annot(
            "/Subtype /Widget /FT /Btn /T (f) /MK << /BG [0 1 0] >>",
        )),
    ) else {
        panic!("wd_kid: drawn");
    };
    assert_eq!(kid.pieces, twin.pieces, "wd_kid");
    // `wd_kid_ft_tx`: with its own `/FT`, `/V`, `/DA`, the fill and the text, as the widget with
    // its own `/T`.
    let body =
        "/Subtype /Widget /FT /Tx /V (Hy field) /DA (/Helv 12 Tf 0 0 1 rg) /MK << /BG [0 1 0] >>";
    let (OwnAppearance::Drawn(kid), OwnAppearance::Drawn(twin)) = (
        own_with(
            &format!("<< /Type /Annot {body} /Parent 6 0 R /Rect [40 40 160 160] /F 4 >>"),
            &[
                "<< /Length 0 >>\nstream\n\nendstream",
                "<< /FT /Tx /T (f) /V (Hy field) /DA (/Helv 12 Tf 0 0 1 rg) /Kids [4 0 R] >>",
            ],
        ),
        own(&annot(&format!("{body} /T (f)"))),
    ) else {
        panic!("wd_kid_ft: drawn");
    };
    assert_eq!(kid.pieces, twin.pieces, "wd_kid_ft");
    // Under a `/Parent` the `/MK` colours alone are drawn with any own `/FT` or none, with or
    // without an own `/T`; without a `/Parent` a widget needs both. Catches the gate of the
    // widget too narrow or too wide.
    let mk = "/Subtype /Widget /MK << /BG [0 1 0] >>";
    let OwnAppearance::Drawn(twin) = own(&annot(&format!("{mk} /FT /Btn /T (f)"))) else {
        panic!("the twin: drawn");
    };
    for (keys, parent, drawn) in [
        ("/FT /Tx", true, true),
        ("/FT /Tx /T (g)", true, true),
        ("/FT /Btn", true, true),
        ("/T (g)", true, true),
        ("/FT /Tx", false, false),
        ("/T (g)", false, false),
    ] {
        let up = if parent { "/Parent 6 0 R" } else { "" };
        // The gs reading keeps a widget without `/FT` or `/T`; the plain one ends the page on it.
        let shown = own_read(
            &format!("<< /Type /Annot {mk} {keys} {up} /Rect [40 40 160 160] /F 4 >>"),
            &[
                "<< /Length 0 >>\nstream\n\nendstream",
                "<< /T (f) /Kids [4 0 R] >>",
            ],
            true,
        );
        match shown {
            OwnAppearance::Drawn(kid) if drawn => {
                assert_eq!(kid.pieces, twin.pieces, "{keys} {up}");
            }
            other => assert!(
                !drawn && matches!(other, OwnAppearance::Other),
                "{keys} {up}: {other:?}"
            ),
        }
    }
}

/// A key of a wrong type keeps the pieces of the twin dictionary gs draws equal to what it draws
/// before the stop (two paths to one answer), then stops with the text of the subtype and the key;
/// nothing before it: no piece.
///
#[test]
fn a_wrong_key_stops_after_what_gs_drew() {
    let ft = "/Subtype /FreeText /Border [0 0 2] /DA (/Helv 12 Tf 0 0 1 rg)";
    let wd = "/Subtype /Widget /FT /Tx /T (f) /DA (/Helv 12 Tf 0 0 1 rg) /MK << /BG [0 1 0] >>";
    let pp = "/Subtype /Popup /Open true";
    let rows: [(&str, String, Option<String>, usize); 9] = [
        // `ft_ct_num`: twin without `/Contents`.
        (
            "ft_ct_num",
            format!("{ft} /Contents 5"),
            Some(ft.to_string()),
            0,
        ),
        // `ft_cl5`: twin without `/CL` and the text.
        (
            "ft_cl5",
            format!("{ft} /Contents (Hy) /C [1 1 0] /CL [50 50 100 100 120]"),
            Some(format!("{ft} /C [1 1 0]")),
            1,
        ),
        // `ft_rot_name_t`: twin without `/Contents`.
        (
            "ft_rot_name",
            format!("{ft} /Contents (Hy) /Rotate /a"),
            Some(ft.to_string()),
            2,
        ),
        // `wd_q_real_t`, `wd_ff_real_t`: twin without `/V`, the `/MK /BG` fill alone.
        (
            "wd_q_real",
            format!("{wd} /V (Hy field) /Q 1.0"),
            Some(wd.to_string()),
            3,
        ),
        (
            "wd_ff_real",
            format!("{wd} /V (Hy field) /Ff 0.0"),
            Some(wd.to_string()),
            4,
        ),
        // `pp_ct_num_t`: the white window and its black frame (the content twin, below).
        ("pp_ct_num", format!("{pp} /Contents 5 /T (Me)"), None, 5),
        // `pp_t_num`: twin without `/T`.
        (
            "pp_t_num",
            format!("{pp} /Contents (Note) /T 5"),
            Some(format!("{pp} /Contents (Note)")),
            6,
        ),
        // `path_pl_v`, `st_name_str_t`: nothing before the stop.
        (
            "path_pl_v",
            "/Subtype /PolyLine /C [1 0 0] /Path [[50 50] [100 150]] /Vertices [50 50 150 50]"
                .to_string(),
            None,
            7,
        ),
        (
            "st_name_str",
            "/Subtype /Stamp /Name (Draft)".to_string(),
            None,
            8,
        ),
    ];
    let annot = |body: &str| format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
    for (name, body, twin, index) in rows {
        let OwnAppearance::Halted(drawing, stop) = own(&annot(&body)) else {
            panic!("{name}: drawn, then a stop");
        };
        match twin {
            Some(twin) => {
                let OwnAppearance::Drawn(twin) = own(&annot(&twin)) else {
                    panic!("{name}: the twin is drawn");
                };
                assert_eq!(drawing.pieces, twin.pieces, "{name}");
            }
            None => {
                let twin = if name == "pp_ct_num" {
                    "0.05 w 1 g 40 40 120 120 re f 0 G 40 40 120 120 re S"
                } else {
                    ""
                };
                assert!(same(&as_twin(&drawing), twin), "{name}: {drawing:?}");
            }
        }
        assert_eq!(stop, super::OWN_STOP[index], "{name}: the text");
    }
    // A key whose reference chain loops keeps the drawing of `twin` (empty: nothing), then stops
    // with the text of the key. `%` is the value.
    //
    let quads = "/QuadPoints [50 120 150 120 50 80 150 80]";
    let points = "/Vertices [50 50 150 60 100 150]";
    let red = "/C [1 0 0]";
    let ft = "/Subtype /FreeText /C [1 1 0]";
    let da = "/DA (/Helv 12 Tf 0 0 1 rg)";
    let callout = "/IT /FreeTextCallout /CL [10 10 40 40]";
    let widget = "/Subtype /Widget /MK << /BG [0 1 0] /BC [1 0 0] >>";
    let bare = "/Subtype /Widget /FT /Tx /T (f)";
    for (key, body, twin) in [
        (
            "C",
            "/Subtype /Square /IC [0 0 1] /C %".to_string(),
            "/Subtype /Square /IC [0 0 1]".into(),
        ),
        (
            "C",
            format!("/Subtype /Polygon {points} /IC [0 0 1] /C %"),
            format!("/Subtype /Polygon {points} /IC [0 0 1]"),
        ),
        (
            "Contents",
            format!("{ft} {da} /Border [0 0 2] /Contents %"),
            format!("{ft} {da} /Border [0 0 2]"),
        ),
        (
            "Rotate",
            format!("{ft} {da} /Contents (Hy) /Rotate %"),
            format!("{ft} {da}"),
        ),
        (
            "LE",
            format!("{ft} {da} /Contents (Hy) {callout} /LE %"),
            format!("{ft} {da} {callout}"),
        ),
        (
            "CL",
            format!("{ft} {da} /Contents (Hy) /IT /FreeTextCallout /CL %"),
            format!("{ft} {da}"),
        ),
        (
            "BS",
            format!("{ft} {da} /Contents (Hy) /BS %"),
            format!("{ft} {da} /BS << /W 0 >>"),
        ),
        (
            "DA",
            format!("{ft} /Contents (Hy) /DA %"),
            format!("{ft} {da} /BS << /W 0 >>"),
        ),
        (
            "V",
            format!("{widget} {da} /FT /Tx /T (f) /V %"),
            format!("{widget} /FT /Tx /T (f)"),
        ),
        (
            "DA",
            format!("{widget} /FT /Tx /T (f) /V (Hy) /DA %"),
            format!("{widget} /FT /Tx /T (f)"),
        ),
        (
            "Q",
            format!("{widget} {da} /FT /Tx /T (f) /V (Hy) /Q %"),
            format!("{widget} /FT /Tx /T (f)"),
        ),
        (
            "Ff",
            format!("{widget} {da} /FT /Tx /T (f) /V (Hy) /Ff %"),
            format!("{widget} /FT /Tx /T (f)"),
        ),
        (
            "Parent",
            format!("{widget} {da} /FT /Tx /T (f) /V (Hy) /Parent %"),
            format!("{widget} /FT /Tx /T (f)"),
        ),
        (
            "BC",
            format!("{bare} /V (Hy) {da} /MK << /BG [0 1 0] /BC % >>"),
            format!("{bare} /MK << /BG [0 1 0] >>"),
        ),
        (
            "Contents",
            format!("{pp} /T (Me) /Contents %"),
            format!("{pp} /Contents 5"),
        ),
        (
            "T",
            format!("{pp} /Contents (Note) /T %"),
            format!("{pp} /Contents (Note)"),
        ),
        (
            "LE",
            format!("/Subtype /PolyLine {points} /IC [0 0 1] /LE %"),
            format!("/Subtype /PolyLine {points}"),
        ),
        ("IC", format!("/Subtype /Square {red} /IC %"), String::new()),
        ("BS", format!("/Subtype /Circle {red} /BS %"), String::new()),
        (
            "W",
            format!("/Subtype /Square {red} /BS << /W % >>"),
            String::new(),
        ),
        (
            "S",
            format!("/Subtype /Square {red} /BS << /S % >>"),
            String::new(),
        ),
        (
            "D",
            format!("/Subtype /Square {red} /BS << /S /D /D % >>"),
            String::new(),
        ),
        (
            "Border",
            format!("/Subtype /Square {red} /Border %"),
            String::new(),
        ),
        ("RD", format!("/Subtype /Square {red} /RD %"), String::new()),
        ("L", format!("/Subtype /Line {red} /L %"), String::new()),
        (
            "W",
            format!("/Subtype /Line {red} /BS << /W % >>"),
            String::new(),
        ),
        ("LE", format!("/Subtype /Line {red} /LE %"), String::new()),
        (
            "Vertices",
            format!("/Subtype /PolyLine {red} /Path [[50 50] [100 150]] /Vertices %"),
            String::new(),
        ),
        (
            "Path",
            format!("/Subtype /PolyLine {red} {points} /Path %"),
            String::new(),
        ),
        (
            "C",
            format!("/Subtype /PolyLine {points} /C %"),
            String::new(),
        ),
        (
            "Vertices",
            format!("/Subtype /Polygon {red} /Vertices %"),
            String::new(),
        ),
        (
            "InkList",
            format!("/Subtype /Ink {red} /InkList %"),
            String::new(),
        ),
        (
            "QuadPoints",
            format!("/Subtype /Underline {red} /QuadPoints %"),
            String::new(),
        ),
        (
            "C",
            format!("/Subtype /Highlight {quads} /C %"),
            String::new(),
        ),
        (
            "C",
            format!("{} {da} /C %", "/Subtype /FreeText"),
            String::new(),
        ),
        ("RD", format!("{ft} {da} /RD %"), String::new()),
        (
            "FT",
            format!("{} /T (f) {da} /V (Hy) /FT %", widget),
            String::new(),
        ),
        (
            "T",
            format!("{} /FT /Tx {da} /V (Hy) /T %", widget),
            String::new(),
        ),
        ("MK", format!("{bare} /V (Hy) {da} /MK %"), String::new()),
        (
            "BG",
            format!("{bare} /V (Hy) {da} /MK << /BC [1 0 0] /BG % >>"),
            String::new(),
        ),
        ("C", format!("{pp} /C %"), String::new()),
        ("Open", "/Subtype /Popup /Open %".into(), String::new()),
        ("Parent", format!("{pp} /T (Me) /Parent %"), String::new()),
        (
            "Name",
            format!("/Subtype /Stamp {red} /Name %"),
            String::new(),
        ),
    ] {
        let (found, notes) = own_noted(&annot(&body.replace('%', "5 0 R")));
        let OwnAppearance::Halted(drawing, stop) = found else {
            panic!("{body}: drawn, then a stop: {found:?}");
        };
        let twin = match (!twin.is_empty()).then(|| own(&annot(&twin))) {
            None => Vec::new(),
            Some(OwnAppearance::Drawn(twin) | OwnAppearance::Halted(twin, _)) => twin.pieces,
            other => panic!("{body}: the twin {other:?}"),
        };
        let text = OWN_LOOP.iter().find(|(name, _)| *name == key);
        assert_eq!(drawing.pieces, twin, "{body}");
        assert_eq!(
            (Some(stop), notes),
            (text.map(|(_, text)| *text), Vec::new()),
            "{body}"
        );
    }
    // Drawn as `twin`, with a note and no stop.
    let line = "/Subtype /Line /C [1 0 0] /L [50 50 150 150]";
    for (body, twin, index) in [
        (
            format!("{line} /LE [/Square /Diamond] /IC %"),
            line.to_string(),
            0,
        ),
        (
            format!("/Subtype /PolyLine {points} /LE [/Square /Diamond] /IC %"),
            format!("/Subtype /PolyLine {points}"),
            0,
        ),
        (
            format!("{ft} {da} /Contents (Hy) {callout} /LE /Square /IC %"),
            format!("{ft} {da} /Contents (Hy) {callout}"),
            0,
        ),
        (
            format!("/Subtype /Square {red} /IT %"),
            format!("/Subtype /Square {red}"),
            1,
        ),
        (
            format!("{ft} {da} /CL [10 10 40 40] /IT %"),
            format!("{ft} {da} /CL [10 10 40 40]"),
            1,
        ),
        (
            format!("/Subtype /Ink {red} /InkList [[50 50 100 150]] /Path %"),
            format!("/Subtype /Ink {red} /InkList [[50 50 100 150]]"),
            2,
        ),
        (
            format!("{line} /BS << /W 3 >> /Border %"),
            format!("{line} /BS << /W 3 >>"),
            3,
        ),
    ] {
        let (found, notes) = own_noted(&annot(&body.replace('%', "5 0 R")));
        assert_eq!(found, own(&annot(&twin)), "{body}");
        assert!(
            matches!(found, OwnAppearance::Drawn(_)),
            "{body}: {found:?}"
        );
        assert_eq!(
            notes
                .iter()
                .map(|note| (note.code, note.text))
                .collect::<Vec<_>>(),
            [(REP, OWN_LOOP_DRAWN[index])],
            "{body}"
        );
    }
    // A fill alone reads no border.
    let blue = "/IC [0 0 1]";
    for shape in [
        "/Subtype /Square".to_string(),
        "/Subtype /Circle".into(),
        format!("/Subtype /Polygon {points}"),
    ] {
        let twin = own(&annot(&format!("{shape} {blue}")));
        assert!(matches!(twin, OwnAppearance::Drawn(_)), "{shape}: {twin:?}");
        for (key, color) in [
            ("/Border 5 0 R", ""),
            ("/BS 5 0 R", " /C []"),
            ("/BS << /W 5 0 R >>", ""),
            ("/BS << /S 5 0 R >>", " /C []"),
            ("/BS << /S /D /D 5 0 R >>", ""),
        ] {
            let (found, notes) = own_noted(&annot(&format!("{shape} {blue}{color} {key}")));
            assert_eq!(found, twin, "{shape} {key}");
            assert_eq!(
                (notes.iter().map(|note| (note.code, note.text))).collect::<Vec<_>>(),
                [(REP, OWN_LOOP_DRAWN[4])],
                "{shape} {key}"
            );
        }
    }
    for color in ["/C [1 0 0]", "/C 5 0 R"] {
        let found = own(&annot(&format!(
            "/Subtype /Square {blue} {color} /Border 5 0 R"
        )));
        assert!(
            !matches!(found, OwnAppearance::Drawn(_)),
            "{color}: a border that loops still stops: {found:?}"
        );
    }
    // Outside the table, a second loop, one beside another stop: not drawn here, no error.
    for body in [
        format!("/Subtype /Polygon {points} {red} /BS 5 0 R"),
        format!("/Subtype /Square {red} /BS 5 0 R /RD 5 0 R"),
        format!("{ft} {da} /Contents 5 /Rotate 5 0 R"),
        format!("{widget} {da} /T (f) /V (Hy) /Parent << >> /FT 5 0 R"),
    ] {
        assert_eq!(own(&annot(&body)), OwnAppearance::Other, "{body}");
    }
    // `pp_page_arr`: the page `/Contents` an array, as a stream (A65).
    let OwnAppearance::Halted(drawing, stop) = own_with(
        "<< /Type /Annot /Subtype /Popup /Open true /P 6 0 R /Rect [40 40 160 160] /F 4 >>",
        &[
            "<< /Length 0 >>\nstream\n\nendstream",
            "<< /Type /Page /Contents [5 0 R] >>",
        ],
    ) else {
        panic!("pp_page_arr: drawn, then a stop");
    };
    assert_eq!(
        (as_twin(&drawing).as_str(), stop),
        (
            "0.05 w 1 g 40 40 120 120 re f 0 G 40 40 120 120 re S",
            super::OWN_POPUP_PAGE
        ),
        "pp_page_arr"
    );
}

/// Every stroke of these kinds under `/CA`, 1 without it, every fill and text under `/ca`, without
/// it `/CA`; the painting operators are those of the drawing without the keys, `B` as a fill and a
/// stroke; opacities of 1 change no byte. The note stands where a part has another opacity than in
/// gs, which draws the fills and the strokes of a kind under its one value or opaque (measure
/// `s358_own`). A broken key gives the drawing without it, a stop where gs stops, else a note.
/// Catches one value for both, `/ca` alone on a stroke, a painting operator lost or added by the
/// split, an annotation lost to a broken key.
///
#[test]
fn opacity_of_strokes_and_fills() {
    let quads = "/C [1 0 0] /QuadPoints [50 120 150 120 50 80 150 80]";
    let da = "/DA (/Helv 12 Tf 0 0 1 rg)";
    let triangle = "/Vertices [50 50 150 60 100 150]";
    // The painting operators of a piece: strokes, fills.
    let paints = |piece: &OwnPiece| match &piece.kind {
        OwnKind::Plain => {
            let count = |ops: &[&str]| {
                let words = piece.text.split_ascii_whitespace();
                words.filter(|word| ops.contains(word)).count()
            };
            (count(&["S", "B"]), count(&["f", "B"]))
        }
        _ => (0, 1),
    };
    let opaque = [
        format!("/Subtype /Underline {quads}"),
        format!("/Subtype /StrikeOut {quads}"),
        format!("/Subtype /Squiggly {quads}"),
        "/Subtype /Text".to_string(),
        format!("/Subtype /Widget /FT /Tx /T (f) /V (Hy) {da} /MK << /BG [0 1 0] /BC [1 0 0] >>"),
        "/Subtype /PolyLine /C [1 0 0] /IC [0 0 1] /Vertices [50 50 150 60 100 150] \
         /LE [/Square /ClosedArrow]"
            .to_string(),
        format!(
            "/Subtype /FreeText /C [1 1 0] {da} /Contents (Hy) /IT /FreeTextCallout \
             /CL [10 10 40 40] /LE /Diamond /IC [0 0 1]"
        ),
        format!("/Subtype /Highlight {quads}"),
        "/Subtype /Square /C [1 0 0]".to_string(),
        "/Subtype /Circle /C [1 0 0]".to_string(),
        format!("/Subtype /Polygon /C [1 0 0] {triangle}"),
        "/Subtype /Line /C [1 0 0] /L [50 50 150 150]".to_string(),
        format!("/Subtype /PolyLine /C [1 0 0] {triangle}"),
        "/Subtype /Ink /C [1 0 0] /InkList [[50 50 100 150 150 50]]".to_string(),
        "/Subtype /Stamp /Name /Draft".to_string(),
        "/Subtype /Link /C [1 0 0] /Border [0 0 3]".to_string(),
    ];
    // The kinds with a part gs draws under its one value: whether it is their fills, their strokes.
    let shared = [
        ("/Subtype /Square /C [1 0 0] /IC [0 0 1]".to_string(), true),
        ("/Subtype /Circle /C [1 0 0] /IC [0 0 1]".to_string(), false),
        (
            format!("/Subtype /Polygon /C [1 0 0] /IC [0 0 1] {triangle}"),
            true,
        ),
        (
            "/Subtype /Line /C [1 0 0] /IC [0 0 1] /L [50 50 150 150] /LE [/Circle /ClosedArrow]"
                .to_string(),
            false,
        ),
        (
            format!("/Subtype /FreeText /C [1 1 0] {da} /Contents (Hy) /Border [0 0 2]"),
            true,
        ),
    ];
    for (body, fill_by_gs, stroke_by_gs) in (opaque.into_iter().map(|body| (body, false, false)))
        .chain((shared.into_iter()).map(|(body, stroke)| (body, true, stroke)))
    {
        let read = |keys: &str| {
            let annot = format!("<< /Type /Annot {body} {keys} /Rect [40 40 160 160] /F 4 >>");
            match own_noted(&annot) {
                (OwnAppearance::Drawn(drawing), notes) => (
                    drawing.pieces,
                    notes.iter().any(|note| note.text == OWN_OPACITY),
                ),
                other => panic!("{body} {keys}: {other:?}"),
            }
        };
        let total = |pieces: &[OwnPiece]| {
            let each = pieces.iter().map(paints);
            each.fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1))
        };
        let (plain, noted) = read("");
        assert!(!noted, "{body}");
        assert_eq!(read("/CA 1 /ca 1"), (plain.clone(), false), "{body}");
        for (keys, stroke, fill) in [
            ("/CA 0.5", Some(0.5), Some(0.5)),
            ("/ca 0.5", None, Some(0.5)),
            ("/CA 0.5 /ca 0.8", Some(0.5), Some(0.8)),
            ("/CA 0.5 /ca 1", Some(0.5), None),
        ] {
            let (pieces, noted) = read(keys);
            for piece in &pieces {
                let expected = match paints(piece) {
                    (0, _) => fill,
                    (_, 0) => stroke,
                    // One piece where both have one opacity.
                    _ if fill_by_gs && stroke == fill => fill,
                    _ => panic!("{body} {keys}: not split: {piece:?}"),
                };
                assert_eq!(piece.opacity, expected, "{body} {keys}: {piece:?}");
            }
            let used = total(&plain);
            assert_eq!(total(&pieces), used, "{body} {keys}");
            let by_gs = |on: bool| on.then_some(0.5);
            let differs = (used.0 > 0 && stroke != by_gs(stroke_by_gs))
                || (used.1 > 0 && fill != by_gs(fill_by_gs));
            assert_eq!(noted, differs, "{body} {keys}");
        }
        let unread = [
            "Highlight",
            "Underline",
            "StrikeOut",
            "Squiggly",
            "Text",
            "Widget",
        ]
        .iter()
        .any(|kind| body.starts_with(&format!("/Subtype /{kind}")));
        for (keys, twin, number) in [
            ("/CA 2", "", true),
            ("/ca -1", "", true),
            ("/CA /x", "", false),
            ("/ca (x)", "", false),
            ("/CA /x /ca 0.5", "/ca 0.5", false),
            ("/CA 0.5 /ca 2", "/CA 0.5", true),
        ] {
            let annot = format!("<< /Type /Annot {body} {keys} /Rect [40 40 160 160] /F 4 >>");
            let (own, notes) = own_noted(&annot);
            let (pieces, stop) = match own {
                OwnAppearance::Drawn(drawing) => (drawing.pieces, None),
                OwnAppearance::Halted(drawing, stop) => (drawing.pieces, Some(stop)),
                other => panic!("{body} {keys}: {other:?}"),
            };
            assert_eq!(pieces, read(twin).0, "{body} {keys}: as {twin:?}");
            let halts = !number && !unread;
            assert_eq!(stop, halts.then_some(super::OWN_STOP[12]), "{body} {keys}");
            let content = (notes.iter())
                .any(|note| (note.code, note.text) == ("pdf.content", super::OWN_ALPHA_BROKEN));
            assert_eq!(content, !halts, "{body} {keys}: the note");
        }
    }
}

/// A key that is null or refers to a missing object gives the drawing without the key, and the
/// departure note where gs ends the annotation at it. Catches a reader that still stops at a
/// null, a test of raw presence, a note on an equal picture.
///
#[test]
fn a_null_key_is_an_absent_one() {
    let red = "/C [1 0 0]";
    let fill = "/Subtype /Square /IC [0 0 1]";
    let points = "/Vertices [50 50 150 60 100 150]";
    let path = "/Path [[50 50] [100 150] [150 50]]";
    let list = "/InkList [[50 50 100 150]]";
    let quads = "/QuadPoints [50 120 150 120 50 80 150 80]";
    let endings = "/LE [/Square /Diamond]";
    let square = format!("/Subtype /Square {red}");
    let line = format!("/Subtype /Line {red} /L [50 50 150 150]");
    let poly = format!("/Subtype /PolyLine {red}");
    let ink = format!("/Subtype /Ink {red}");
    let ft = "/Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg) /Contents (Hy)";
    let called = format!("{ft} /IT /FreeTextCallout /CL [10 10 40 40]");
    let da = "/DA (/Helv 12 Tf 0 0 1 rg)";
    let wd = "/Subtype /Widget /FT /Tx /T (f)";
    let mk = "/MK << /BG [0 1 0] /BC [1 0 0] >>";
    let pp = "/Subtype /Popup /Open true";
    // The annotation, the key with `%` for its value, the key where it is absent, the note.
    let rows: Vec<(String, &str, &str, bool)> = vec![
        (
            "/Subtype /Square /IC [0 0 1]".to_string(),
            "/C %",
            "",
            false,
        ),
        (square.clone(), "/IC %", "", true),
        (square.clone(), "/BS %", "", true),
        (square.clone(), "/BS << /W % >>", "/BS << >>", true),
        (square.clone(), "/BS << /S % >>", "/BS << >>", true),
        (
            square.clone(),
            "/BS << /S /D /D % >>",
            "/BS << /S /D >>",
            true,
        ),
        (square.clone(), "/Border %", "", true),
        (format!("{square} /BS << /W 3 >>"), "/Border %", "", true),
        (
            format!("/Subtype /Polygon {red} {points} /BS << /W 3 >>"),
            "/Border %",
            "",
            true,
        ),
        (format!("{line} /BS << /W 3 >>"), "/Border %", "", true),
        (
            format!("{poly} {points} /BS << /W 3 >>"),
            "/Border %",
            "",
            true,
        ),
        (format!("{ft} /BS << /W 3 >>"), "/Border %", "", true),
        (
            format!("{ink} {list} /BS << /W 3 >>"),
            "/Border %",
            "",
            false,
        ),
        // A fill alone has no border to read.
        (
            format!("{fill} /C [] /BS << /W 3 >>"),
            "/Border %",
            "",
            false,
        ),
        (fill.into(), "/BS << /W % >>", "/BS << >>", false),
        (square.clone(), "/RD %", "", true),
        (square.clone(), "/IT %", "", false),
        (format!("/Subtype /Underline {quads}"), "/C %", "", false),
        (format!("/Subtype /Highlight {quads}"), "/C %", "", false),
        (
            format!("/Subtype /Underline {red}"),
            "/QuadPoints %",
            "",
            false,
        ),
        (
            "/Subtype /Line /L [50 50 150 150]".to_string(),
            "/C %",
            "",
            true,
        ),
        (format!("/Subtype /Line {red}"), "/L %", "", true),
        (format!("{line} {endings}"), "/IC %", "", true),
        (format!("{line} /IC [0 0 1]"), "/LE %", "", true),
        (line.clone(), "/BS %", "", true),
        (format!("{poly} {points}"), "/Path %", "", true),
        (format!("{poly} {path}"), "/Vertices %", "", true),
        (format!("{poly} {points}"), "/LE %", "", false),
        (format!("{poly} {points} {endings}"), "/IC %", "", true),
        (format!("/Subtype /Polygon {red}"), "/Vertices %", "", false),
        (
            format!("/Subtype /Polygon {red} {path}"),
            "/Vertices %",
            "",
            false,
        ),
        (format!("{ink} {list}"), "/Path %", "", false),
        (format!("{ink} {list}"), "/BS %", "", false),
        (
            format!("{ink} /BS << /W 3 >> {path}"),
            "/InkList %",
            "",
            true,
        ),
        (format!("/Subtype /Ink {list}"), "/C %", "", false),
        ("/Subtype /Text".into(), "/C % /Name %", "", false),
        (format!("/Subtype /Stamp {red}"), "/Name %", "", false),
        (ft.into(), "/C %", "", true),
        (
            "/Subtype /FreeText /C [1 1 0] /Contents (Hy)".into(),
            "/DA %",
            "",
            true,
        ),
        (
            "/Subtype /FreeText /C [1 1 0]".into(),
            "/Contents %",
            "",
            false,
        ),
        (ft.into(), "/RD %", "", true),
        (ft.into(), "/Rotate %", "", true),
        (ft.into(), "/CL %", "", true),
        (ft.into(), "/Q %", "", false),
        (format!("{ft} /CL [10 10 40 40]"), "/IT %", "", false),
        (called.clone(), "/LE %", "", true),
        (format!("{called} /LE /Square"), "/IC %", "", true),
        (format!("{wd} {da} {mk}"), "/V %", "", false),
        (format!("{wd} {da} /V (Hy)"), "/MK %", "", true),
        (
            format!("{wd} {da} /V (Hy)"),
            "/MK << /BC [1 0 0] /BG % >>",
            "/MK << /BC [1 0 0] >>",
            true,
        ),
        (
            format!("{wd} {da} /V (Hy)"),
            "/MK << /BG [1 0 0] /BC % >>",
            "/MK << /BG [1 0 0] >>",
            true,
        ),
        (format!("{wd} /V (Hy) {mk}"), "/DA %", "", true),
        (format!("{wd} {da} /V (Hy) {mk}"), "/Q %", "", true),
        (format!("{wd} {da} /V (Hy) {mk}"), "/Ff %", "", true),
        (format!("{wd} {da} /V (Hy) {mk}"), "/Parent %", "", true),
        (format!("{pp} /T (Me)"), "/Contents %", "", true),
        (format!("{pp} /Contents (Hy)"), "/T %", "", false),
        (format!("{pp} /T (Me)"), "/Parent %", "", true),
        (format!("{pp} /T (Me)"), "/C %", "", true),
    ];
    let annot = |body: &str| format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
    for (body, key, absent, noted) in rows {
        let without = own_noted(&annot(&format!("{body} {absent}")));
        assert_eq!(without.1, [], "{body} {absent}");
        let expected = if noted {
            vec![(BY, OWN_NULL_KEY)]
        } else {
            Vec::new()
        };
        for value in ["null", "99 0 R"] {
            let (found, notes) = own_noted(&annot(&format!("{body} {}", key.replace('%', value))));
            assert_eq!(found, without.0, "{body} {key} {value}");
            let notes: Vec<_> = notes.iter().map(|note| (note.code, note.text)).collect();
            assert_eq!(notes, expected, "{body} {key} {value}");
        }
    }
    // D2 (`nk_sq_item`): a null item is no number, a colour of a wrong form.
    for item in ["null", "99 0 R"] {
        let found = own(&annot(&format!("/Subtype /Square /C [1 {item} 0]")));
        assert_eq!(found, own(&annot("/Subtype /Square /C [1 /a 0]")), "{item}");
        assert!(
            matches!(found, OwnAppearance::Halted(..)),
            "{item}: {found:?}"
        );
    }
}

/// A `/ca` that refers to itself, alone or beside a `/CA` that is null or loops too, ends the
/// drawing where gs needs the opacity, a `Line` with filled endings at its line; a kind without a
/// fill is drawn whole, then stops; a `Highlight` is drawn and does not stop. The pieces are those
/// of the twin dictionary (two paths to one answer). A broken object that does not loop is read as
/// absent, without a stop on this kind. Catches the classes of D14 mixed up and every broken object
/// taken for a loop.
#[test]
fn a_looping_opacity_stops_by_the_kind() {
    let line = "/Subtype /Line /C [1 0 0] /L [50 50 150 150] /IC [0 0 1]";
    let quads = "/C [1 0 0] /QuadPoints [50 120 150 120 50 80 150 80]";
    let (under, high) = (
        format!("/Subtype /Underline {quads}"),
        format!("/Subtype /Highlight {quads}"),
    );
    let read = |body: &str, sixth: &str| {
        own_with(
            &format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>"),
            &["<< >>", sixth],
        )
    };
    let pieces = |body: &str| match read(body, "null") {
        OwnAppearance::Drawn(drawing) => drawing.pieces,
        other => panic!("{body}: {other:?}"),
    };
    for (body, keys, index) in [
        (line, "/LE [/Circle /ClosedArrow]", 11),
        (under.as_str(), "", 10),
    ] {
        for beside in ["", "/CA null", "/CA 6 0 R"] {
            let OwnAppearance::Halted(drawing, stop) =
                read(&format!("{body} {keys} {beside} /ca 6 0 R"), "6 0 R")
            else {
                panic!("{body} {beside}: drawn, then a stop");
            };
            assert_eq!(drawing.pieces, pieces(body), "{body} {beside}");
            assert_eq!(stop, super::OWN_STOP[index], "{body} {beside}: the text");
        }
    }
    let OwnAppearance::Drawn(drawing) = read(&format!("{high} /ca 6 0 R"), "6 0 R") else {
        panic!("{high}: drawn");
    };
    assert_eq!(drawing.pieces, pieces(&high), "{high}");
    let OwnAppearance::Drawn(drawing) = read(&format!("{under} /ca 6 0 R"), "foo") else {
        panic!("{under}: drawn");
    };
    assert_eq!(drawing.pieces, pieces(&under), "{under}");
}

/// One grouped piece per quadrilateral, its text the twin's form XObject content, the arcs cut at
/// every multiple of 90°, the group bbox the twin's, composited Normal for the first and Multiply
/// for every later one.
#[test]
fn highlight_is_one_group_per_quadrilateral() {
    let hl_c = "0 0 1 0 k 150 120 m 153.282817 113.844719 155 106.975985 155 100 c 155 93.024015 153.282817 86.155281 150 80 c 50 80 l 46.717183 86.155281 45 93.024015 45 100 c 45 106.975985 46.717183 113.844719 50 120 c h f";
    for (name, quads, groups) in [
        (
            "hl_c",
            "50 120 150 120 50 80 150 80",
            vec![(hl_c, [44.0, 78.0, 156.0, 121.0])],
        ),
        (
            "hl_tilt",
            "40 100 140 140 60 60 160 100",
            vec![(
                "0 0 1 0 k 140 140 m 152.556181 131.089162 160.016445 116.646776 160.016445 101.25 c 160.016445 100.833279 160.010963 100.416577 160 100 c 60 60 l 47.443819 68.910838 39.983555 83.353224 39.983555 98.75 c 39.983555 99.166721 39.989037 99.583423 40 100 c h f",
                [38.0, 59.0, 162.0, 141.0],
            )],
        ),
        (
            "hl_ccw",
            "50 80 150 80 150 120 50 120",
            vec![(
                "0 0 1 0 k 150 80 m 145.848949 79.543841 141.67604 79.315248 137.5 79.315248 c 103.761971 79.315248 71.743217 94.202963 50 120 c 150 120 l 128.256783 94.202963 96.238029 79.315248 62.5 79.315248 c 58.32396 79.315248 54.151051 79.543841 50 80 c h f",
                [48.0, 78.0, 151.0, 122.0],
            )],
        ),
        (
            "hl_two",
            "50 120 150 120 50 80 150 80 80 140 180 140 80 100 180 100 1 2",
            vec![
                (hl_c, [44.0, 78.0, 156.0, 121.0]),
                (
                    "0 0 1 0 k 180 140 m 183.282817 133.844719 185 126.975985 185 120 c 185 113.024015 183.282817 106.155281 180 100 c 80 100 l 76.717183 106.155281 75 113.024015 75 120 c 75 126.975985 76.717183 133.844719 80 140 c h f",
                    [74.0, 98.0, 186.0, 141.0],
                ),
            ],
        ),
    ] {
        let annot = format!(
            "<< /Type /Annot /Subtype /Highlight /QuadPoints [{quads}] /C [0 0 1 0] /CA 0.5 /Rect [40 40 160 160] /F 4 >>"
        );
        let OwnAppearance::Drawn(drawing) = own(&annot) else {
            panic!("{name}: drawn");
        };
        assert_eq!(drawing.pieces.len(), groups.len(), "{name}: one group each");
        for (index, (piece, (twin, bbox))) in drawing.pieces.iter().zip(groups).enumerate() {
            let text = piece
                .text
                .strip_prefix("q ")
                .and_then(|text| text.strip_suffix(" Q"))
                .expect("inside q … Q");
            assert!(same(text, twin), "{name} {index}:\n  {text}\n  {twin}");
            assert_eq!(
                (&piece.kind, piece.opacity),
                (
                    &OwnKind::Group {
                        bbox,
                        multiply: index > 0
                    },
                    Some(0.5)
                ),
                "{name} {index}"
            );
        }
        assert_eq!(
            drawing.note.map(|note| (note.code, note.text)),
            Some((READ, super::OWN_HIGHLIGHT)),
            "{name}"
        );
    }
    // No `/C`, `/C []` (E10) and a `Stamp` without `/Name` (E9): nothing to draw, no note.
    for body in [
        "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80]",
        "/Subtype /Highlight /QuadPoints [50 120 150 120 50 80 150 80] /C []",
        "/Subtype /Stamp",
    ] {
        let annot = format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
        assert_eq!(own(&annot), OwnAppearance::Empty(None), "{body}");
    }
}

/// Whether two text pieces are equal, numbers to 1e-6.
fn same_text(a: &OwnText, b: &OwnText) -> bool {
    let near = |a: &[f64], b: &[f64]| {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    };
    let layout = match (&a.layout, &b.layout) {
        (
            OwnLayout::Line {
                field: f,
                centred: c,
            },
            OwnLayout::Line {
                field: g,
                centred: d,
            },
        ) => near(f, g) && c == d,
        (OwnLayout::Formatted { field: f }, OwnLayout::Formatted { field: g }) => near(f, g),
        (
            OwnLayout::Title { x0, width, y },
            OwnLayout::Title {
                x0: x,
                width: w,
                y: z,
            },
        ) => near(&[*x0, *width, *y], &[*x, *w, *z]),
        (OwnLayout::Caption { y }, OwnLayout::Caption { y: z }) => near(&[*y], &[*z]),
        _ => false,
    };
    a.font == b.font
        && near(&[a.size], &[b.size])
        && near(
            a.color.as_deref().unwrap_or(&[]),
            b.color.as_deref().unwrap_or(&[]),
        )
        && a.color.is_some() == b.color.is_some()
        && a.state == b.state
        && same(&a.prefix, &b.prefix)
        && layout
        && a.bytes == b.bytes
}

fn shown(
    font: OwnTextFont,
    size: f64,
    color: &[f64],
    prefix: &str,
    layout: OwnLayout,
    bytes: &[u8],
) -> OwnText {
    OwnText {
        font,
        size,
        color: (!color.is_empty()).then(|| color.to_vec()),
        space: None,
        state: Vec::new(),
        prefix: prefix.to_string(),
        layout,
        bytes: bytes.to_vec(),
        auto_size: false,
        last_gray: false,
        short_color: false,
    }
}

/// The plain pieces of each text case are the twin's content before its text, and each text
/// piece has the font source, size, colour, kept operators, prefix and layout of the twin's
/// text object; the `/CL` without `/IT` draws no callout; the `/LE` array and a wrong callout
/// `/IC` give their notes.
#[test]
fn text_pieces_are_the_twin_layout() {
    let helv = || OwnTextFont::Da {
        name: b"Helv".to_vec(),
        widget: false,
    };
    let field = |l: f64, b: f64, r: f64, t: f64| OwnLayout::Formatted {
        field: [l, b, r, t],
    };
    let blue = [0.0, 0.0, 1.0];
    let ft = "/Subtype /FreeText /DA (/Helv 12 Tf 0 0 1 rg) ";
    let border2 = "0 0 1 RG 2 w 41 41 118 118 re S";
    let cl_text = shown(
        helv(),
        12.0,
        &blue,
        "",
        field(102.0, 62.0, 178.0, 138.0),
        b"Hy",
    );
    let arrow = "1 w 10 10 m 30 100 l 100 100 l S q 1 0 0 1 10 10 cm -0.21693 -0.976187 0.976187 -0.21693 0 0 cm 2 w -6 -4 m -0.833333 0 l -6 4 l h S 1 0 0 1 -1.3 0 cm 1 1 0 rg -4.2 -2.95 m -0.416667 0 l -4.2 2.95 l h f Q";
    let cl = |rest: &str| format!("{ft}/Contents (Hy) /IT /FreeTextCallout /Border [0 0 2] {rest}");
    let red = [239.0 / 255.0, 64.0 / 255.0, 35.0 / 255.0];
    let stamp = |cx: f64, cy: f64, s: f64| {
        format!(
            "1 0 0 1 {cx} {cy} cm {s} 0 0 {s} 0 0 cm 1 0 0 1 -95 -25 cm 0.999945 0.010526 -0.010526 0.999945 0 0 cm"
        )
    };
    let frame = "6 0 m 184 0 l 187.313708 0 190 2.686292 190 6 c 190 41 l 190 44.313708 187.313708 47 184 47 c 6 47 l 2.686292 47 0 44.313708 0 41 c 0 6 l 0 2.686292 2.686292 0 6 0 c h 10 4 m 180 4 l 182.761424 4 185 6.238576 185 9 c 185 38 l 185 40.761424 182.761424 43 180 43 c 10 43 l 7.238576 43 5 40.761424 5 38 c 5 9 l 5 6.238576 7.238576 4 10 4 c h f*";
    let frames = |prefix: &str, color: &str| {
        format!("{prefix} q 1 0 0 1 1 -1 cm 0.75 g {frame} Q {color} rg {frame}")
    };
    let window = "0.05 w 1 g 40 40 120 120 re f 0 G 40 40 120 120 re S";
    let bar = |color: &str| format!("0.05 w {color} rg 40 145 120 15 re f 0 G 40 145 120 15 re S");
    let pp_text = |bytes: &[u8]| {
        shown(
            OwnTextFont::Named("Helvetica"),
            9.0,
            &[0.0],
            "",
            field(43.0, 43.0, 157.0, 142.0),
            bytes,
        )
    };
    let title = shown(
        OwnTextFont::Named("Helvetica"),
        9.0,
        &[0.0],
        "",
        OwnLayout::Title {
            x0: 40.0,
            width: 120.0,
            y: 149.0,
        },
        b"Me",
    );
    let caption = |prefix: &str, size: f64, color: [f64; 3], y: f64, bytes: &[u8]| {
        shown(
            OwnTextFont::Named("Times-Bold"),
            size,
            &color,
            prefix,
            OwnLayout::Caption { y },
            bytes,
        )
    };
    enum Is {
        Plain(String),
        Text(Box<OwnText>, Option<f64>),
    }
    let text_of = |text: OwnText, opacity: Option<f64>| Is::Text(Box::new(text), opacity);
    let plain = |text: &str| Is::Plain(text.to_string());
    type TextRow = (
        &'static str,
        String,
        &'static str,
        Vec<Is>,
        Option<(&'static str, &'static str)>,
    );
    let rows: Vec<TextRow> = vec![
        (
            "ft_text_ca",
            format!("{ft}/Contents (Hy\\rAB) /Border [0 0 0] /CA 0.5"),
            "",
            vec![text_of(shown(helv(), 12.0, &blue, "", field(42.0, 42.0, 158.0, 158.0), b"Hy\rAB"), Some(0.5))],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_ctext",
            "/Subtype /FreeText /Contents (L1\\rL2) /C [1 1 0] /DA (/Helv 12 Tf) /Border [0 0 0]".into(),
            "/Rect [40 40 160 60]",
            vec![
                plain("1 1 0 rg 40 40 120 20 re f"),
                text_of(shown(helv(), 12.0, &[1.0, 1.0, 0.0], "", field(42.0, 42.0, 158.0, 58.0), b"L1\rL2"), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "sh_neg_ft",
            "/Subtype /FreeText /DA (/Helv -20 Tf 0 0 1 rg) /Contents (Hy) /Border [0 0 0]".into(),
            "",
            vec![text_of(
                shown(helv(), -20.0, &blue, "", field(42.0, 42.0, 158.0, 158.0), b"Hy"),
                None,
            )],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_size0",
            "/Subtype /FreeText /DA (/Helv 0 Tf 0 0 1 rg) /Contents (Hy) /Border [0 0 2]".into(),
            "",
            vec![
                plain(border2),
                text_of(
                    OwnText {
                        auto_size: true,
                        ..shown(helv(), 12.0, &blue, "", field(42.0, 42.0, 158.0, 158.0), b"Hy")
                    },
                    None,
                ),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot90",
            format!("{ft}/Contents (Hy) /Border [0 0 2] /Rotate 90"),
            "",
            vec![
                plain(border2),
                text_of(shown(helv(), 12.0, &blue, "0 1 -1 0 0 0 cm", field(40.0, -160.0, 160.0, -40.0), b"Hy"), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot180",
            format!("{ft}/Contents (Hy) /Border [0 0 0] /Rotate 180"),
            "",
            vec![text_of(shown(helv(), 12.0, &blue, "-1 0 0 -1 0 0 cm", field(-160.0, -160.0, -40.0, -40.0), b"Hy"), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot270",
            format!("{ft}/Contents (Hy) /Border [0 0 0] /Rotate 270"),
            "",
            vec![text_of(shown(helv(), 12.0, &blue, "0 -1 1 0 0 0 cm", field(-160.0, 40.0, -40.0, 160.0), b"Hy"), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot45",
            format!("{ft}/Contents (Hy) /Border [0 0 0] /Rotate 45"),
            "",
            vec![text_of(shown(helv(), 12.0, &blue, "", field(42.0, 42.0, 158.0, 158.0), b"Hy"), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl",
            cl("/CL [10 10 30 100 100 100] /LE /ClosedArrow /IC [1 1 0]"),
            "/Rect [100 60 180 140]",
            vec![
                plain(&format!("0 0 1 RG 2 w 101 61 78 78 re S {arrow}")),
                text_of(cl_text.clone(), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl_arr",
            cl("/CL [10 10 30 100 100 100] /LE [/ClosedArrow /Circle] /IC [1 1 0]"),
            "/Rect [100 60 180 140]",
            vec![
                plain(&format!("0 0 1 RG 2 w 101 61 78 78 re S {arrow}")),
                text_of(cl_text.clone(), None),
            ],
            Some((READ, super::OWN_FREETEXT_LE)),
        ),
        (
            "ft_cl4",
            cl("/CL [10 10 100 100] /LE /OpenArrow"),
            "/Rect [100 60 180 140]",
            vec![
                plain("0 0 1 RG 2 w 101 61 78 78 re S 1 w 10 10 m 100 100 l S q 1 0 0 1 10 10 cm -0.707107 -0.707107 0.707107 -0.707107 0 0 cm 2 w -6 -4 m -0.833333 0 l -6 4 l S Q"),
                text_of(cl_text.clone(), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl_dash",
            format!("{ft}/Contents (Hy) /IT /FreeTextCallout /BS << /W 2 /S /D /D [4 2] >> /CL [10 10 100 100] /LE /OpenArrow"),
            "/Rect [100 60 180 140]",
            vec![
                plain("0 0 1 RG [4 2] 0 d 2 w 101 61 78 78 re S [] 0 d 1 w 10 10 m 100 100 l S q 1 0 0 1 10 10 cm -0.707107 -0.707107 0.707107 -0.707107 0 0 cm [4 2] 0 d 2 w -12 -8 m -1.666667 0 l -12 8 l S Q"),
                text_of(cl_text.clone(), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl_ic2",
            cl("/CL [10 10 30 100 100 100] /LE /Circle /IC [1 0]"),
            "/Rect [100 60 180 140]",
            vec![
                plain("0 0 1 RG 2 w 101 61 78 78 re S 1 w 10 10 m 30 100 l 100 100 l S q 1 0 0 1 10 10 cm -0.21693 -0.976187 0.976187 -0.21693 0 0 cm 2 w Q"),
                text_of(cl_text.clone(), None),
            ],
            Some((READ, super::OWN_FREETEXT_IC)),
        ),
        // Table 177: `/CL` without `/IT /FreeTextCallout` draws no callout (gs does, `t_ft_cl`).
        (
            "ft_cl_noit",
            format!("{ft}/Contents (Hy) /Border [0 0 2] /CL [10 10 100 100] /LE /OpenArrow"),
            "/Rect [100 60 180 140]",
            vec![plain("0 0 1 RG 2 w 101 61 78 78 re S"), text_of(cl_text.clone(), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "pp_own",
            "/Subtype /Popup /Open true /Contents (Own text) /T (Me) /C [1 0 0]".into(),
            "",
            vec![plain(window), text_of(pp_text(b"Own text"), None), plain(&bar("1 0 0")), text_of(title.clone(), None)],
            None,
        ),
        (
            "pp_noc",
            "/Subtype /Popup /Open true /Contents (Own text) /T (Me)".into(),
            "",
            vec![plain(window), text_of(pp_text(b"Own text"), None), plain(&bar("1 1 0")), text_of(title.clone(), None)],
            None,
        ),
        (
            "pp_parent",
            "/Subtype /Popup /Open true /Parent << /Type /Annot /Subtype /Text /Rect [10 10 30 30] /C [0 0 1] /Contents (Parent text) /T (Me) >> /Contents (Own) /T (No) /C [1 0 0]".into(),
            "",
            vec![plain(window), text_of(pp_text(b"Parent text"), None), plain(&bar("0 0 1")), text_of(title.clone(), None)],
            None,
        ),
        (
            "st_draft",
            "/Subtype /Stamp /Name /Draft".into(),
            "/Rect [5 75 195 125]",
            vec![
                plain(&frames(&stamp(100.0, 100.0, 1.0), "0.937255 0.25098 0.137255")),
                text_of(caption(&stamp(100.0, 100.0, 1.0), 30.0, red, 13.0, b"DRAFT"), None),
            ],
            Some((REP, super::OWN_STAMP)),
        ),
        (
            "st_fpr",
            "/Subtype /Stamp /Name /ForPublicRelease /C [1 0] /CA 0.5".into(),
            "/Rect [5 75 195 125]",
            vec![
                plain(&frames(&stamp(100.0, 100.0, 1.0), "0.184314 0.682353 0.286275")),
                text_of(caption(&stamp(100.0, 100.0, 1.0), 18.0, [47.0 / 255.0, 174.0 / 255.0, 73.0 / 255.0], 26.0, b"FOR PUBLIC"), Some(0.5)),
                text_of(caption(&stamp(100.0, 100.0, 1.0), 18.0, [47.0 / 255.0, 174.0 / 255.0, 73.0 / 255.0], 8.5, b"RELEASE"), Some(0.5)),
            ],
            Some((REP, super::OWN_STAMP)),
        ),
        (
            "st_half",
            "/Subtype /Stamp /Name /Draft".into(),
            "/Rect [20 30 115 55]",
            vec![
                plain(&frames(&stamp(67.5, 42.5, 0.5), "0.937255 0.25098 0.137255")),
                text_of(caption(&stamp(67.5, 42.5, 0.5), 30.0, red, 13.0, b"DRAFT"), None),
            ],
            Some((REP, super::OWN_STAMP)),
        ),
    ];
    for (name, body, rect, expected, note) in rows {
        let rect = if rect.is_empty() {
            "/Rect [40 40 160 160]"
        } else {
            rect
        };
        let annot = format!("<< /Type /Annot {body} {rect} /F 4 >>");
        let OwnAppearance::Drawn(drawing) = own(&annot) else {
            panic!("{name}: drawn");
        };
        assert_eq!(
            drawing.pieces.len(),
            expected.len(),
            "{name}: {:?}",
            drawing.pieces
        );
        for (piece, is) in drawing.pieces.iter().zip(&expected) {
            match (is, &piece.kind) {
                (Is::Plain(twin), _) => assert!(
                    same(inner(piece), twin),
                    "{name}:\n  {}\n  {twin}",
                    inner(piece)
                ),
                (Is::Text(text, opacity), OwnKind::Text(got)) => {
                    assert!(same_text(got, text), "{name}:\n  {got:?}\n  {text:?}");
                    assert_eq!(piece.opacity, *opacity, "{name}: the opacity");
                }
                _ => panic!("{name}: {piece:?}"),
            }
        }
        assert_eq!(
            drawing.note.map(|note| (note.code, note.text)),
            note,
            "{name}: the note"
        );
    }
}

/// The field piece after the `/MK` piece, and its text by [`super::OwnField::text`] with the
/// `/DA`, `/Q`, `/Ff` the run completes; the rules of *not drawn here* the model decides.
///
#[test]
fn widget_text_is_the_twin_layout() {
    let OwnAppearance::Drawn(drawing) = own(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (Hello Hy) /DA (/Helv 12 Tf 1 0 0 rg) /MK << /BG [0.75] /BC [0 0 1] >> /Rect [40 40 160 160] /F 4 >>",
    ) else {
        panic!("wd_q0: drawn");
    };
    assert!(same(
        inner(&drawing.pieces[0]),
        "0.75 g 40 40 120 120 re f 0 0 1 RG 1 w 40 40 120 120 re S"
    ));
    let OwnKind::Field(field) = &drawing.pieces[1].kind else {
        panic!("wd_q0: the field piece");
    };
    assert_eq!(
        (
            field.da.as_deref(),
            field.q,
            field.ff,
            field.value.as_slice()
        ),
        (
            Some(b"/Helv 12 Tf 1 0 0 rg".as_slice()),
            None,
            None,
            b"Hello Hy".as_slice()
        )
    );
    assert_eq!(
        (drawing.note.map(|note| note.text), drawing.font),
        (
            Some(OWN_WIDGET),
            Some(OwnFont {
                name: None,
                missing: super::OWN_WIDGET_FONT
            })
        )
    );
    let line = |centred: bool| OwnLayout::Line {
        field: [40.0, 40.0, 160.0, 160.0],
        centred,
    };
    let font = || OwnTextFont::Da {
        name: b"Helv".to_vec(),
        widget: true,
    };
    // The flag of the text that is set.
    const ZERO: Option<&str> = Some("auto_size");
    const LAST: Option<&str> = Some("last_gray");
    const SHORT: Option<&str> = Some("short_color");
    for (name, da, q, ff, expected) in [
        (
            "wd_q0",
            "/Helv 12 Tf 1 0 0 rg",
            0,
            0,
            Some((12.0, vec![1.0, 0.0, 0.0], vec![], false, None)),
        ),
        (
            "wd_q1",
            "/Helv 12 Tf 1 0 0 rg",
            1,
            0,
            Some((12.0, vec![1.0, 0.0, 0.0], vec![], true, None)),
        ),
        (
            "wd_tc",
            "/Helv 12 Tf 5 Tc 7 Tw 0 0 1 rg",
            1,
            0,
            Some((
                12.0,
                vec![0.0, 0.0, 1.0],
                vec![(5.0, "Tc"), (7.0, "Tw")],
                true,
                None,
            )),
        ),
        (
            "wd_tz",
            "/Helv 12 Tf 0 0 1 rg 2 Tz",
            1,
            0,
            Some((12.0, vec![0.0, 0.0, 1.0], vec![(2.0, "Tz")], true, None)),
        ),
        // 0.75 · the height 120: 90.
        (
            "wd_tf0_small",
            "/Helv 0 Tf",
            0,
            0,
            Some((90.0, vec![], vec![], false, None)),
        ),
        // `TL`, `Ts`, `Tr` kept as `Tz`, `Tc`, `Tw` are.
        (
            "wd_tl",
            "/Helv 12 Tf 2 TL",
            0,
            0,
            Some((12.0, vec![], vec![(2.0, "TL")], false, None)),
        ),
        (
            "sh_neg_wd",
            "/Helv -20 Tf",
            0,
            0,
            Some((-20.0, vec![], vec![], false, None)),
        ),
        // Any other zero, with the flag of the note; D8: the gray of the last operand, and the
        // colour before an `sc` of too few.
        (
            "wd_zero_real",
            "/Helv 0.0 Tf",
            0,
            0,
            Some((90.0, vec![], vec![], false, ZERO)),
        ),
        (
            "wd_zero_minus",
            "/Helv -0 Tf",
            0,
            0,
            Some((90.0, vec![], vec![], false, ZERO)),
        ),
        (
            "da_wd_sconly",
            "/Helv 12 Tf 1 0 0 sc",
            0,
            0,
            Some((12.0, vec![0.0], vec![], false, LAST)),
        ),
        (
            "da_wd_sclast",
            "/Helv 12 Tf 0 0.5 scn",
            0,
            0,
            Some((12.0, vec![0.5], vec![], false, LAST)),
        ),
        (
            "da_wd_scfew",
            "/Helv 12 Tf /DeviceRGB cs 1 0 0 sc 0.5 sc",
            0,
            0,
            Some((12.0, vec![1.0, 0.0, 0.0], vec![], false, SHORT)),
        ),
        ("wd_unknown", "/Helv 12 Tf foo", 0, 0, None),
    ] {
        let got = super::OwnField {
            value: b"Hello Hy".to_vec(),
            da: None,
            q: None,
            ff: None,
            rect: [40.0, 40.0, 160.0, 160.0],
            turn: Some(0),
        }
        .text(da.as_bytes(), q, ff, None);
        let expected = expected.map(|(size, color, state, centred, flag)| OwnText {
            font: font(),
            size,
            color: (!color.is_empty()).then_some(color),
            space: None,
            state,
            prefix: String::new(),
            layout: line(centred),
            bytes: b"Hello Hy".to_vec(),
            auto_size: flag == ZERO,
            last_gray: flag == LAST,
            short_color: flag == SHORT,
        });
        assert_eq!(got, expected, "{name}");
    }
    // `/Q 2` right-justified (`wd_q2`, T4 in `ifpdf-render`); no font of `/DA`, Helvetica 12
    // in its colour (`wd_da_notf_t`).
    let field = super::OwnField {
        value: b"Hello Hy".to_vec(),
        da: None,
        q: None,
        ff: None,
        rect: [40.0, 40.0, 160.0, 160.0],
        turn: Some(0),
    };
    let q2 = field
        .text(b"/Helv 12 Tf", 2, 0, None)
        .expect("wd_q2: drawn");
    assert_eq!(
        q2.layout,
        OwnLayout::Right {
            field: [40.0, 40.0, 160.0, 160.0]
        },
        "wd_q2"
    );
    let notf = field
        .text(b"0 0 1 rg", 0, 0, None)
        .expect("wd_da_notf: drawn");
    assert_eq!(
        (notf.font, notf.size, notf.color),
        (
            OwnTextFont::Named("Helvetica"),
            12.0,
            Some(vec![0.0, 0.0, 1.0])
        ),
        "wd_da_notf"
    );
    // A multi-line field is the `FreeText` layout in `/Rect` minus 2 on each side. Comb, `w`
    // and two `Tf`: T1 of P2 in `own_appearance_is_the_twin_content`.
    //
    let multi = super::OwnField {
        value: b"Hello Hy".to_vec(),
        da: None,
        q: None,
        ff: None,
        rect: [40.0, 40.0, 160.0, 160.0],
        turn: Some(0),
    }
    .text(b"/Helv 12 Tf", 0, 1 << 12, None)
    .expect("wd_multiline: drawn");
    assert_eq!(
        multi.layout,
        OwnLayout::Formatted {
            field: [42.0, 42.0, 158.0, 158.0]
        },
        "wd_multiline"
    );
    // `0 Tf`: 0.75 · the height (A59). Every size, with a `Tz` too.
    let field = |b: f64| super::OwnField {
        value: b"Hy".to_vec(),
        da: None,
        q: None,
        ff: None,
        rect: [40.0, b, 160.0, 160.0],
        turn: Some(0),
    };
    let size = |b: f64, da: &[u8]| field(b).text(da, 0, 0, None).map(|text| text.size);
    assert_eq!(size(94.0, b"/Helv 0 Tf"), Some(49.5));
    assert_eq!(size(130.0, b"/Helv 0 Tf"), Some(22.5));
    assert_eq!(size(40.0, b"/Helv 97.25 Tf 0 g 50 Tz"), Some(97.25));
}

/// `/MK /R` turns the text of a field counterclockwise in `/Rect`, here twice as wide as high, and
/// the height of an automatic size is that of the turned box; a value that Table 192 does not allow
/// is upright and told apart; null is no key. Object 5 refers to itself.
#[test]
fn the_text_of_a_field_is_turned_by_mk_r() {
    let upright = ("", [40.0, 60.0, 160.0, 120.0]);
    let quarter = ("0 1 -1 0 0 0 cm ", [60.0, -160.0, 120.0, -40.0]);
    let half = ("-1 0 0 -1 0 0 cm ", [-160.0, -120.0, -40.0, -60.0]);
    let three = ("0 -1 1 0 0 0 cm ", [-120.0, 40.0, -60.0, 160.0]);
    for (key, turn, (prefix, field), size) in [
        ("", Some(0), upright, 45.0),
        ("/R 90", Some(90), quarter, 90.0),
        ("/R 180", Some(180), half, 45.0),
        ("/R 270", Some(270), three, 90.0),
        ("/R -90", Some(270), three, 90.0),
        ("/R 450", Some(90), quarter, 90.0),
        ("/R null", Some(0), upright, 45.0),
        ("/R 8 0 R", Some(0), upright, 45.0),
        ("/R 45", None, upright, 45.0),
        ("/R 90.0", None, upright, 45.0),
        ("/R /A", None, upright, 45.0),
        ("/R 5 0 R", None, upright, 45.0),
    ] {
        let OwnAppearance::Drawn(drawing) = own(&format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (Hy) /DA (/Helv 0 Tf 0 g) \
                 /MK << /BG [0 1 0] {key} >> /Rect [40 60 160 120] /F 4 >>"
        )) else {
            panic!("{key}: drawn");
        };
        let notes = drawing.note.map(|note| note.text);
        assert!(drawing.pieces.len() == 2, "{key}: {:?}", drawing.pieces);
        assert!(
            !notes.is_some_and(|text| text.contains("null")),
            "{key}: {notes:?}"
        );
        let OwnKind::Field(found) = &drawing.pieces[1].kind else {
            panic!("{key}: the field piece");
        };
        assert_eq!(found.turn, turn, "{key}");
        let text = found.text(b"/Helv 0 Tf 0 g", 0, 0, None).expect("a text");
        let line = OwnLayout::Line {
            field,
            centred: false,
        };
        assert_eq!((text.prefix.as_str(), text.size), (prefix, size), "{key}");
        assert_eq!(text.layout, line, "{key}");
        let lines = found
            .text(b"/Helv 9 Tf 0 g", 0, 1 << 12, None)
            .expect("a text");
        let [l, b, r, t] = field;
        let inside = OwnLayout::Formatted {
            field: [l + 2.0, b + 2.0, r - 2.0, t - 2.0],
        };
        assert_eq!(
            (lines.prefix.as_str(), lines.layout),
            (prefix, inside),
            "{key}"
        );
    }
}

/// The marks for the notes of the run, in the reading mode of the list; the model gives none
/// itself. Catches a mark that another flag should have taken away, and one on a type of Table 171.
///
#[test]
fn what_invisible_and_an_empty_c_do_is_marked() {
    use crate::Purpose::{Print, View};
    for (keys, purpose, hidden, transparent, drawn) in [
        ("/Subtype /Foo /F 5", Print, true, false, false),
        ("/Subtype /Foo /F 1", View, true, false, false),
        ("/Subtype /Foo /F 1", Print, false, false, false),
        ("/Subtype /Foo /F 7", Print, false, false, false),
        ("/Subtype /Foo /F 4", Print, false, false, true),
        ("/Subtype /Projection /F 5", Print, false, false, true),
        ("/Subtype /RichMedia /F 1", View, false, false, true),
        (
            "/Subtype /Link /C [] /F 4 /AP << /N 5 0 R >>",
            Print,
            false,
            true,
            true,
        ),
        (
            "/Subtype /Link /C [] /BS << /W 2 >> /F 4 /AP << /N 5 0 R >>",
            Print,
            false,
            true,
            true,
        ),
        ("/Subtype /Link /C [] /F 4", Print, false, false, true),
        (
            "/Subtype /Link /C [] /F 2 /AP << /N 5 0 R >>",
            Print,
            false,
            false,
            false,
        ),
    ] {
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
            format!("<< /Type /Annot {keys} /Rect [40 40 160 160] >>").into_bytes(),
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 >>\nstream\n\nendstream"
                .to_vec(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the file opens");
        let page = doc.page(1).expect("page 1").expect("the page reads");
        let read = page.annotations_for(purpose).expect("the annotations read");
        let annotation = &read.value[0];
        assert_eq!(
            (
                annotation.hidden_by_invisible(),
                annotation.link_c_empty(),
                annotation.shown(),
            ),
            (hidden, transparent, drawn),
            "{keys}"
        );
        assert!(read.warnings.is_empty(), "{keys}: {:?}", read.warnings);
    }
}
