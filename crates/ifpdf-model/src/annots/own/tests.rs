//! T1 of brief S1-171 P1: the text of every own appearance of D2 equals the twin content that
//! gs 10.08 draws the annotation equal to (measure `s1171_twins`, its generator
//! `docs/tasks/S1-171/method/s1171_twins_gen.py`; the rows below are its page 1 annotation and its
//! page 2 twin, inside the outer `q … Q`), numbers to 1e-6.
use super::{
    OWN_CIRCLE, OWN_FREETEXT, OWN_FREETEXT_DA, OWN_INK, OWN_LINE, OWN_POLYGON, OWN_POLYLINE,
    OWN_RD_ORDER, OWN_SQUARE, OWN_SQUIGGLY, OWN_STRIKEOUT, OWN_TEXT, OWN_UNDERLINE, OWN_WIDGET,
    OwnAppearance, OwnDrawing, OwnFont, OwnKind, OwnLayout, OwnPiece, OwnText, OwnTextFont,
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
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
        annot.as_bytes().to_vec(),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the file opens");
    let page = doc.page(1).expect("page 1").expect("the page reads");
    let annotations = page.annotations().expect("the annotations read").value;
    annotations[0].own_appearance(&mut &doc).expect("no error")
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
        twin: "/Ga gs 1 1 0 0 k 40 40 120 120 re f 0 1 1 0 K 4 w 42 42 116 116 re S",
        note: Some((READ, OWN_SQUARE)),
        font: Font::None,
    },
    Row {
        name: "p0_sq_ca_noic",
        annot: "<< /Type /Annot /Subtype /Square /C [0 1 1 0] /CA 0.5 /BS << /W 4 >> /Rect [40 40 160 160] /F 4 >>",
        twin: "0 1 1 0 K 4 w 40 40 120 120 re S",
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
        twin: "q /Ga gs 1 1 0 0 k 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c f Q 0 1 1 0 K 4 w 40 100 m 40 133.110085 66.889915 160 100 160 c 133.110085 160 160 133.110085 160 100 c 160 66.889915 133.110085 40 100 40 c 66.889915 40 40 66.889915 40 100 c S",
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
        twin: "0 1 1 0 K 1 w 1 J 1 j 40 50 m 80 150 l 120 60 l 160 140 l S",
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
    // P2 E12: the endings with the polyline as one more subpath of each paint (measure
    // `s1171_p2_twins`; `pl_le` is P1's `p0_pl_le`, not drawn there).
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
    // P2 E4: the border in T (A60; measure `s1171_p2_twins`, `ft_bc_*`, `ft_da_tc`).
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
    // P2 E11: a line ending's wrong `/IC` (A64; measure `s1171_p2_twins`).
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
    // T1 of brief S1-179 P2 (D5; measure `s1179_p2`, twin `eq`): a key gs does not read gives the
    // drawing of the dictionary without it; one row per class, on one subtype of its class.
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
            "ca_ln",
            "/Subtype /Line /C [1 0 0] /Border [0 0 3] /L [50 50 150 150] /CA 0.5",
            "/Subtype /Line /C [1 0 0] /Border [0 0 3] /L [50 50 150 150]",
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
    // Widget field text (D5: `wd_da_w`, `wd_da_2tf`, `wd_comb`; D9 `eq`: `wd_bom8`):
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
            plain.text(b"/Helv 12 Tf 0 0 1 rg 3 w", 0, 0),
            plain.text(da, 0, 0),
        ),
        (
            "wd_da_2tf",
            plain.text(b"/Helv 12 Tf /TiBo 20 Tf 0 0 1 rg", 0, 0),
            plain.text(b"/TiBo 20 Tf 0 0 1 rg", 0, 0),
        ),
        ("wd_comb", plain.text(da, 0, 1 << 24), plain.text(da, 0, 0)),
    ] {
        assert!(got.is_some(), "{name}: drawn");
        assert_eq!(got, want, "{name}");
    }
    let bom8 = field("<EFBBBF4879>")
        .text(da, 0, 0)
        .expect("wd_bom8: drawn");
    assert_eq!(
        bom8.bytes, b"\xEF\xBB\xBFHy",
        "wd_bom8: three WinAnsi codes, then Hy"
    );
    // Brief S1-308 P1, D3: the run drops a UTF-16BE mark, by a rule of its own for a multi-line
    // field; here the value stays whole for both (`wd_bom16`).
    for ff in [0, 1 << 12] {
        let bom16 = field("<FEFF00480079>")
            .text(da, 0, ff)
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
    // D9 (measure `s1179_p2b`, `pg_ic_out_c` `eq`): a vertex outside `/Rect`, drawn unclipped.
    let OwnAppearance::Drawn(drawing) = own(&annot(
        "/Subtype /Polygon /C [1 0 0] /Border [0 0 3] /Vertices [20 50 150 60 100 190] /IC [0 0 1]",
    )) else {
        panic!("pg_ic_out: not drawn");
    };
    // The twin of `pg_ic_out_c` (`method/s1179_p2b_gen.py`).
    let twin =
        "0 0 1 rg 20 50 m 150 60 l 100 190 l h f 1 0 0 RG 3 w 20 50 m 150 60 l 100 190 l h S";
    assert!(same(&as_twin(&drawing), twin), "pg_ic_out: no clip");
}

/// The shapes left *not drawn here* (brief S1-171, D2 (b), (d); P2): P1's `p0_pl_le` is drawn
/// now (the `pl_le` row), a single `/LE` name of a `PolyLine` is not; `/BE`, `/Path`, `/MK /R` not
/// 0; P2 E4: a `FreeText` `/DA` with `w`, two `Tf` or a fill colour of 2 numbers (the `ft_da_color`
/// row of P1 is drawn now, above); one row per P2 rule the model decides. P1's `hl_c` is drawn
/// now (`highlight_is_one_group_per_quadrilateral`), `sq_c2` stops after its fill
/// (`a_wrong_colour_stops_after_the_drawing`), `ft_contents` is drawn
/// (`text_pieces_are_the_twin_layout`, `ft_text_ca`).
#[test]
fn own_appearance_leaves_the_unmeasured_shapes() {
    for (name, body) in [
        (
            "ft_neg_size",
            "/Subtype /FreeText /DA (/Helv -1 Tf) /Contents (x)",
        ),
        (
            "ft_big",
            "/Subtype /FreeText /DA (/Helv 52 Tf) /Contents (x)",
        ),
        (
            "ft_rot_45_5",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /Contents (x) /Rotate 45.5",
        ),
        // K3 (`s1109_kinds`): a width 0 of `/Border` without `/C`, unlike `w0_ln`.
        (
            "an_line_b0_le_ic",
            "/Subtype /Line /L [50 100 150 100] /LE [/ClosedArrow /Circle] /Border [0 0 0] /IC [0 1 0]",
        ),
        (
            "ft_da_devicen",
            "/Subtype /FreeText /DA (/Helv 12 Tf /DeviceN cs 1 sc) /Contents (x)",
        ),
        ("ft_bytes", "/Subtype /FreeText /Contents (caf\\351)"),
        (
            "ft_it_nocl",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /IT /FreeTextCallout",
        ),
        (
            "ft_cl_ca",
            "/Subtype /FreeText /DA (/Helv 12 Tf) /CL [10 10 100 100] /IT /FreeTextCallout /LE /OpenArrow /CA 0.5",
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
            "pp_bytes",
            "/Subtype /Popup /Open true /Contents (it's) /T (Me)",
        ),
        (
            "hl_l0",
            "/Subtype /Highlight /QuadPoints [50 120 150 80 50 80 150 80] /C [1 1 0]",
        ),
        (
            "ft_da_w_cl",
            "/Subtype /FreeText /DA (/Helv 12 Tf 2 w 0 0 1 rg) /Border [0 0 1] /CL [10 10 40 40]",
        ),
        (
            "ft_da_rg2",
            "/Subtype /FreeText /DA (/Helv 12 Tf 0 1 rg) /Border [0 0 1]",
        ),
    ] {
        let annot = format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
        assert_eq!(own(&annot), OwnAppearance::Other, "{name}");
    }
    // S1-179 P1, D3: a `FreeText` at 60, an outline gauge the `/Rect` gate does not lower
    // (`h_ft60_low`), is drawn by the model (the run checks its font); at 52 (`ft_big`), between
    // the sizes drawn (coordinator decision P1 (1)), it is not.
    let OwnAppearance::Drawn(drawing) = own(
        "<< /Type /Annot /Subtype /FreeText /DA (/Helv 60 Tf) /Contents (x) /Rect [40 40 160 160] /F 4 >>",
    ) else {
        panic!("ft_60: not drawn");
    };
    assert!(
        drawing
            .pieces
            .iter()
            .any(|piece| matches!(&piece.kind, OwnKind::Text(text) if text.size == 60.0)),
        "ft_60: {:?}",
        drawing.pieces
    );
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

/// T1, P2 E11 (`docs/research/29` §1.6.18; measure `s1171_p2_twins`): a colour of a wrong form
/// keeps what the subtype drew before it (the twin of what gs draws), then stops, its text naming
/// the subtype and the key; nothing drawn before it: no piece.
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

/// T1, brief S1-179 P2, D8 geometry (`docs/research/29` §1.6.5, §1.6.6; measures `s1179_p2`,
/// `s1179_p2b`, generators `docs/tasks/S1-179/method/s1179_p2_gen.py`, `s1179_p2b_gen.py`): the
/// drawing equals the twin content or the drawing of the twin dictionary gs draws equal; the
/// `FreeText` `/RD` by ISO 32000-2 Table 177 equals the dictionary with `/Rect` cut in that order.
#[test]
fn own_geometry_is_the_twin_content() {
    let annot = |body: &str| format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>");
    // `path_pl_c`, `path_ink_round`: the content twins.
    for (name, body, twin) in [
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
    // `ca_ln_le_t`: each ending fill under the opacity, the strokes at 100 % (the parts of the
    // twin `LINE_CA`).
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
    for key in ["/CA", "/ca"] {
        let OwnAppearance::Drawn(drawing) = own(&annot(&format!(
            "/Subtype /Line /C [1 0 0] /Border [0 0 3] /L [50 50 150 150] /LE [/Circle /ClosedArrow] /IC [0 0 1] {key} 0.5"
        ))) else {
            panic!("ca_ln_le {key}: drawn");
        };
        assert_eq!(drawing.pieces.len(), twin.len(), "ca_ln_le {key}");
        for (piece, (text, opacity)) in drawing.pieces.iter().zip(&twin) {
            assert!(same(inner(piece), text), "ca_ln_le {key}: {}", piece.text);
            assert_eq!(piece.opacity, *opacity, "ca_ln_le {key}: {}", piece.text);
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
    // T5 of brief S1-308 P1, D7 (measure `s308_wd`): under a `/Parent` the `/MK` colours alone
    // are drawn with any own `/FT` or none, with or without an own `/T`; without a `/Parent` a
    // widget needs both. Catches the gate of the widget too narrow or too wide.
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

/// T1, brief S1-179 P2, D6 (measures `s1179_p2`, `s1179_p2b`, generators
/// `docs/tasks/S1-179/method/s1179_p2_gen.py`, `s1179_p2b_gen.py`): a key of a wrong type keeps
/// the pieces of the twin dictionary gs draws equal to what it draws before the stop (two paths to
/// one answer), then stops with the text of the subtype and the key; nothing before it: no piece.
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

/// T8 of brief S1-308 P1 (D14; measures `s308_kinds`, `s308k_both`): a `/ca` that refers to itself,
/// alone or beside a `/CA` that is null or loops too, ends the drawing where gs needs the opacity, a
/// `Line` with filled endings at its line; a kind without a fill is drawn whole, then stops; a
/// `Highlight` is drawn and does not stop. The pieces are those of the twin dictionary (two paths to
/// one answer). A broken object that does not loop is not drawn here. Catches the classes of D14
/// mixed up and every broken object taken for a loop.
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
    let broken = read(&format!("{under} /ca 6 0 R"), "foo");
    assert!(matches!(broken, OwnAppearance::Other), "{broken:?}");
}

/// T1, P2 E10 (A51, A52; measure `s1171_p2_twins`, `hl_*`): one grouped piece per quadrilateral,
/// its text the twin's form XObject content, the arcs cut at every multiple of 90°, the group bbox
/// the twin's, composited Normal for the first and Multiply for every later one.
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
                    None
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
        state: Vec::new(),
        prefix: prefix.to_string(),
        layout,
        bytes: bytes.to_vec(),
    }
}

/// T1, P2 E4–E9 (measure `s1171_p2_twins`): the plain pieces of each text case are the twin's
/// content before its text, and each text piece has the font source, size, colour, kept
/// operators, prefix and layout of the twin's text object; the `/CL` without `/IT` draws no
/// callout; the `/LE` array and a wrong callout `/IC` give their notes.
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
        Text(OwnText, Option<f64>),
    }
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
            vec![Is::Text(shown(helv(), 12.0, &blue, "", field(42.0, 42.0, 158.0, 158.0), b"Hy\rAB"), Some(0.5))],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_ctext",
            "/Subtype /FreeText /Contents (L1\\rL2) /C [1 1 0] /DA (/Helv 12 Tf) /Border [0 0 0]".into(),
            "/Rect [40 40 160 60]",
            vec![
                plain("1 1 0 rg 40 40 120 20 re f"),
                Is::Text(shown(helv(), 12.0, &[1.0, 1.0, 0.0], "", field(42.0, 42.0, 158.0, 58.0), b"L1\rL2"), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_size0",
            "/Subtype /FreeText /DA (/Helv 0 Tf 0 0 1 rg) /Contents (Hy) /Border [0 0 2]".into(),
            "",
            vec![plain(border2)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot90",
            format!("{ft}/Contents (Hy) /Border [0 0 2] /Rotate 90"),
            "",
            vec![
                plain(border2),
                Is::Text(shown(helv(), 12.0, &blue, "0 1 -1 0 0 0 cm", field(40.0, -160.0, 160.0, -40.0), b"Hy"), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot180",
            format!("{ft}/Contents (Hy) /Border [0 0 0] /Rotate 180"),
            "",
            vec![Is::Text(shown(helv(), 12.0, &blue, "-1 0 0 -1 0 0 cm", field(-160.0, -160.0, -40.0, -40.0), b"Hy"), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot270",
            format!("{ft}/Contents (Hy) /Border [0 0 0] /Rotate 270"),
            "",
            vec![Is::Text(shown(helv(), 12.0, &blue, "0 -1 1 0 0 0 cm", field(-160.0, 40.0, -40.0, 160.0), b"Hy"), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_rot45",
            format!("{ft}/Contents (Hy) /Border [0 0 0] /Rotate 45"),
            "",
            vec![Is::Text(shown(helv(), 12.0, &blue, "", field(42.0, 42.0, 158.0, 158.0), b"Hy"), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl",
            cl("/CL [10 10 30 100 100 100] /LE /ClosedArrow /IC [1 1 0]"),
            "/Rect [100 60 180 140]",
            vec![
                plain(&format!("0 0 1 RG 2 w 101 61 78 78 re S {arrow}")),
                Is::Text(cl_text.clone(), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl_arr",
            cl("/CL [10 10 30 100 100 100] /LE [/ClosedArrow /Circle] /IC [1 1 0]"),
            "/Rect [100 60 180 140]",
            vec![
                plain(&format!("0 0 1 RG 2 w 101 61 78 78 re S {arrow}")),
                Is::Text(cl_text.clone(), None),
            ],
            Some((READ, super::OWN_FREETEXT_LE)),
        ),
        (
            "ft_cl4",
            cl("/CL [10 10 100 100] /LE /OpenArrow"),
            "/Rect [100 60 180 140]",
            vec![
                plain("0 0 1 RG 2 w 101 61 78 78 re S 1 w 10 10 m 100 100 l S q 1 0 0 1 10 10 cm -0.707107 -0.707107 0.707107 -0.707107 0 0 cm 2 w -6 -4 m -0.833333 0 l -6 4 l S Q"),
                Is::Text(cl_text.clone(), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl_dash",
            format!("{ft}/Contents (Hy) /IT /FreeTextCallout /BS << /W 2 /S /D /D [4 2] >> /CL [10 10 100 100] /LE /OpenArrow"),
            "/Rect [100 60 180 140]",
            vec![
                plain("0 0 1 RG [4 2] 0 d 2 w 101 61 78 78 re S [] 0 d 1 w 10 10 m 100 100 l S q 1 0 0 1 10 10 cm -0.707107 -0.707107 0.707107 -0.707107 0 0 cm [4 2] 0 d 2 w -12 -8 m -1.666667 0 l -12 8 l S Q"),
                Is::Text(cl_text.clone(), None),
            ],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "ft_cl_ic2",
            cl("/CL [10 10 30 100 100 100] /LE /Circle /IC [1 0]"),
            "/Rect [100 60 180 140]",
            vec![
                plain("0 0 1 RG 2 w 101 61 78 78 re S 1 w 10 10 m 30 100 l 100 100 l S q 1 0 0 1 10 10 cm -0.21693 -0.976187 0.976187 -0.21693 0 0 cm 2 w Q"),
                Is::Text(cl_text.clone(), None),
            ],
            Some((READ, super::OWN_FREETEXT_IC)),
        ),
        // Table 177: `/CL` without `/IT /FreeTextCallout` draws no callout (gs does, `t_ft_cl`).
        (
            "ft_cl_noit",
            format!("{ft}/Contents (Hy) /Border [0 0 2] /CL [10 10 100 100] /LE /OpenArrow"),
            "/Rect [100 60 180 140]",
            vec![plain("0 0 1 RG 2 w 101 61 78 78 re S"), Is::Text(cl_text.clone(), None)],
            Some((READ, OWN_FREETEXT)),
        ),
        (
            "pp_own",
            "/Subtype /Popup /Open true /Contents (Own text) /T (Me) /C [1 0 0]".into(),
            "",
            vec![plain(window), Is::Text(pp_text(b"Own text"), None), plain(&bar("1 0 0")), Is::Text(title.clone(), None)],
            None,
        ),
        (
            "pp_noc",
            "/Subtype /Popup /Open true /Contents (Own text) /T (Me)".into(),
            "",
            vec![plain(window), Is::Text(pp_text(b"Own text"), None), plain(&bar("1 1 0")), Is::Text(title.clone(), None)],
            None,
        ),
        (
            "pp_parent",
            "/Subtype /Popup /Open true /Parent << /Type /Annot /Subtype /Text /Rect [10 10 30 30] /C [0 0 1] /Contents (Parent text) /T (Me) >> /Contents (Own) /T (No) /C [1 0 0]".into(),
            "",
            vec![plain(window), Is::Text(pp_text(b"Parent text"), None), plain(&bar("0 0 1")), Is::Text(title.clone(), None)],
            None,
        ),
        (
            "st_draft",
            "/Subtype /Stamp /Name /Draft".into(),
            "/Rect [5 75 195 125]",
            vec![
                plain(&frames(&stamp(100.0, 100.0, 1.0), "0.937255 0.25098 0.137255")),
                Is::Text(caption(&stamp(100.0, 100.0, 1.0), 30.0, red, 13.0, b"DRAFT"), None),
            ],
            Some((REP, super::OWN_STAMP)),
        ),
        (
            "st_fpr",
            "/Subtype /Stamp /Name /ForPublicRelease /C [1 0] /CA 0.5".into(),
            "/Rect [5 75 195 125]",
            vec![
                plain(&frames(&stamp(100.0, 100.0, 1.0), "0.184314 0.682353 0.286275")),
                Is::Text(caption(&stamp(100.0, 100.0, 1.0), 18.0, [47.0 / 255.0, 174.0 / 255.0, 73.0 / 255.0], 26.0, b"FOR PUBLIC"), None),
                Is::Text(caption(&stamp(100.0, 100.0, 1.0), 18.0, [47.0 / 255.0, 174.0 / 255.0, 73.0 / 255.0], 8.5, b"RELEASE"), None),
            ],
            Some((REP, super::OWN_STAMP)),
        ),
        (
            "st_half",
            "/Subtype /Stamp /Name /Draft".into(),
            "/Rect [20 30 115 55]",
            vec![
                plain(&frames(&stamp(67.5, 42.5, 0.5), "0.937255 0.25098 0.137255")),
                Is::Text(caption(&stamp(67.5, 42.5, 0.5), 30.0, red, 13.0, b"DRAFT"), None),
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

/// T1, P2 E7 (measure `s1171_p2_twins`, `wd_*`): the field piece after the `/MK` piece, and its
/// text by [`super::OwnField::text`] with the `/DA`, `/Q`, `/Ff` the run completes; the rules of
/// *not drawn here* the model decides.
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
    for (name, da, q, ff, expected) in [
        (
            "wd_q0",
            "/Helv 12 Tf 1 0 0 rg",
            0,
            0,
            Some((12.0, vec![1.0, 0.0, 0.0], vec![], false)),
        ),
        (
            "wd_q1",
            "/Helv 12 Tf 1 0 0 rg",
            1,
            0,
            Some((12.0, vec![1.0, 0.0, 0.0], vec![], true)),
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
            )),
        ),
        (
            "wd_tz",
            "/Helv 12 Tf 0 0 1 rg 2 Tz",
            1,
            0,
            Some((12.0, vec![0.0, 0.0, 1.0], vec![(2.0, "Tz")], true)),
        ),
        // 0.75 · the height 120: 90, an outline gauge of the map fonts (S1-179 P1, D3).
        (
            "wd_tf0_small",
            "/Helv 0 Tf",
            0,
            0,
            Some((90.0, vec![], vec![], false)),
        ),
        // Brief S1-179 P2, D8: `TL`, `Ts`, `Tr` kept as `Tz`, `Tc`, `Tw` are.
        (
            "wd_tl",
            "/Helv 12 Tf 2 TL",
            0,
            0,
            Some((12.0, vec![], vec![(2.0, "TL")], false)),
        ),
        ("wd_neg", "/Helv -1 Tf", 0, 0, None),
        ("wd_zero_real", "/Helv 0.0 Tf", 0, 0, None),
        ("wd_unknown", "/Helv 12 Tf foo", 0, 0, None),
    ] {
        let got = super::OwnField {
            value: b"Hello Hy".to_vec(),
            da: None,
            q: None,
            ff: None,
            rect: [40.0, 40.0, 160.0, 160.0],
        }
        .text(da.as_bytes(), q, ff);
        let expected = expected.map(|(size, color, state, centred)| OwnText {
            font: font(),
            size,
            color: (!color.is_empty()).then_some(color),
            state,
            prefix: String::new(),
            layout: line(centred),
            bytes: b"Hello Hy".to_vec(),
        });
        assert_eq!(got, expected, "{name}");
    }
    // Brief S1-179 P2, D8: `/Q 2` right-justified (`wd_q2`, T4 in `ifpdf-render`); no font of
    // `/DA`, Helvetica 12 in its colour (`wd_da_notf_t`).
    let field = super::OwnField {
        value: b"Hello Hy".to_vec(),
        da: None,
        q: None,
        ff: None,
        rect: [40.0, 40.0, 160.0, 160.0],
    };
    let q2 = field.text(b"/Helv 12 Tf", 2, 0).expect("wd_q2: drawn");
    assert_eq!(
        q2.layout,
        OwnLayout::Right {
            field: [40.0, 40.0, 160.0, 160.0]
        },
        "wd_q2"
    );
    let notf = field.text(b"0 0 1 rg", 0, 0).expect("wd_da_notf: drawn");
    assert_eq!(
        (notf.font, notf.size, notf.color),
        (
            OwnTextFont::Named("Helvetica"),
            12.0,
            Some(vec![0.0, 0.0, 1.0])
        ),
        "wd_da_notf"
    );
    // Brief S1-179 P2, D5 (`wd_ml`; `docs/research/29` §1.6.16): a multi-line field is the
    // `FreeText` layout in `/Rect` minus 2 on each side. Comb, `w` and two `Tf`: T1 of P2 in
    // `own_appearance_is_the_twin_content`.
    let multi = super::OwnField {
        value: b"Hello Hy".to_vec(),
        da: None,
        q: None,
        ff: None,
        rect: [40.0, 40.0, 160.0, 160.0],
    }
    .text(b"/Helv 12 Tf", 0, 1 << 12)
    .expect("wd_multiline: drawn");
    assert_eq!(
        multi.layout,
        OwnLayout::Formatted {
            field: [42.0, 42.0, 158.0, 158.0]
        },
        "wd_multiline"
    );
    // `0 Tf`: 0.75 · the height (A59). S1-179 P1, D3: 90 at height 120 drawn (`wd_tf0_small`,
    // the run checks the font); 49.5 at height 66, between the sizes drawn (coordinator decision
    // P1 (1)), not; 22.5 at height 30. Above 97 pt, and a `Tz` other than 100 above 30 pt, not
    // drawn here.
    let field = |b: f64| super::OwnField {
        value: b"Hy".to_vec(),
        da: None,
        q: None,
        ff: None,
        rect: [40.0, b, 160.0, 160.0],
    };
    let size = |b: f64, da: &[u8]| field(b).text(da, 0, 0).map(|text| text.size);
    assert_eq!(size(94.0, b"/Helv 0 Tf"), None, "wd_tf0 at 49.5");
    assert_eq!(size(130.0, b"/Helv 0 Tf"), Some(22.5));
    assert_eq!(size(40.0, b"/Helv 97.25 Tf"), None, "above 97");
    assert_eq!(size(40.0, b"/Helv 40 Tf 0 g 50 Tz"), None, "Tz above 30");
}
