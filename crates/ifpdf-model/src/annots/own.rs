//! The own appearance gs draws for a print annotation without `/AP`: pieces of content text that
//! the render runs as it runs the border of a `Link` ([`super::LinkBorder::content`]), each in
//! the initial graphics state with the page resources. The text of every subtype is the twin
//! content that gs 10.08 draws the annotation equal to. Numbers are written in Rust `{}` form,
//! with no exponent.
//!
//!
use std::cell::Cell;
use std::fmt::Write as _;

use ifpdf_cos::{Error, ErrorKind, Object};

use super::Annotation;
use super::border::{
    BorderNote, Dash, Key as RawKey, LinkView, Resolve, Styles, dash_of, number, numbers_of, read,
};
use crate::value::Value;

/// The `pdf.gs_reading` notes of a drawn own appearance: ISO 32000-2 Table 166 requires `/AP` for
/// the subtype (not for a `/Rect` of zero width and height); gs 10.08 draws its own appearance,
/// silently.
pub const OWN_SQUARE: &str =
    "Square without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_CIRCLE: &str =
    "Circle without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_POLYGON: &str =
    "Polygon without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_POLYLINE: &str =
    "PolyLine without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_LINE: &str =
    "Line without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_INK: &str =
    "Ink without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_UNDERLINE: &str =
    "Underline without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_STRIKEOUT: &str =
    "StrikeOut without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_SQUIGGLY: &str =
    "Squiggly without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_TEXT: &str =
    "Text without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_WIDGET: &str =
    "Widget without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_FREETEXT: &str =
    "FreeText without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";
pub const OWN_HIGHLIGHT: &str =
    "Highlight without /AP (ISO 32000-2 Table 166: required): drawn with an own appearance";

/// The drawn `pdf.gs_repair` note of a `Stamp` without `/AP` whose `/Name` is a name outside the
/// 14 gs draws: gs warns, draws nothing and never stops on it. Given as [`OwnAppearance::Empty`]
/// with the note.
pub const OWN_STAMP_UNKNOWN: &str = "Stamp without /AP (ISO 32000-2 Table 166: required) of a /Name outside Table 184: nothing drawn";

/// The `pdf.gs_reading` note of a `Polygon` without `/AP` with `/Path` and without
/// `/Vertices`: gs draws nothing, silently. Given as [`OwnAppearance::Empty`] with the note.
///
pub const OWN_POLYGON_PATH: &str = "Polygon without /AP (ISO 32000-2 Table 166: required) with /Path and no /Vertices: nothing drawn";

/// The drawn `pdf.gs_repair` note of a `Stamp` without `/AP` (A66): gs reports "BT found
/// inside a text block" for its caption and never stops on it.
pub const OWN_STAMP: &str =
    "Stamp without /AP (ISO 32000-2 Table 166: required): its caption drawn";

/// The `pdf.gs_reading` notes of a line ending's `/IC` of a wrong form (A64): an ending that
/// fills first is not drawn, `ClosedArrow` without its fill, silently as gs does.
pub const OWN_LINE_IC: &str = "Line /IC not 0, 1, 3 or 4 numbers (ISO 32000-2 Table 178): the endings drawn without their fill";
pub const OWN_POLYLINE_IC: &str = "PolyLine /IC not 0, 1, 3 or 4 numbers (ISO 32000-2 Table 181): the endings drawn without their fill";
pub const OWN_FREETEXT_IC: &str = "FreeText /IC not 0, 1, 3 or 4 numbers (ISO 32000-2 Table 177): the callout ending drawn without its fill";

/// The `pdf.gs_reading` note of a `FreeText` callout `/LE` array (A61): ISO 32000-2 Table
/// 177 types `LE` a name; gs draws the first item.
pub const OWN_FREETEXT_LE: &str =
    "FreeText /LE an array (ISO 32000-2 Table 177: a name): its first name drawn";

/// The `pdf.by_standard` note of a widget `/Q 2`.
///
pub const OWN_WIDGET_Q2: &str =
    "Widget /Q 2 right-justified by ISO 32000-2 Table 228 at x1 - 2 - the advance";

/// The `pdf.gs_reading` note of a `PolyLine` `/LE` that is one name.
///
pub const OWN_POLYLINE_LE: &str = "PolyLine /LE a name (ISO 32000-2 Table 181: an array): its ending drawn at the first point only";

/// The `pdf.gs_repair` note of an open `Popup` whose source dictionary is the page (A65): gs
/// draws the window and its frame, then ends the annotation with an error.
pub const OWN_POPUP_PAGE: &str = "Popup without /AP whose /Parent is absent and /P a page: the window drawn, then the annotation ends (the page /Contents is not a string)";

/// The drawn-then-stop `pdf.gs_repair` text of a colour key of a wrong form: what the
/// subtype drew before the key stays, then gs ends the annotation with an error, a stop
/// under `-dPDFSTOPONERROR`.
macro_rules! wrong {
    ($subtype:literal, $key:literal) => {
        concat!(
            $subtype,
            " without /AP: ",
            $key,
            " not 0, 1, 3 or 4 numbers; drawn up to it, then the annotation ends"
        )
    };
}

/// The texts of [`wrong!`] by subtype and key.
pub const OWN_WRONG_COLOR: [&str; 17] = [
    wrong!("Square", "/C"),
    wrong!("Square", "/IC"),
    wrong!("Circle", "/C"),
    wrong!("Circle", "/IC"),
    wrong!("Polygon", "/C"),
    wrong!("Polygon", "/IC"),
    wrong!("Line", "/C"),
    wrong!("PolyLine", "/C"),
    wrong!("Ink", "/C"),
    wrong!("Highlight", "/C"),
    wrong!("Underline", "/C"),
    wrong!("StrikeOut", "/C"),
    wrong!("Squiggly", "/C"),
    wrong!("FreeText", "/C"),
    wrong!("Popup", "/C"),
    wrong!("Widget", "/MK /BG"),
    wrong!("Widget", "/MK /BC"),
];

/// The text of [`OWN_WRONG_COLOR`] for `subtype` and `key` (`IC`, `BG`, `BC`, else `/C`).
fn wrong_text(subtype: &[u8], key: &[u8]) -> &'static str {
    let index = match (subtype, key) {
        (b"Square", b"IC") => 1,
        (b"Square", _) => 0,
        (b"Circle", b"IC") => 3,
        (b"Circle", _) => 2,
        (b"Polygon", b"IC") => 5,
        (b"Polygon", _) => 4,
        (b"Line", _) => 6,
        (b"PolyLine", _) => 7,
        (b"Ink", _) => 8,
        (b"Highlight", _) => 9,
        (b"Underline", _) => 10,
        (b"StrikeOut", _) => 11,
        (b"Squiggly", _) => 12,
        (b"FreeText", _) => 13,
        (b"Popup", _) => 14,
        (b"Widget", b"BG") => 15,
        _ => 16,
    };
    OWN_WRONG_COLOR.get(index).copied().unwrap_or_default()
}

/// The drawn-then-stop `pdf.gs_repair` text of a key of a wrong type: what the subtype drew before
/// the key stays, then gs ends the annotation with an error, a stop under `-dPDFSTOPONERROR`.
///
macro_rules! stop {
    ($subtype:literal, $what:literal) => {
        concat!(
            $subtype,
            " without /AP: ",
            $what,
            "; drawn up to it, then the annotation ends"
        )
    };
}

/// The texts of [`stop!`]: a `FreeText` `/Contents` (0), `/CL` (1), `/Rotate` (2); a widget `/Q`
/// (3), `/Ff` (4); a `Popup` `/Contents` (5), `/T` (6); a `PolyLine` `/Path` (7); a `Stamp`
/// `/Name` (8). Then the texts of a reference chain that loops as the value of `/CA` or `/ca`, of
/// any subtype (measures `s308_loop`, `s308_kinds`): `/CA`, all drawn opaque (9); `/ca` on a
/// drawing without a fill under the opacity, all drawn (10), and on one with it, drawn up to the
/// first such fill (11). Then `/CA` or `/ca` that is no number, all drawn (12; measure `s358_own`,
/// `_name`).
pub const OWN_STOP: [&str; 13] = [
    stop!("FreeText", "/Contents not a string"),
    stop!("FreeText", "/CL not 4 or 6 numbers"),
    stop!("FreeText", "/Rotate not a number"),
    stop!("Widget", "/Q not an integer"),
    stop!("Widget", "/Ff not an integer"),
    stop!("Popup", "/Contents not a string"),
    stop!("Popup", "/T not a string"),
    stop!("PolyLine", "/Path beside /Vertices"),
    stop!("Stamp", "/Name a string, not a name"),
    "annotation without /AP: /CA refers to a reference chain that loops; drawn opaque",
    "annotation without /AP: /ca refers to a reference chain that loops; read as absent",
    stop!("annotation", "/ca refers to a reference chain that loops"),
    "annotation without /AP: /CA or /ca is not a number; read as absent",
];

/// The text of a reference chain that loops as the value of a key.
macro_rules! looping {
    ($key:literal) => {
        looping!($key, "drawn up to it, then the annotation ends")
    };
    ($key:literal, $then:literal) => {
        concat!(
            "annotation without /AP: ",
            $key,
            " refers to a reference chain that loops; ",
            $then
        )
    };
}

/// The drawn-then-stop `pdf.gs_repair` texts of a key, named without its slash, whose reference
/// chain loops (measures `s316_shapes`, `s316_keys`): what gs drew before it read the key stays,
/// a stop under `-dPDFSTOPONERROR`. `W`, `S`, `D` are of `/BS`, `BG` and `BC` of `/MK`.
///
pub const OWN_LOOP: [(&str, &str); 29] = [
    ("C", looping!("/C")),
    ("IC", looping!("/IC")),
    ("BS", looping!("/BS")),
    ("W", looping!("/BS /W")),
    ("S", looping!("/BS /S")),
    ("D", looping!("/BS /D")),
    ("Border", looping!("/Border")),
    ("RD", looping!("/RD")),
    ("L", looping!("/L")),
    ("LE", looping!("/LE")),
    ("Vertices", looping!("/Vertices")),
    ("Path", looping!("/Path")),
    ("InkList", looping!("/InkList")),
    ("QuadPoints", looping!("/QuadPoints")),
    ("Contents", looping!("/Contents")),
    ("Rotate", looping!("/Rotate")),
    ("CL", looping!("/CL")),
    ("DA", looping!("/DA")),
    ("V", looping!("/V")),
    ("Q", looping!("/Q")),
    ("Ff", looping!("/Ff")),
    ("Parent", looping!("/Parent")),
    ("FT", looping!("/FT")),
    ("T", looping!("/T")),
    ("MK", looping!("/MK")),
    ("BG", looping!("/MK /BG")),
    ("BC", looping!("/MK /BC")),
    ("Open", looping!("/Open")),
    ("Name", looping!("/Name")),
];

/// The drawn `pdf.gs_repair` texts of a key whose reference chain loops and that gs draws past:
/// the `/IC` of the line endings, `/IT`, and the `/Path` of an `Ink` with `/InkList`; of a
/// `/Border` beside a `/BS` dictionary, which gs reads and the standard ignores (measure
/// `s316k_keys`); the last, of a border key of a fill alone (measure `s381_shapes`, `fill_*`).
///
pub const OWN_LOOP_DRAWN: [&str; 5] = [
    looping!("/IC", "drawn without the endings"),
    looping!("/IT", "read as absent"),
    looping!("/Path", "read as absent"),
    looping!("/Border", "ignored beside /BS (ISO 32000-2 Table 166)"),
    looping!("a border key", "read as absent without /C"),
];

/// What gs draws of an annotation whose key loops.
enum Past {
    /// Nothing, then the stop of the text.
    Nothing(&'static str),
    /// The part the reader gives, then the stop.
    Part(&'static str),
    /// The drawing the reader gives, with the note.
    Drawn(&'static str),
}

/// Not measured.
fn past_loop_of(subtype: &[u8], key: &[u8]) -> Option<Past> {
    let text = OWN_LOOP
        .iter()
        .find(|(name, _)| name.as_bytes() == key)
        .map_or("", |(_, text)| text);
    let [ic, it, path, ..] = OWN_LOOP_DRAWN;
    Some(match (subtype, key) {
        (_, b"IT") => Past::Drawn(it),
        (b"Line" | b"PolyLine" | b"FreeText", b"IC") => Past::Drawn(ic),
        (b"Ink", b"Path") => Past::Drawn(path),
        (b"Square" | b"Circle" | b"Polygon", b"C")
        | (b"PolyLine", b"LE")
        | (b"FreeText", b"Contents" | b"Rotate" | b"LE" | b"CL" | b"BS" | b"DA")
        | (b"Widget", b"V" | b"DA" | b"Q" | b"Ff" | b"Parent" | b"BC")
        | (b"Popup", b"Contents" | b"T") => Past::Part(text),
        (b"Square" | b"Circle", b"IC" | b"BS" | b"W" | b"S" | b"D" | b"Border" | b"RD")
        | (b"Line", b"L" | b"C" | b"BS" | b"W" | b"LE")
        | (b"PolyLine", b"Vertices" | b"Path" | b"BS" | b"C")
        | (b"Polygon", b"Vertices")
        | (b"Ink", b"InkList" | b"C")
        | (b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly", b"QuadPoints" | b"C")
        | (b"FreeText", b"C" | b"RD")
        | (b"Widget", b"FT" | b"T" | b"MK" | b"BG")
        | (b"Popup", b"C" | b"Open" | b"Parent")
        | (b"Stamp", b"Name") => Past::Nothing(text),
        _ => return None,
    })
}

/// The `pdf.by_standard` note of a key of an own appearance that is null or refers to a missing
/// object, where gs ends the annotation at it (measures `s316_shapes`, `s316_keys`).
///
pub const OWN_NULL_KEY: &str = "annotation without /AP: a key that is null or refers to a missing object is an absent key (ISO 32000-2 7.3.9, 7.3.10)";

/// The `pdf.by_standard` note of a `FreeText` with `/CL` whose `/DA` holds `w`, `d` or `J`.
///
pub const OWN_FREETEXT_DA_LINE: &str = "FreeText without /AP: w, d and J of /DA do not style the callout: /DA formats the text, /BS the lines (ISO 32000-2 Table 177)";

/// The `pdf.gs_repair` note of a `Line` with `/LE` and a negative border width (measure
/// `s316_more`, `ln_neg`).
pub const OWN_LINE_NEGATIVE: &str = "Line without /AP: a negative border width: only the line ending fills drawn, at its absolute value";

/// The `pdf.content` note of an own appearance whose `/CA` or `/ca` is out of [0, 1], or is no
/// number on a kind whose keys gs does not read (measure `s358_own`): each such key is read as
/// absent.
pub const OWN_ALPHA_BROKEN: &str = "annotation without /AP: a /CA or /ca that is not a number from 0 to 1 is read as absent (ISO 32000-2 Table 166)";

/// The `pdf.by_standard` note of an own appearance under `/CA` or `/ca` where gs draws a part of it
/// under another opacity: it reads neither, or one value for all (measures `s316_shapes`, `op_*`,
/// `s316_more`, `plca`, `s358_own`).
pub const OWN_OPACITY: &str = "annotation without /AP: drawn under /CA (strokes) and /ca (all else, /CA without it) (ISO 32000-2 Table 166)";

/// The `pdf.by_standard` note of `/ca` null, or a valid `/ca` beside a null `/CA`, on a drawing
/// with a fill under the opacity (measures `s308_loop`, `s308_kinds`): gs draws nothing at the
/// first and draws opaque at the second.
pub const OWN_NULL_ALPHA: &str =
    "annotation without /AP: a null /CA or /ca is an absent key (ISO 32000-2 7.3.7)";

/// The `pdf.by_standard` note of a `FreeText` `/RD` whose top and bottom differ: ISO 32000-2
/// Table 177 orders it left, top, right, bottom; gs 10.08 reads left, bottom, right, top.
///
pub const OWN_FREETEXT_RD_ORDER: &str =
    "/RD read as [left top right bottom] (ISO 32000-2 Table 177)";

/// The `pdf.by_standard` note of a `Square` or `Circle` `/RD` whose top and bottom differ: ISO
/// 32000-2 Table 180 orders it left, top, right, bottom; gs 10.08 reads left, bottom, right,
/// top.
pub const OWN_RD_ORDER: &str = "/RD read as [left top right bottom] (ISO 32000-2 Table 180)";

/// The drawn `pdf.gs_repair` note of a `FreeText` whose `/DA` holds a token that is no content
/// operator (gs reports it and draws the rest).
///
pub const OWN_FREETEXT_DA: &str = "FreeText /DA: unknown operator, skipped";

/// The drawn `pdf.gs_repair` notes of a `/DA` font not found (gs reports it, draws the appearance
/// and does not stop under `-dPDFSTOPONERROR`).
///
pub const OWN_FREETEXT_FONT: &str = "FreeText without /AP: font of /DA not found, drawn";
pub const OWN_WIDGET_FONT: &str = "Widget without /AP: font of /DA not found, drawn";

/// The arm of the `Circle` ellipse (0.55228475 − 0.00045).
const CIRCLE_ARM: f64 = 0.551_834_75;
/// The arm of the `Circle` line ending.
const ENDING_ARM: f64 = 0.552_284_7;
/// The teeth of every `Squiggly` quadrilateral of one annotation together: more is not drawn here,
/// so that a tiny height cannot make the text grow without bound.
const MAX_TEETH: f64 = 1_000_000.0;

/// One piece of an own appearance: a content text that starts with `q` and ends with `Q`, and
/// the opacity set on the initial graphics state for fill and stroke alike, for a group that of the
/// group.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnPiece {
    /// Empty for [`OwnKind::Text`] and [`OwnKind::Field`].
    pub text: String,
    pub opacity: Option<f64>,
    pub kind: OwnKind,
}

/// How the run executes a piece.
#[derive(Clone, Debug, PartialEq)]
pub enum OwnKind {
    /// The content text as it is.
    Plain,
    /// The content text as it is, its strokes at first in the colour of a named space of the `/DA`
    /// of a `FreeText`.
    Stroked(OwnSpace),
    /// The content text inside a transparency group, non-isolated, non-knockout, of the opacity of
    /// the piece, `bbox` `[l b r t]` holding its contour, the blend mode Multiply in its initial state;
    /// composited with Normal, or with Multiply where `multiply` (P2 E10, `Highlight`).
    Group { bbox: [f64; 4], multiply: bool },
    /// A text piece laid out by the run (P2 E2).
    Text(Box<OwnText>),
    /// The text of a `Widget` field `/V` (P2 E7) whose `/DA`, `/Q` or `/Ff` the run completes from
    /// `/AcroForm` before [`OwnField::text`] makes the text piece.
    Field(Box<OwnField>),
}

/// The font of a text piece (P2 E2).
#[derive(Clone, Debug, PartialEq)]
pub enum OwnTextFont {
    /// The `/DA` `Tf` resource name, looked up from the `Widget` (`widget`) or the `FreeText`.
    Da { name: Vec<u8>, widget: bool },
    /// A font by name, drawn as the non-embedded simple font of that name: `Helvetica` or
    /// `Times-Bold`.
    Named(&'static str),
}

/// Where the run places the lines of a text piece.
#[derive(Clone, Debug, PartialEq)]
pub enum OwnLayout {
    /// One line of a widget in the field `[x0 y0 x1 y1]`: x = x0 + 2, or centred when `centred`
    /// (`/Q 1`); y = y0 + (height − h)/2 + (h + 6)/10.
    Line { field: [f64; 4], centred: bool },
    /// One line of a widget `/Q 2` in the field `[x0 y0 x1 y1]` (ISO 32000-2 Table 228,
    /// right-justified): x = x1 − 2 − the advance, the mirror of `/Q 0`; y as
    /// [`OwnLayout::Line`].
    Right { field: [f64; 4] },
    /// The characters of a comb field of `cells` cells, its `/MaxLen`, in the field `[x0 y0 x1 y1]`,
    /// the whole `/Rect`. ISO 32000-2 Table 231 says "equally spaced positions, or combs, as the value
    /// of MaxLen" and no more; the rest is our reading. A cell is w = (x1 - x0) / `cells` wide. The
    /// character i of n stands in the middle of the cell first + i: x = x0 + (first + i) * w + (w - a)
    /// / 2, a its own advance with `Tz`, without `Tc` and `Tw`, which mean nothing between cells. By
    /// `q` (Table 228) first is 0 at 0, (`cells` - n) / 2 rounded down at 1, `cells` - n at 2. y as
    /// [`OwnLayout::Line`]. A space takes a cell; a character that no font has leaves its cell empty;
    /// one without a picture takes none. No lines are drawn between the cells. A text of more
    /// characters than cells is no comb: the caller, which alone knows n, lays it out as
    /// [`OwnLayout::line`].
    Comb { field: [f64; 4], cells: i64, q: i64 },
    /// `/Contents` in the field `[x0 y0 x1 y1]`: the first baseline y1 − h at x0, the line step
    /// h, wrapped by bytes, CR or LF a new line.
    Formatted { field: [f64; 4] },
    /// The `Popup` title: x = `x0` + (`width` − advance)/2, baseline `y`.
    Title { x0: f64, width: f64, y: f64 },
    /// One `Stamp` caption line: x = 95 − W/2, baseline `y`; shown in gray 0.75 at
    /// (x + 1, y − 1), then in the colour at (x, y), each its own text object.
    Caption { y: f64 },
}

impl OwnLayout {
    /// The line of a widget in `field` by its `/Q`.
    pub fn line(field: [f64; 4], q: i64) -> OwnLayout {
        if q == 2 {
            OwnLayout::Right { field }
        } else {
            OwnLayout::Line {
                field,
                centred: q == 1,
            }
        }
    }
}

/// A colour of a `/DA` in a space of `/ColorSpace` resources: the caller looks the name up where
/// it looks up the font of the `/DA`. A name not found, a space of the family `/Pattern` without a
/// pattern and a wrong number of components are *not drawn here*.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnSpace {
    pub name: Vec<u8>,
    /// The operands of the last `sc` or `scn`; `None`: the initial colour of the space (ISO
    /// 32000-2 Table 73, `cs`).
    pub components: Option<Vec<f64>>,
    /// The name of the pattern, the last operand of that `scn` (ISO 32000-2 Table 73); the space
    /// is then `Pattern`, or one of that family.
    pub pattern: Option<Vec<u8>>,
}

/// A text piece: what the model knows without fonts.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnText {
    pub font: OwnTextFont,
    pub size: f64,
    /// 1, 3 or 4 numbers: `g`, `rg` or `k`; `None`: the initial black, or that of `space`.
    pub color: Option<Vec<f64>>,
    /// The colour of a named space of `/DA`, in place of `color`.
    pub space: Option<OwnSpace>,
    /// The kept state operators with their operand (`Tz`, `Tc`, `Tw` of a widget `/DA`), in order.
    pub state: Vec<(f64, &'static str)>,
    /// Content operators before the colour (`cm` of a `FreeText` `/Rotate` or a `Stamp`).
    pub prefix: String,
    pub layout: OwnLayout,
    pub bytes: Vec<u8>,
    /// `size` is the engine's, for a size of zero in `/DA` with which gs shows no text (ISO 32000-2
    /// 12.7.4.3): the caller notes it.
    pub auto_size: bool,
    /// The `/DA` of a `Widget` is that of [`OWN_DA_LAST_GRAY`]: the caller notes it; of a `FreeText`
    /// the note is beside the drawing.
    pub last_gray: bool,
    /// The `/DA` of a `Widget` is that of [`OWN_DA_SHORT`]: the caller ends the drawing with that
    /// stop; of a `FreeText` the answer is [`OwnAppearance::Halted`].
    pub short_color: bool,
}

/// The drawn `pdf.gs_repair` note of a `/DA` with `sc` or `scn` of two or more operands in the
/// initial DeviceGray (ISO 32000-2 Table 73: one), of which gs reads the last (measure `s381_sc`).
///
pub const OWN_DA_LAST_GRAY: &str = "annotation without /AP: sc or scn of /DA has more than one operand in DeviceGray (ISO 32000-2 Table 73), read as the gray of the last";

/// The drawn-then-stop `pdf.gs_repair` note of a `/DA` with `sc` or `scn` of too few operands for a
/// device space set before it (ISO 32000-2 Table 73): gs leaves the colour before it and stops under
/// `-dPDFSTOPONERROR` (measure `s381_sc`).
pub const OWN_DA_SHORT: &str = "annotation without /AP: sc or scn of /DA has too few operands for its colour space (ISO 32000-2 Table 73); drawn in the colour before it";

/// The `/DA` font the drawing names, looked up by the caller as a widget's `/DA` font is; not
/// found, the drawn `pdf.gs_repair` note `missing` replaces the drawing's note.
///
#[derive(Clone, Debug, PartialEq)]
pub struct OwnFont {
    /// The font of the annotation's own `/DA` (`FreeText`); `None`: the field `/DA` of a `Widget`
    /// `/Tx` or `/Ch`, its own, else `/AcroForm`'s, whose font the caller also takes; a field
    /// `/DA` without a font is *not drawn here*.
    pub name: Option<Vec<u8>>,
    pub missing: &'static str,
}

/// A drawn own appearance.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnDrawing {
    /// Run in order; the graphics state does not pass from one to the next. Empty only for a
    /// `FreeText` (D2 (d)).
    pub pieces: Vec<OwnPiece>,
    /// At most one note at the annotation.
    pub note: Option<BorderNote>,
    pub font: Option<OwnFont>,
}

/// The answer of [`Annotation::own_appearance`].
#[derive(Clone, Debug, PartialEq)]
pub enum OwnAppearance {
    Drawn(OwnDrawing),
    /// Nothing to draw, with an optional note (a `Link`, by [`Annotation::link_view`]).
    Empty(Option<BorderNote>),
    /// Nothing drawn, the `pdf.gs_repair` note of the text ([`super::LINK_NO_STYLE`] or
    /// [`super::LINK_RD_FORM`]), a stop under `-dPDFSTOPONERROR`, as [`LinkView::Stop`].
    Stop(&'static str),
    /// Not drawn here: the caller answers as for an annotation with no own appearance.
    Other,
    /// The pieces drawn (none at all for some), then the `pdf.gs_repair` note of the text, a stop
    /// under `-dPDFSTOPONERROR`, else drawn (E8 and E11). Under a switched-off `/OC` it is not
    /// drawn and gives no note, as [`OwnAppearance::Stop`].
    Halted(OwnDrawing, &'static str),
}

impl Annotation {
    /// The own appearance gs draws for this annotation without `/AP`. A `Link` is answered by
    /// [`Annotation::link_view`], and where it answers [`LinkView::Other`] by the shapes of D4.
    /// The other subtypes of D2 are drawn in the shapes measured equal to their twins; every other
    /// shape, a subtype outside D2, or an annotation with `/IT` outside a `FreeText` callout and a
    /// `Line` or `/Path` outside a `Polygon`, a `PolyLine`, an `Ink` and a `Square`, is
    /// [`OwnAppearance::Other`]. `NoRotate` on a rotated page and `/BM` are not read here: the
    /// render turns and blends the pieces. A key of a wrong type gs stops on is
    /// [`OwnAppearance::Halted`] with a text of [`OWN_STOP`].
    ///
    ///
    pub fn own_appearance(&self, reads: &mut dyn Resolve) -> Result<OwnAppearance, Error> {
        self.own_appearance_read(reads, false)
    }

    /// [`Annotation::own_appearance`] in the standard reading (`gs` false) or the gs reading
    /// (`gs` true; the render's gs mode): a `Link` without `/AP` with `/BS /S` of `/B`, `/I`, `/U`
    /// or `/Border` corner radii is drawn by its style: `/U` one line along the bottom of `/Rect`
    /// and the radii the rounded frame in the standard reading, the solid frame in the gs reading;
    /// `/B` and `/I` the solid frame in both (`Annotation::link_styled`).
    ///
    pub fn own_appearance_read(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
    ) -> Result<OwnAppearance, Error> {
        Ok(self.own_appearance_noted(reads, gs)?.0)
    }

    /// [`Annotation::own_appearance_read`] with the note given beside the drawing's own:
    /// [`OWN_NULL_ALPHA`]. [`Annotation::own_appearance_notes`] gives all.
    pub fn own_appearance_noted(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
    ) -> Result<(OwnAppearance, Option<BorderNote>), Error> {
        let (own, notes) = self.own_appearance_notes(reads, gs)?;
        let note = notes.into_iter().find(|note| note.text == OWN_NULL_ALPHA);
        Ok((own, note))
    }

    /// [`Annotation::own_appearance_read`] with every note given beside the drawing's own, one per
    /// clause: [`OWN_NULL_ALPHA`], [`OWN_NULL_KEY`], [`OWN_OPACITY`],
    /// [`OWN_FREETEXT_DA_LINE`] and those of [`OWN_LOOP_DRAWN`].
    pub fn own_appearance_notes(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
    ) -> Result<(OwnAppearance, Vec<BorderNote>), Error> {
        self.own_appearance_field(reads, gs, None)
    }

    /// [`Annotation::own_appearance_notes`] of a `Widget` whose field has the value `value` on its
    /// `/Parent` chain, or its own beside an inherited `/FT` `/Tx` or `/Ch` (ISO 32000-2 Table
    /// 226): drawn as an own `/V` of a widget with its own `/FT`.
    pub fn own_appearance_field(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
        value: Option<&[u8]>,
    ) -> Result<(OwnAppearance, Vec<BorderNote>), Error> {
        let marks = Marks::default();
        let reader = Reader {
            value: &self.value,
            rect: self
                .rect
                .map(|rect| [rect.left, rect.bottom, rect.right, rect.top])
                .unwrap_or_default(),
            subtype: self.subtype.as_bytes(),
            field: value,
            marks: &marks,
        };
        let own = self.own_built(reads, gs, &reader)?;
        // `Highlight` draws as without the keys, silently, as gs (measure `s308_kinds`).
        let own = match own {
            own if self.subtype.as_bytes() == b"Highlight" => own,
            OwnAppearance::Drawn(drawing) => match reader.looped(reads)? {
                Some(key) => reader.past_loop(drawing, key),
                None => OwnAppearance::Drawn(drawing),
            },
            // A loop beside a key that ends the drawing is not measured.
            OwnAppearance::Halted(..) if reader.looped(reads)?.is_some() => OwnAppearance::Other,
            own => own,
        };
        // gs draws the annotation as without the key, then its error.
        let stops = marks.alpha_type.get() && reader.alpha_stops();
        let own = match own {
            OwnAppearance::Drawn(drawing) if stops => {
                OwnAppearance::Halted(drawing, OWN_STOP.get(12).copied().unwrap_or_default())
            }
            own => own,
        };
        let own = match own {
            OwnAppearance::Drawn(drawing) if marks.short_color.get() => {
                OwnAppearance::Halted(drawing, OWN_DA_SHORT)
            }
            // Beside another stop it is not measured.
            OwnAppearance::Halted(..) if marks.short_color.get() => OwnAppearance::Other,
            own => own,
        };
        let mut notes = Vec::new();
        if matches!(own, OwnAppearance::Drawn(_) | OwnAppearance::Halted(..)) {
            let mut by_standard = |on: bool, text| {
                if on {
                    notes.push(BorderNote {
                        code: "pdf.by_standard",
                        text,
                    });
                }
            };
            by_standard(
                marks.fills.get() && reader.null_alpha(reads)?,
                OWN_NULL_ALPHA,
            );
            by_standard(marks.null.get(), OWN_NULL_KEY);
            let faded = match &own {
                OwnAppearance::Drawn(drawing) | OwnAppearance::Halted(drawing, _) => {
                    drawing.pieces.iter().any(|piece| piece.opacity.is_some())
                }
                _ => false,
            };
            // Without a fill under the opacity gs draws all of it opaque.
            by_standard(
                marks.differs.get() || (faded && !marks.fills.get()),
                OWN_OPACITY,
            );
            by_standard(marks.da_line.get(), OWN_FREETEXT_DA_LINE);
            if marks.alpha_range.get() || (marks.alpha_type.get() && !stops) {
                notes.push(BorderNote {
                    code: "pdf.content",
                    text: OWN_ALPHA_BROKEN,
                });
            }
            notes.extend(marks.repair.get().map(|text| BorderNote {
                code: "pdf.gs_repair",
                text,
            }));
            if marks.last_gray.get() {
                notes.push(BorderNote {
                    code: "pdf.gs_repair",
                    text: OWN_DA_LAST_GRAY,
                });
            }
            if marks.border.get() {
                notes.push(BorderNote {
                    code: "pdf.gs_repair",
                    text: OWN_LOOP_DRAWN[3],
                });
            }
        }
        Ok((own, notes))
    }

    /// The opacity of the strokes of an own appearance (ISO 32000-2 Table 166), for a run that
    /// draws the border of a `Link` alone ([`Annotation::link_view`]); a broken value as none.
    pub fn stroke_opacity(&self, reads: &mut dyn Resolve) -> Result<Option<f64>, Error> {
        let marks = Marks::default();
        let reader = Reader {
            value: &self.value,
            rect: [0.0; 4],
            subtype: self.subtype.as_bytes(),
            field: None,
            marks: &marks,
        };
        Ok(reader.opacities(reads)?.stroke)
    }

    /// The answer of the builders for `reader`, this annotation's, `/CA` and `/ca` that loop read
    /// as absent.
    fn own_built(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
        reader: &Reader<'_>,
    ) -> Result<OwnAppearance, Error> {
        let subtype = self.subtype.as_bytes();
        if subtype == b"Link" {
            let styles = if gs { Styles::Gs } else { Styles::Standard };
            let (view, stop, shape) = self.link_styled(reads, true, styles)?;
            return Ok(match view {
                LinkView::Empty(note) => OwnAppearance::Empty(note),
                LinkView::Border(border, note) => OwnAppearance::Drawn(OwnDrawing {
                    pieces: vec![OwnPiece {
                        text: shape.content(&border),
                        opacity: reader.opacities(reads)?.stroke,
                        kind: OwnKind::Plain,
                    }],
                    note,
                    font: None,
                }),
                LinkView::Stop => OwnAppearance::Stop(stop),
                LinkView::Other => OwnAppearance::Other,
            });
        }
        let Some(rect) = self.rect else {
            return Ok(OwnAppearance::Other);
        };
        // `/IT` is read only on a `FreeText` with `/CL` (P2 E5); a `Line` draws as without it
        // (gs draws `/IT /LineArrow` and `/LineDimension` as the `Line` without `/IT`, measure
        // `m5_other2`, `ln_it`, `ln_it_dim`; Table 178 names an intent, not a look).
        //
        let it_read = subtype == b"FreeText" && reader.has(reads, b"CL")?;
        let it = !it_read && matches!(reader.key(reads, b"IT")?, Key::Found(_));
        // `/BE` is not read (`be_*`), nor `/Path` on a `Polygon` (`path_pg_v`; without `/Vertices`,
        // D7); a `PolyLine` and an `Ink` read it (D6, D8). A `Square` draws as without it (not a
        // `Square` key, ISO 32000-2 Table 180; gs draws it so, measure `m5_other2`, `sq_path`).
        // `NoRotate` on a turned page and `/BM` are the render's: it turns and blends the pieces
        // (§12.5.3, Table 166).
        if (!matches!(subtype, b"Polygon" | b"PolyLine" | b"Ink" | b"Square")
            && reader.has(reads, b"Path")?)
            || (it && subtype != b"Line")
        {
            return Ok(OwnAppearance::Other);
        }
        let drawing = match subtype {
            b"Square" | b"Circle" => reader.shape(reads, subtype == b"Circle")?,
            b"Polygon" => reader.polygon(reads)?,
            b"PolyLine" | b"Line" => reader.line(reads, subtype == b"Line")?,
            b"Ink" => reader.ink(reads)?,
            b"Underline" | b"StrikeOut" | b"Squiggly" => reader.markup(reads, subtype)?,
            b"Text" => reader.text(reads)?,
            b"Widget" => reader.widget(reads)?,
            b"FreeText" => reader.free_text(reads)?,
            b"Highlight" => reader.highlight(reads)?,
            b"Popup" => reader.popup(reads)?,
            b"Stamp" => reader.stamp(reads)?,
            _ => None,
        };
        // A key that loops; two of them, or one beside another stop, are not measured.
        //
        if let Some(key) = reader.marks.looped.get() {
            // A looping border key passed by is a loop too.
            let another = reader.marks.unmeasured.get() || reader.marks.repair.get().is_some();
            let past = if another || reader.marks.halt.get().is_some() {
                None
            } else {
                past_loop_of(subtype, key)
            };
            let pieces = |pieces| OwnDrawing {
                pieces,
                note: None,
                font: None,
            };
            match (past, &drawing) {
                (Some(Past::Nothing(text)), _) => {
                    return Ok(OwnAppearance::Halted(pieces(Vec::new()), text));
                }
                (Some(Past::Part(text)), Some(drawing)) => {
                    return Ok(OwnAppearance::Halted(pieces(drawing.pieces.clone()), text));
                }
                (Some(Past::Drawn(text)), Some(_)) => reader.marks.repair.set(Some(text)),
                _ => return Ok(OwnAppearance::Other),
            }
        }
        let Some(mut drawing) = drawing else {
            return Ok(OwnAppearance::Other);
        };
        if let Some(text) = reader.marks.halt.get() {
            return Ok(OwnAppearance::Halted(drawing, text));
        }
        if reader.marks.empty.get() {
            return Ok(OwnAppearance::Empty(drawing.note));
        }
        if drawing.pieces.is_empty() && subtype != b"FreeText" {
            return Ok(OwnAppearance::Other);
        }
        // Table 166 does not require `/AP` for a `/Rect` of zero width and height.
        let zero = rect.left == rect.right && rect.bottom == rect.top;
        if drawing.note.is_none() && !zero && subtype != b"Popup" {
            drawing.note = Some(BorderNote {
                code: "pdf.gs_reading",
                text: match subtype {
                    b"Square" => OWN_SQUARE,
                    b"Circle" => OWN_CIRCLE,
                    b"Polygon" => OWN_POLYGON,
                    b"PolyLine" => OWN_POLYLINE,
                    b"Line" => OWN_LINE,
                    b"Ink" => OWN_INK,
                    b"Underline" => OWN_UNDERLINE,
                    b"StrikeOut" => OWN_STRIKEOUT,
                    b"Squiggly" => OWN_SQUIGGLY,
                    b"Text" => OWN_TEXT,
                    b"Widget" => OWN_WIDGET,
                    b"Highlight" => OWN_HIGHLIGHT,
                    _ => OWN_FREETEXT,
                },
            });
        }
        Ok(OwnAppearance::Drawn(drawing))
    }
}

/// The inner rectangle `[l b r t]` and the note of its `/RD`.
type Inner = ([f64; 4], Option<BorderNote>);

/// A colour key read.
enum Paint {
    /// Absent or `[]`: that part is not drawn.
    Not,
    /// 1, 3 or 4 numbers.
    Set(Vec<f64>),
    /// 2 or 5 and more numbers, a value that is not an array, an array with an item that is not
    /// a number (P2 E11), a chain that loops.
    Wrong,
}

/// The reading of one annotation dictionary.
struct Reader<'v> {
    value: &'v Value,
    /// The normalised `/Rect` `[l b r t]`.
    rect: [f64; 4],
    /// The subtype.
    subtype: &'v [u8],
    /// The value of [`Annotation::own_appearance_field`].
    field: Option<&'v [u8]>,
    marks: &'v Marks,
}

/// The opacities of [`Reader::opacities`], `None` for 1.
#[derive(Clone, Copy, Default)]
struct Opacities {
    stroke: Option<f64>,
    fill: Option<f64>,
    /// The one value gs reads, `/CA`, else `/ca`, for the parts it does not draw
    /// opaque.
    gs: Option<f64>,
}

impl Opacities {
    /// Whether fills and strokes have different opacities.
    fn split(self) -> bool {
        self.stroke != self.fill
    }

    //
    fn faded(self) -> bool {
        self.stroke.is_some() || self.fill.is_some()
    }
}

/// What the readers of one annotation note beside the drawing they give.
#[derive(Default)]
struct Marks {
    /// Set by a reader whose drawing ends in a stop (P2 E1): [`OwnAppearance::Halted`].
    halt: Cell<Option<&'static str>>,
    /// Set by a reader with nothing to draw (P2 E9, E10): [`OwnAppearance::Empty`].
    empty: Cell<bool>,
    /// Set by a reader whose drawing has a fill under the opacity of `/CA`, `/ca`.
    ///
    fills: Cell<bool>,
    /// A key read is null or refers to a missing object, and gs ends the annotation at it:
    /// [`OWN_NULL_KEY`].
    null: Cell<bool>,
    /// The key read whose reference chain loops.
    looped: Cell<Option<&'static [u8]>>,
    /// A loop outside the table of [`past_loop_of`]: a second one, or a place not measured.
    unmeasured: Cell<bool>,
    /// A drawing with [`Marks::fills`] has a part whose opacity is not that of gs:
    /// [`OWN_OPACITY`].
    differs: Cell<bool>,
    /// A `/CA` or `/ca` out of [0, 1]: [`OWN_ALPHA_BROKEN`].
    alpha_range: Cell<bool>,
    /// A `/CA` or `/ca` that is no number: the last of [`OWN_STOP`], or
    /// [`OWN_ALPHA_BROKEN`] where gs does not read the keys.
    alpha_type: Cell<bool>,
    /// [`OWN_FREETEXT_DA_LINE`].
    da_line: Cell<bool>,
    /// The `/DA` of a `FreeText` is that of [`OWN_DA_LAST_GRAY`].
    last_gray: Cell<bool>,
    /// The `/DA` of a `FreeText` is that of [`OWN_DA_SHORT`].
    short_color: Cell<bool>,
    /// The text of [`OWN_LOOP_DRAWN`] of the drawing.
    repair: Cell<Option<&'static str>>,
    /// A `/Border` beside the `/BS` read loops: the fourth of [`OWN_LOOP_DRAWN`].
    border: Cell<bool>,
}

/// The value of a key of an own appearance.
enum Key {
    /// No key, or one that is null or refers to a missing object (ISO 32000-2 7.3.9, 7.3.10).
    Absent,
    /// A reference chain that loops, kept in [`Marks::looped`].
    Loop,
    Found(Value),
}

/// What `/CA`, else `/ca`, says.
enum Alpha {
    /// Neither key, or a null for each: an absent key (ISO 32000-2 7.3.7, 7.3.10).
    Absent,
    /// The value; `past_null`: of `/ca`, beside a null `/CA`.
    Found { value: Value, past_null: bool },
    /// The key whose reference chain loops: `/ca` wherever it is read, else `/CA`. Beside a `/CA`
    /// that loops, gs uses no value of `/ca`, but a loop there ends the drawing as it does alone
    /// (measure `s308k_both`).
    Loop(&'static [u8]),
}

/// A content text under construction.
#[derive(Default)]
struct Text(String);

/// How often one own appearance writes its dash at most.
const DASHES: usize = 3;

impl Text {
    fn nums(&mut self, values: &[f64]) -> &mut Self {
        for value in values {
            let _ = write!(self.0, "{value} ");
        }
        self
    }

    fn op(&mut self, op: &str) -> &mut Self {
        self.0.push_str(op);
        self.0.push(' ');
        self
    }

    /// The colour operator: `G`, `RG`, `K` for the stroke, else `g`, `rg`, `k`.
    fn color(&mut self, color: &[f64], stroke: bool) -> &mut Self {
        self.nums(color);
        self.op(match (color.len(), stroke) {
            (1, true) => "G",
            (3, true) => "RG",
            (_, true) => "K",
            (1, false) => "g",
            (3, false) => "rg",
            (_, false) => "k",
        })
    }

    /// `[d] 0 d` for a dash that is not solid.
    fn dash(&mut self, dash: &[f64]) -> &mut Self {
        if !dash.is_empty() {
            self.0.push('[');
            for (index, item) in dash.iter().enumerate() {
                let _ = write!(self.0, "{}{item}", if index == 0 { "" } else { " " });
            }
            self.0.push_str("] 0 d ");
        }
        self
    }

    /// The polyline through `points`: `m`, then `l`.
    fn path(&mut self, points: &[f64]) -> &mut Self {
        for (index, point) in points.as_chunks::<2>().0.iter().enumerate() {
            self.nums(point).op(if index == 0 { "m" } else { "l" });
        }
        self
    }

    /// From (cx − a, cy) four curves through (cx, cy + b), (cx + a, cy), (cx, cy − b), (cx −
    /// a, cy), arms k·a and k·b, not closed.
    fn ellipse(&mut self, cx: f64, cy: f64, a: f64, b: f64, k: f64) -> &mut Self {
        let (ka, kb) = (k * a, k * b);
        self.nums(&[cx - a, cy]).op("m");
        self.nums(&[cx - a, cy + kb, cx - ka, cy + b, cx, cy + b])
            .op("c");
        self.nums(&[cx + ka, cy + b, cx + a, cy + kb, cx + a, cy])
            .op("c");
        self.nums(&[cx + a, cy - kb, cx + ka, cy - b, cx, cy - b])
            .op("c");
        self.nums(&[cx - ka, cy - b, cx - a, cy - kb, cx - a, cy])
            .op("c")
    }

    /// `1 0 0 1 x y cm cos sin −sin cos 0 0 cm`.
    fn at(&mut self, x: f64, y: f64, degrees: f64) -> &mut Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        self.nums(&[1.0, 0.0, 0.0, 1.0, x, y]).op("cm");
        self.nums(&[cos, sin, -sin, cos, 0.0, 0.0]).op("cm")
    }

    /// The piece `q <text> Q`; `None` when nothing was written.
    fn piece(self, opacity: Option<f64>) -> Option<OwnPiece> {
        (!self.0.is_empty()).then(|| OwnPiece {
            text: format!("q {}Q", self.0),
            opacity,
            kind: OwnKind::Plain,
        })
    }
}

/// The polyline of a `PolyLine` written as one more subpath before every paint of its endings (P2
/// E12; `s1171_p2_twins`, `pl_le*`): its page points and the matrix from the ending's space to the
/// page.
///
///
#[derive(Clone, Copy)]
struct Extra<'p> {
    points: &'p [f64],
    m: [f64; 6],
}

impl Extra<'_> {
    /// The ending's space after `cm` of `x`.
    fn then(self, x: [f64; 6]) -> Self {
        let [a, b, c, d, e, f] = x;
        let [ma, mb, mc, md, me, mf] = self.m;
        Extra {
            m: [
                a * ma + b * mc,
                a * mb + b * md,
                c * ma + d * mc,
                c * mb + d * md,
                e * ma + f * mc + me,
                e * mb + f * md + mf,
            ],
            ..self
        }
    }

    /// The points in the ending's space, `m` and `l`.
    fn write(&self, text: &mut Text) {
        text.path(&self.local());
    }

    fn local(&self) -> Vec<f64> {
        let [a, b, c, d, e, f] = self.m;
        let det = a * d - b * c;
        self.points
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[x, y]| {
                let (x, y) = (x - e, y - f);
                [(d * x - c * y) / det, (-b * x + a * y) / det]
            })
            .collect()
    }
}

/// The `/Path` items written: the first `m`, an item of 2 numbers `l`, of 6 `c`.
fn path_of(text: &mut Text, items: &[Vec<f64>]) {
    for (index, item) in items.iter().enumerate() {
        text.nums(item).op(match (index, item.len()) {
            (0, _) => "m",
            (_, 2) => "l",
            _ => "c",
        });
    }
}

/// The bytes [`Text::nums`] writes for `values`, counted before a list of any length is written
/// ([`Resolve::hold`]): a number of a few bytes may have 300 digits.
fn written(values: &[f64]) -> usize {
    struct Count(usize);
    impl std::fmt::Write for Count {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            self.0 += text.len();
            Ok(())
        }
    }
    let mut count = Count(0);
    for value in values {
        let _ = write!(count, "{value} ");
    }
    count.0
}

/// A quadrilateral of `Underline`, `StrikeOut`, `Squiggly`: V₀, the point of least y, the left
/// of a tie, and from it the sides to the next two around.
fn sides(q: [[f64; 2]; 4]) -> ([f64; 2], [f64; 2], [f64; 2]) {
    let first = q
        .iter()
        .enumerate()
        .fold((0, q[0]), |(best, at), (index, point)| {
            if point[1] < at[1] || (point[1] == at[1] && point[0] < at[0]) {
                (index, *point)
            } else {
                (best, at)
            }
        })
        .0;
    let mut around = q;
    around.rotate_left(first);
    let [v0, mut v1, v2, v3] = around;
    if v3[1] < v1[1] {
        v1 = v3;
    }
    (
        v0,
        [v1[0] - v0[0], v1[1] - v0[1]],
        [v2[0] - v0[0], v2[1] - v0[1]],
    )
}

/// The teeth of a `Squiggly` quadrilateral of the sides `p1` and `p2`.
fn teeth_of(p1: f64, p2: f64) -> f64 {
    (4.0 * p1 / p2 + 1.0).floor() + 1.0
}

/// The rotation by `degrees` as a matrix.
fn rotation(degrees: f64) -> [f64; 6] {
    let (sin, cos) = libm::sincos(degrees.to_radians());
    [cos, sin, -sin, cos, 0.0, 0.0]
}

/// The `/IC` fill of a line ending.
#[derive(Clone, Copy)]
enum Fill<'c> {
    No,
    Set(&'c [f64]),
    /// Of a wrong form (P2 E11, A64): an ending that fills first is not drawn, `ClosedArrow`
    /// keeps its stroke.
    Wrong,
}

/// The parts of a line ending written (a `Line` ending fill under `/CA` is a piece of its own).
///
#[derive(Clone, Copy, PartialEq)]
enum Part {
    All,
    Stroke,
    Fill,
}

fn ending(text: &mut Text, name: &[u8], w: f64, fill: Fill<'_>, extra: Option<Extra<'_>>) {
    ending_part(text, name, w, fill, extra, Part::All);
}

/// Whether a line ending of the name `name` fills with `/IC` (ISO 32000-2 Table 179).
fn ending_fills(name: &[u8]) -> bool {
    matches!(
        name,
        b"Circle" | b"Square" | b"Diamond" | b"ClosedArrow" | b"RClosedArrow"
    )
}

/// An ending as pieces of one opacity each, every one after the content of `at`: the state and
/// the matrix of the ending.
fn ending_split(
    pieces: &mut Vec<OwnPiece>,
    at: &Text,
    name: &[u8],
    w: f64,
    fill: Fill<'_>,
    extra: Option<Extra<'_>>,
    opacities: Opacities,
) {
    let order = if matches!(name, b"ClosedArrow" | b"RClosedArrow") {
        [Part::Stroke, Part::Fill]
    } else {
        [Part::Fill, Part::Stroke]
    };
    for part in order {
        let mut piece = Text(at.0.clone());
        ending_part(&mut piece, name, w, fill, extra, part);
        if piece.0.len() > at.0.len() {
            pieces.extend(piece.piece(if part == Part::Fill {
                opacities.fill
            } else {
                opacities.stroke
            }));
        }
    }
}

fn ending_part(
    text: &mut Text,
    name: &[u8],
    w: f64,
    fill: Fill<'_>,
    extra: Option<Extra<'_>>,
    part: Part,
) {
    if matches!(fill, Fill::Wrong) && matches!(name, b"Square" | b"Diamond" | b"Circle") {
        return;
    }
    let stroke = part != Part::Fill;
    let fill = if part == Part::Stroke { Fill::No } else { fill };
    let sub = |text: &mut Text, extra: Option<Extra<'_>>| {
        if let Some(extra) = extra {
            extra.write(text);
        }
    };
    match name {
        b"OpenArrow" if stroke => {
            sub(text, extra);
            text.path(&[-6.0 * w, -4.0 * w, -w / 1.2, 0.0, -6.0 * w, 4.0 * w])
                .op("S");
        }
        b"ClosedArrow" => {
            if stroke {
                sub(text, extra);
                text.path(&[-6.0 * w, -4.0 * w, -w / 1.2, 0.0, -6.0 * w, 4.0 * w])
                    .op("h S");
            }
            if let Fill::Set(fill) = fill {
                let shift = [1.0, 0.0, 0.0, 1.0, -1.3 * w, 0.0];
                text.nums(&shift).op("cm");
                text.color(fill, false);
                sub(text, extra.map(|extra| extra.then(shift)));
                text.path(&[-4.2 * w, -2.95 * w, -w / 2.4, 0.0, -4.2 * w, 2.95 * w])
                    .op("h f");
            }
        }
        b"Square" => {
            if let Fill::Set(fill) = fill {
                text.color(fill, false);
                sub(text, extra);
                text.nums(&[-2.5 * w, -2.5 * w, 5.0 * w, 5.0 * w])
                    .op("re f");
            }
            if stroke {
                sub(text, extra);
                text.nums(&[-3.0 * w, -3.0 * w, 6.0 * w, 6.0 * w])
                    .op("re S");
            }
        }
        b"Diamond" => {
            let diamond = |text: &mut Text, r: f64| {
                text.path(&[0.0, -r, r, 0.0, 0.0, r, -r, 0.0]).op("h");
            };
            if let Fill::Set(fill) = fill {
                text.color(fill, false);
                sub(text, extra);
                diamond(text, 2.5 * w);
                text.op("f");
            }
            if stroke {
                sub(text, extra);
                diamond(text, 3.0 * w);
                text.op("S");
            }
        }
        b"Circle" => {
            if let Fill::Set(fill) = fill {
                text.color(fill, false);
                sub(text, extra);
                text.ellipse(0.0, 0.0, 2.5 * w, 2.5 * w, ENDING_ARM).op("f");
            }
            if stroke {
                sub(text, extra);
                text.ellipse(0.0, 0.0, 3.0 * w, 3.0 * w, ENDING_ARM).op("S");
            }
        }
        b"Butt" if stroke => {
            sub(text, extra);
            text.path(&[0.0, -3.0 * w, 0.0, 3.0 * w]).op("S");
        }
        b"Slash" if stroke => {
            text.at(0.0, 0.0, 330.0);
            sub(text, extra.map(|extra| extra.then(rotation(330.0))));
            text.path(&[0.0, -3.0 * w, 0.0, 3.0 * w]).op("S");
        }
        b"ROpenArrow" | b"RClosedArrow" => {
            text.at(0.0, 0.0, 180.0);
            ending_part(
                text,
                name.strip_prefix(b"R").unwrap_or_default(),
                w,
                fill,
                extra.map(|extra| extra.then(rotation(180.0))),
                part,
            );
        }
        // `None` and an unknown name: nothing.
        _ => {}
    }
}

/// The content operators of ISO 32000-2 Annex A, Table A.1.
const OPERATORS: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];

/// What a `/DA` string holds (P2 E4).
#[derive(Default)]
struct Da {
    /// A token that is no content operator (gs skips it with a message).
    unknown: bool,
    /// A content operator outside `Tf`, `g`, `rg`, `k`, `G`, `RG`, `K`, `Tc`, `Tw`, `Tz`, `TL`,
    /// `Ts`, `Tr`, more than one `Tf`, a `Tf` font operand that is not a name, or a fill colour
    /// operator with other operands than 1, 3 or 4 numbers (unmeasured: not drawn here), but for
    /// `last_gray` and `short_color`.
    other: bool,
    /// The operands of the last `g`, `rg` or `k`: the colour T of the border, the callout and
    /// the text.
    fill: Option<Vec<f64>>,
    /// The colour T where the last colour operators are a `cs` of a named space and its `sc` or
    /// `scn`; `fill` is `None` then.
    space: Option<OwnSpace>,
    font: Option<Vec<u8>>,
    /// [`OWN_DA_LAST_GRAY`].
    last_gray: bool,
    /// [`OWN_DA_SHORT`].
    short_color: bool,
    /// The size operand of `Tf`, and whether its token is exactly `0` (P2 E7).
    size: Option<(f64, bool)>,
    /// `Tz`, `Tc`, `Tw`, `TL`, `Ts`, `Tr` with one number each, in order (P2 E7).
    ///
    state: Vec<(f64, &'static str)>,
    /// A `Tf` whose font operand is a string (a `FreeText` reads it as no `Tf`,
    /// `ft_da_tfstr`).
    font_string: bool,
    /// A `Tc`, `Tw`, `Tz`, `TL`, `Ts` or `Tr` (P2 E4: with text not drawn here).
    text_state: bool,
    /// The operands of one `cm` of a `FreeText`.
    cm: Option<Vec<f64>>,
    /// A `Tz`, `Tc`, `Tw`, `TL`, `Ts`, `Tr` of other operands than one number (P2 E7).
    line_other: bool,
    /// A `w`, `d` or `J` among the operators read as absent.
    line_style: bool,
}

/// The `/DA` operators drawn (P2 E4); `G`, `RG`, `K` have no effect (A60), nor have `CS`, `SC` and
/// `SCN`, which set the same colour for strokes (ISO 32000-2 Table 73).
const DA_OPERATORS: [&[u8]; 19] = [
    b"Tf", b"g", b"rg", b"k", b"cs", b"sc", b"scn", b"G", b"RG", b"K", b"CS", b"SC", b"SCN", b"Tc",
    b"Tw", b"Tz", b"TL", b"Ts", b"Tr",
];

/// A PDF number token: an optional sign, digits with at most one point, at least one digit.
fn is_number(token: &[u8]) -> bool {
    let digits = token
        .strip_prefix(b"+")
        .or_else(|| token.strip_prefix(b"-"))
        .unwrap_or(token);
    digits.iter().any(u8::is_ascii_digit)
        && digits.iter().filter(|byte| **byte == b'.').count() <= 1
        && digits
            .iter()
            .all(|byte| byte.is_ascii_digit() || *byte == b'.')
}

/// The tokens of a `/DA` string split at white space; `None` for a dictionary, a comment, a
/// string with a delimiter or white space inside, or an array of other items than numbers in it
/// (not measured). With `cm`, one `cm` of six numbers is kept. The operators of `ignored` are read
/// as absent, with their operands (gs does not read them, `ft_da_w`, `ft_da_d`, `ft_da_cap`,
/// `ft_da_join`, `wd_da_w`, `ft_da_join_cl`); a `cs` of `/DeviceGray`, `/DeviceRGB`, `/DeviceCMYK`
/// sets the initial colour (ISO 32000-2 Table 73), then `sc` or `scn` of 1, 3, 4 numbers is read as
/// `g`, `rg`, `k` (`ft_da_cs`); a `cs` of another name is a space of the resources (measure
/// `s316_shapes`, `sh_cs_*`), `/Pattern` with the pattern of its `scn` alone (`s381_shapes`,
/// `pat_*`). Of two `Tf`, the last (`ft_da_2tf`, `wd_da_2tf`).
///
fn da_scan(bytes: &[u8], ignored: &[&[u8]], cm: bool) -> Option<Da> {
    let tokens: Vec<&[u8]> = bytes
        .split(|byte| matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' '))
        .filter(|token| !token.is_empty())
        .collect();
    let mut da = Da::default();
    // The components of the current device space, at first DeviceGray (ISO 32000-2 Table 51).
    let mut count = 1;
    let mut initial_space = true;
    let mut operands: Vec<&[u8]> = Vec::new();
    let mut array = false;
    for token in &tokens {
        // An array of numbers, `[3]` or `[3 1]`, one operand.
        if array || token.starts_with(b"[") {
            let inner = token.strip_prefix(b"[").unwrap_or(token);
            let (inner, end) = match inner.strip_suffix(b"]") {
                Some(inner) => (inner, true),
                None => (inner, false),
            };
            if !(inner.is_empty() || is_number(inner)) {
                return None;
            }
            array = !end;
            if end {
                operands.push(b"[]");
            }
            continue;
        }
        let quoted = token
            .strip_prefix(b"(")
            .and_then(|rest| rest.strip_suffix(b")"));
        let string = quoted.is_some();
        let inner = quoted.unwrap_or(token);
        if inner.iter().any(|byte| {
            matches!(
                byte,
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'%' | b'\\'
            )
        }) {
            return None;
        }
        if string || token.starts_with(b"/") || is_number(token) {
            operands.push(token);
            continue;
        }
        if !OPERATORS.contains(token) {
            da.unknown = true;
            operands.clear();
            continue;
        }
        if ignored.contains(token) {
            da.line_style |= matches!(*token, b"w" | b"d" | b"J");
            operands.clear();
            continue;
        }
        let matrix = cm && *token == b"cm";
        if !DA_OPERATORS.contains(token) && !matrix {
            da.other = true;
        }
        if operands
            .iter()
            .any(|operand| operand.starts_with(b"(") || *operand == b"[]")
            && *token != b"Tf"
        {
            da.other = true;
        }
        match *token {
            b"Tf" => {
                da.font = None;
                da.font_string = false;
                match operands
                    .len()
                    .checked_sub(2)
                    .and_then(|at| operands.get(at))
                {
                    Some(name) if name.starts_with(b"/") => {
                        da.font = name.get(1..).map(<[u8]>::to_vec);
                    }
                    Some(name) if name.starts_with(b"(") => da.font_string = true,
                    _ => da.other = true,
                }
                da.size = operands.last().and_then(|size| {
                    let value = std::str::from_utf8(size).ok()?.parse::<f64>().ok()?;
                    Some((value, *size == b"0"))
                });
            }
            b"cs" => {
                let initial: &[f64] = match operands.as_slice() {
                    [b"/DeviceGray"] => &[0.0],
                    [b"/DeviceRGB"] => &[0.0, 0.0, 0.0],
                    [b"/DeviceCMYK"] => &[0.0, 0.0, 0.0, 1.0],
                    [name] if name.starts_with(b"/") => &[],
                    _ => {
                        da.other = true;
                        &[]
                    }
                };
                count = initial.len();
                initial_space = false;
                da.fill = (count > 0).then(|| initial.to_vec());
                da.space = (count == 0).then(|| OwnSpace {
                    name: operands
                        .last()
                        .and_then(|name| name.get(1..))
                        .unwrap_or_default()
                        .to_vec(),
                    components: None,
                    pattern: None,
                });
            }
            b"cm" if matrix => {
                let values: Option<Vec<f64>> = operands
                    .iter()
                    .map(|operand| {
                        std::str::from_utf8(operand)
                            .ok()
                            .and_then(|text| text.parse::<f64>().ok())
                            .filter(|value| value.is_finite())
                    })
                    .collect();
                match values {
                    Some(values) if values.len() == 6 && da.cm.is_none() => da.cm = Some(values),
                    _ => da.other = true,
                }
            }
            b"sc" | b"scn" => {
                let pattern = (operands.last())
                    .filter(|_| *token == b"scn" && da.space.is_some())
                    .and_then(|name| name.strip_prefix(b"/"))
                    .map(<[u8]>::to_vec);
                if pattern.is_some() {
                    operands.pop();
                }
                let values: Option<Vec<f64>> = operands
                    .iter()
                    .map(|operand| {
                        std::str::from_utf8(operand)
                            .ok()
                            .and_then(|text| text.parse::<f64>().ok())
                    })
                    .collect();
                match (values, &mut da.space) {
                    (Some(values), Some(space)) => {
                        space.components = Some(values);
                        space.pattern = pattern;
                    }
                    (Some(values), None) if values.len() == count => da.fill = Some(values),
                    (Some(values), None) if initial_space && values.len() > 1 => {
                        da.last_gray = true;
                        da.fill = values.last().map(|gray| vec![*gray]);
                    }
                    (Some(values), None) if !initial_space && values.len() < count => {
                        da.short_color = true;
                    }
                    _ => da.other = true,
                }
            }
            op @ (b"Tz" | b"Tc" | b"Tw" | b"TL" | b"Ts" | b"Tr") => {
                // All six kept.
                da.text_state = true;
                let value = match operands.as_slice() {
                    [one] => std::str::from_utf8(one)
                        .ok()
                        .and_then(|text| text.parse::<f64>().ok()),
                    _ => None,
                };
                match (op, value) {
                    (b"Tz", Some(value)) => da.state.push((value, "Tz")),
                    (b"Tc", Some(value)) => da.state.push((value, "Tc")),
                    (b"Tw", Some(value)) => da.state.push((value, "Tw")),
                    (b"TL", Some(value)) => da.state.push((value, "TL")),
                    (b"Ts", Some(value)) => da.state.push((value, "Ts")),
                    (b"Tr", Some(value)) => da.state.push((value, "Tr")),
                    _ => da.line_other = true,
                }
            }
            b"g" | b"rg" | b"k" => {
                let values: Option<Vec<f64>> = operands
                    .iter()
                    .map(|operand| {
                        std::str::from_utf8(operand)
                            .ok()
                            .and_then(|text| text.parse::<f64>().ok())
                    })
                    .collect();
                let wanted = match *token {
                    b"g" => 1,
                    b"rg" => 3,
                    _ => 4,
                };
                match values {
                    Some(values) if values.len() == wanted => {
                        da.fill = Some(values);
                        da.space = None;
                        count = wanted;
                        initial_space = false;
                    }
                    _ => da.other = true,
                }
            }
            _ => {}
        }
        operands.clear();
    }
    if array {
        return None;
    }
    // A space without a colour of its own (ISO 32000-2 8.7.3.3).
    da.other |= (da.space.as_ref())
        .is_some_and(|space| space.name == b"Pattern" && space.pattern.is_none());
    Some(da)
}

impl Reader<'_> {
    /// The reader of `value`, a dictionary of the same annotation.
    fn on<'a>(&'a self, value: &'a Value) -> Reader<'a> {
        Reader { value, ..*self }
    }

    fn key(&self, reads: &mut dyn Resolve, key: &'static [u8]) -> Result<Key, Error> {
        self.at(reads, self.value, key)
    }

    /// The one reading of a key of an own appearance, in the dictionary `value` of the
    /// annotation; `/CA` and `/ca` are read by [`Reader::alpha`].
    fn at(&self, reads: &mut dyn Resolve, value: &Value, key: &'static [u8]) -> Result<Key, Error> {
        let (found, null) = Self::look(reads, value, key)?;
        if null && !self.null_is_equal(reads, key)? {
            self.marks.null.set(true);
        }
        if matches!(found, Key::Loop) && self.fill_alone(reads, key)? {
            self.marks.repair.set(Some(OWN_LOOP_DRAWN[4]));
            return Ok(Key::Absent);
        }
        if matches!(found, Key::Loop)
            && self
                .marks
                .looped
                .replace(Some(key))
                .is_some_and(|other| other != key)
        {
            self.marks.unmeasured.set(true);
        }
        Ok(found)
    }

    /// The value of `key` in `value` and whether it is a null or refers to a missing object,
    /// without a mark.
    fn look(reads: &mut dyn Resolve, value: &Value, key: &[u8]) -> Result<(Key, bool), Error> {
        match (read(reads, value, key), value.key(key)) {
            (Ok(RawKey::Absent), _) => Ok((Key::Absent, false)),
            (Ok(RawKey::Null), _) => Ok((Key::Absent, true)),
            (Ok(RawKey::Found(found)), _) => Ok((Key::Found(found), false)),
            (Err(error), Some(raw))
                if error.kind == ErrorKind::Malformed && reads.loops(&raw)? =>
            {
                Ok((Key::Loop, false))
            }
            (Err(error), _) => Err(error),
        }
    }

    /// Whether the annotation has `key`, with a value that is not null.
    fn has(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<bool, Error> {
        Ok(!matches!(
            Self::look(reads, self.value, key)?.0,
            Key::Absent
        ))
    }

    /// Whether `key` is the one that loops.
    fn loops(&self, key: &[u8]) -> bool {
        self.marks.looped.get() == Some(key)
    }

    /// Whether gs draws the annotation with a null `key` as without the key (measures
    /// `s316_shapes`, `s316_keys`): no departure.
    fn null_is_equal(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<bool, Error> {
        Ok(match (self.subtype, key) {
            (
                b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" | b"Ink" | b"Text"
                | b"Square" | b"Circle" | b"Polygon",
                b"C",
            )
            | (b"Text" | b"Stamp", b"Name")
            | (_, b"IT" | b"QuadPoints")
            | (b"FreeText", b"Contents" | b"Q")
            | (b"Popup", b"T" | b"Open")
            | (b"Widget", b"V")
            | (b"PolyLine", b"LE")
            | (b"Polygon", b"Vertices") => true,
            (b"PolyLine", b"Vertices") | (b"Ink", b"InkList") => !self.has(reads, b"Path")?,
            (b"Ink", b"Path" | b"BS") => self.has(reads, b"InkList")?,
            (b"Widget", b"FT" | b"T") => !self.has(reads, b"Parent")?,
            _ => self.fill_alone(reads, key)?,
        })
    }

    /// Whether `key` is a border key of a `Square`, `Circle` or `Polygon` without a `/C` or with an
    /// empty one: a fill alone, whose border gs does not read (measures `s316k_keys`, `fill_*`,
    /// `bsb_*_ic`; `s381_shapes`, `fill_*`).
    fn fill_alone(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<bool, Error> {
        if !matches!(self.subtype, b"Square" | b"Circle" | b"Polygon")
            || !matches!(key, b"BS" | b"W" | b"S" | b"D" | b"Border")
        {
            return Ok(false);
        }
        Ok(match Self::look(reads, self.value, b"C")?.0 {
            Key::Absent => true,
            Key::Found(color) => {
                matches!(color.object(), Some(Object::Array(items)) if items.is_empty())
            }
            Key::Loop => false,
        })
    }

    /// The marks of a `/Border` beside a `/BS` dictionary: ignored (ISO 32000-2 Table 166), where
    /// gs ends the annotation at a null, missing or looping one (measure `s316k_keys`, `bsb_*`).
    /// A value broken in another way is no error here.
    fn border_beside(&self, reads: &mut dyn Resolve) -> Result<(), Error> {
        let (border, null) = match Self::look(reads, self.value, b"Border") {
            Err(error) if error.kind == ErrorKind::Malformed => return Ok(()),
            read => read?,
        };
        let loops = matches!(border, Key::Loop);
        if (null || loops) && !self.null_is_equal(reads, b"Border")? {
            let mark = if null {
                &self.marks.null
            } else {
                &self.marks.border
            };
            mark.set(true);
        }
        Ok(())
    }

    /// A colour key: absent or `[]` not drawn, 1, 3 or 4 numbers; any other value, one with a
    /// null item and a loop included, wrong.
    ///
    fn paint(&self, reads: &mut dyn Resolve, key: &'static [u8]) -> Result<Paint, Error> {
        Ok(match self.key(reads, key)? {
            Key::Absent => Paint::Not,
            Key::Loop => Paint::Wrong,
            Key::Found(found) => match numbers_of(reads, &found)? {
                Some(numbers) if numbers.is_empty() => Paint::Not,
                Some(numbers) if matches!(numbers.len(), 1 | 3 | 4) => Paint::Set(numbers),
                _ => Paint::Wrong,
            },
        })
    }

    /// The drawing so far, then the stop of the wrong colour `key` (P2 E11); one that loops has
    /// the text of [`OWN_LOOP`].
    fn halted(&self, pieces: Vec<OwnPiece>, key: &[u8]) -> Option<OwnDrawing> {
        if !self.loops(key) {
            self.marks.halt.set(Some(wrong_text(self.subtype, key)));
        }
        Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        })
    }

    /// The drawing so far, then the stop of the key of [`OWN_STOP`] `index`.
    ///
    fn stopped(&self, pieces: Vec<OwnPiece>, index: usize) -> Option<OwnDrawing> {
        self.marks
            .halt
            .set(Some(OWN_STOP.get(index).copied().unwrap_or_default()));
        Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        })
    }

    /// Nothing drawn, silently: [`OwnAppearance::Empty`] (`/C []` on `Ink` and the markup
    /// subtypes).
    fn nothing(&self) -> Option<OwnDrawing> {
        self.marks.empty.set(true);
        Some(OwnDrawing {
            pieces: Vec::new(),
            note: None,
            font: None,
        })
    }

    /// The width and dash of the border: `/BS` a dictionary, `/W` (absent: 1), with `/S /D` the
    /// dash `/D` (absent: `[3]`), any other `/S` name solid; else `/Border [0 0 w dash]` of 3 or 4
    /// items; neither: 1, solid. Any other shape, a loop, a width that is not a finite number or a
    /// dash that is not usable: `None`.
    fn style(&self, reads: &mut dyn Resolve) -> Result<Option<(f64, Vec<f64>)>, Error> {
        match self.key(reads, b"BS")? {
            Key::Loop => return Ok(None),
            Key::Found(style) => {
                if style.stream().is_some() || style.dict().is_none() {
                    return Ok(None);
                }
                self.border_beside(reads)?;
                let width = match self.at(reads, &style, b"W")? {
                    Key::Absent => Some(1.0),
                    Key::Loop => None,
                    Key::Found(width) => width.object().and_then(number),
                };
                let dash = match self.at(reads, &style, b"S")? {
                    Key::Absent => Some(Vec::new()),
                    Key::Loop => None,
                    Key::Found(kind) => match kind.object() {
                        Some(Object::Name(name)) if name.as_bytes() == b"D" => {
                            match self.at(reads, &style, b"D")? {
                                Key::Absent => Some(vec![3.0]),
                                Key::Loop => None,
                                Key::Found(dash) => match dash_of(reads, dash)? {
                                    Dash::Usable(dash) => {
                                        reads.hold(DASHES * written(&dash))?;
                                        Some(dash)
                                    }
                                    _ => None,
                                },
                            }
                        }
                        Some(Object::Name(_)) if kind.stream().is_none() => Some(Vec::new()),
                        _ => None,
                    },
                };
                return Ok(width.filter(|width| width.is_finite()).zip(dash));
            }
            Key::Absent => {}
        }
        let border = match self.key(reads, b"Border")? {
            Key::Absent => return Ok(Some((1.0, Vec::new()))),
            Key::Loop => return Ok(None),
            Key::Found(border) => border,
        };
        let count = match border.object() {
            Some(Object::Array(items)) if border.stream().is_none() => items.len(),
            _ => return Ok(None),
        };
        if !matches!(count, 3 | 4) {
            return Ok(None);
        }
        let mut items = [None; 3];
        for (index, slot) in items.iter_mut().enumerate() {
            if let Some(item) = border.item(index) {
                *slot = reads
                    .resolve(item)?
                    .and_then(|item| item.object().and_then(number));
            }
        }
        let [Some(h), Some(v), Some(width)] = items else {
            return Ok(None);
        };
        if h != 0.0 || v != 0.0 || !width.is_finite() {
            return Ok(None);
        }
        let dash = match border.item(3) {
            None => Vec::new(),
            Some(dash) => match dash_of(reads, dash)? {
                Dash::Usable(dash) => {
                    reads.hold(DASHES * written(&dash))?;
                    dash
                }
                _ => return Ok(None),
            },
        };
        Ok(Some((width, dash)))
    }

    /// The one reading of `/CA` and `/ca`. A broken object that does not loop is the error of
    /// the read.
    fn alpha(&self, reads: &mut dyn Resolve) -> Result<Alpha, Error> {
        let mut past_null = false;
        for key in [b"CA".as_slice(), b"ca"] {
            match read(reads, self.value, key) {
                Ok(RawKey::Absent) => {}
                Ok(RawKey::Null) => past_null = true,
                Ok(RawKey::Found(value)) => return Ok(Alpha::Found { value, past_null }),
                Err(error) if !self.key_loops(reads, key)? => return Err(error),
                Err(_) => {
                    let fill = self.key_loops(reads, b"ca")?;
                    return Ok(Alpha::Loop(if fill { b"ca" } else { b"CA" }));
                }
            }
        }
        Ok(Alpha::Absent)
    }

    /// Whether the reference chain of `key` loops; any other broken object does not.
    fn key_loops(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<bool, Error> {
        match (read(reads, self.value, key), self.value.key(key)) {
            (Err(error), Some(raw)) if error.kind == ErrorKind::Malformed => reads.loops(&raw),
            (Err(error), _) if error.kind != ErrorKind::Malformed => Err(error),
            _ => Ok(false),
        }
    }

    /// Whether gs stops on a `/CA` or `/ca` that is no number: not on the kinds whose keys it does
    /// not read (measures `s316_shapes`, `op_*`, `s358_own`).
    fn alpha_stops(&self) -> bool {
        !matches!(
            self.subtype,
            b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" | b"Text" | b"Widget"
        )
    }

    /// The key of `/CA`, `/ca` that loops; a broken object that does not is none here.
    fn looped(&self, reads: &mut dyn Resolve) -> Result<Option<&'static [u8]>, Error> {
        match self.alpha(reads) {
            Ok(Alpha::Loop(key)) => Ok(Some(key)),
            Ok(_) => Ok(None),
            Err(error) if error.kind == ErrorKind::Malformed => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The finished `drawing` of an annotation whose `key` loops: what gs draws, then its error,
    /// a stop under `-dPDFSTOPONERROR`. A `Popup` is not measured.
    fn past_loop(&self, mut drawing: OwnDrawing, key: &[u8]) -> OwnAppearance {
        if self.subtype == b"Popup" {
            return OwnAppearance::Other;
        }
        let index = match (key, self.marks.fills.get()) {
            (b"CA", _) => 9,
            (_, false) => 10,
            (_, true) => {
                // A `Line` is here its line alone ([`Reader::line`]).
                if self.subtype != b"Line" {
                    drawing.pieces.clear();
                }
                drawing.note = None;
                11
            }
        };
        OwnAppearance::Halted(drawing, OWN_STOP.get(index).copied().unwrap_or_default())
    }

    /// Whether gs reads a null `/CA` or `/ca` otherwise than as an absent key ([`OWN_NULL_ALPHA`]):
    /// `/ca` null alone, or a null `/CA` beside a `/ca` below 1.
    fn null_alpha(&self, reads: &mut dyn Resolve) -> Result<bool, Error> {
        Ok(match self.alpha(reads)? {
            Alpha::Absent => self.value.key(b"CA").is_none() && self.value.key(b"ca").is_some(),
            Alpha::Found { value, past_null } => {
                past_null
                    && (value.object().and_then(number))
                        .is_some_and(|alpha| (0.0..1.0).contains(&alpha))
            }
            Alpha::Loop(_) => false,
        })
    }

    /// The `/Path` of a `PolyLine` or `Ink`: two items at least, the first of 2 finite numbers,
    /// the others of 2 or, when `curves`, 6.
    fn path_items(
        &self,
        reads: &mut dyn Resolve,
        curves: bool,
    ) -> Result<Option<Vec<Vec<f64>>>, Error> {
        let Key::Found(path) = self.key(reads, b"Path")? else {
            return Ok(None);
        };
        let count = match path.object() {
            Some(Object::Array(items)) if items.len() >= 2 => items.len(),
            _ => return Ok(None),
        };
        reads.charge(count)?;
        let mut items = Vec::with_capacity(count);
        for index in 0..count {
            let item = match path.item(index) {
                Some(item) => reads.resolve(item)?,
                None => None,
            };
            let Some(numbers) = (match item {
                Some(item) => numbers_of(reads, &item)?,
                None => None,
            }) else {
                return Ok(None);
            };
            let len_ok = numbers.len() == 2 || (curves && index > 0 && numbers.len() == 6);
            if !len_ok || !numbers.iter().all(|n| n.is_finite()) {
                return Ok(None);
            }
            reads.hold(written(&numbers))?;
            items.push(numbers);
        }
        Ok(Some(items))
    }

    /// The opacity of strokes, `/CA`, and of all else, `/ca`, without it `/CA` (ISO 32000-2 Table
    /// 166); `None` for 1. A key that loops: as without the keys, the stop is that of
    /// [`Reader::past_loop`]. A value not in [0, 1], or a broken one: that key as absent, noted
    /// in the marks.
    fn opacities(&self, reads: &mut dyn Resolve) -> Result<Opacities, Error> {
        if self.looped(reads)?.is_some() {
            return Ok(Opacities::default());
        }
        let mut values = [None; 2];
        let mut gs = None;
        for (value, key) in values.iter_mut().zip([b"CA".as_slice(), b"ca"]) {
            let found = match read(reads, self.value, key) {
                Ok(RawKey::Absent | RawKey::Null) => continue,
                Ok(RawKey::Found(found)) => found.object().and_then(number),
                Err(error) if error.kind == ErrorKind::Malformed => None,
                Err(error) => return Err(error),
            };
            *value = found.filter(|alpha| (0.0..=1.0).contains(alpha));
            if value.is_none() {
                let mark = if found.is_some() {
                    &self.marks.alpha_range
                } else {
                    &self.marks.alpha_type
                };
                mark.set(true);
            }
            gs = gs.or(Some(*value));
        }
        let [stroke, fill] = values;
        let below = |alpha: Option<f64>| alpha.filter(|alpha| *alpha < 1.0);
        Ok(Opacities {
            stroke: below(stroke),
            fill: below(fill.or(stroke)),
            gs: below(gs.flatten()),
        })
    }

    /// The numbers of the array `key`, an even count of at least 4.
    fn points(
        &self,
        reads: &mut dyn Resolve,
        key: &'static [u8],
    ) -> Result<Option<Vec<f64>>, Error> {
        let Key::Found(found) = self.key(reads, key)? else {
            return Ok(None);
        };
        Ok(numbers_of(reads, &found)?
            .filter(|points| points.len() >= 4 && points.len() % 2 == 0)
            .filter(|points| points.iter().all(|point| point.is_finite())))
    }

    /// `/Rect` reduced by `/RD` read as ISO 32000-2 Table 180 orders it, left, top, right,
    /// bottom, with the note when top and bottom differ; no `/RD`: `/Rect`. Values negative, or
    /// sums not below the side: `None`.
    fn inner(&self, reads: &mut dyn Resolve) -> Result<Option<Inner>, Error> {
        let [l, b, r, t] = self.rect;
        let found = match self.key(reads, b"RD")? {
            Key::Absent => return Ok(Some((self.rect, None))),
            Key::Loop => return Ok(None),
            Key::Found(found) => found,
        };
        let Some([dl, dt, dr, db]) = numbers_of(reads, &found)?
            .and_then(|numbers| <[f64; 4]>::try_from(numbers).ok())
            .filter(|sides| sides.iter().all(|side| *side >= 0.0 && side.is_finite()))
            .filter(|[dl, dt, dr, db]| dl + dr < r - l && dt + db < t - b)
        else {
            return Ok(None);
        };
        let note = (dt != db).then_some(BorderNote {
            code: "pdf.by_standard",
            text: OWN_RD_ORDER,
        });
        Ok(Some(([l + dl, b + db, r - dr, t - dt], note)))
    }

    /// `Square` and `Circle`.
    fn shape(&self, reads: &mut dyn Resolve, circle: bool) -> Result<Option<OwnDrawing>, Error> {
        let (fill, stroke) = (self.paint(reads, b"IC")?, self.paint(reads, b"C")?);
        let (Some((w, dash)), Some((inner, note))) = (self.style(reads)?, self.inner(reads)?)
        else {
            return Ok(None);
        };
        let opacities = self.opacities(reads)?;
        // `/IC []` is read as absent (`ic_e_sq_n`). P2 E11 (§1.6.18): a wrong `/IC`
        // draws nothing; a wrong `/C` keeps the fill.
        if matches!(fill, Paint::Wrong) {
            return Ok(self.halted(Vec::new(), b"IC"));
        }
        self.marks.fills.set(matches!(fill, Paint::Set(_)));
        let wrong = matches!(stroke, Paint::Wrong);
        if wrong && w <= 0.0 {
            return Ok(None);
        }
        let stroke = match stroke {
            Paint::Set(color) if w > 0.0 => Some(color),
            _ => None,
        };
        let filled = matches!(fill, Paint::Set(_));
        // gs: `/CA`, else `/ca`, on the fill, and on the border of a `Square` beside it (§1.6.3,
        // `ci_ca`, `p0_sq_ca_noic`; measure `s358_own`).
        let border = if circle { None } else { opacities.gs };
        self.marks.differs.set(
            filled
                && (opacities.fill != opacities.gs
                    || (stroke.is_some() && opacities.stroke != border)),
        );
        let [l, b, r, t] = inner;
        let (cx, cy, a, bb) = ((l + r) / 2.0, (b + t) / 2.0, (r - l) / 2.0, (t - b) / 2.0);
        let mut pieces = Vec::new();
        let mut text = Text::default();
        if let Paint::Set(fill) = &fill {
            text.color(fill, false);
            if circle {
                text.ellipse(cx, cy, a, bb, CIRCLE_ARM).op("f");
            } else {
                text.nums(&[l, b, r - l, t - b]).op("re f");
            }
            if opacities.split() {
                pieces.extend(std::mem::take(&mut text).piece(opacities.fill));
            }
        }
        if let Some(color) = &stroke {
            text.color(color, true).nums(&[w]).op("w").dash(&dash);
            if circle {
                text.ellipse(cx, cy, a, bb, CIRCLE_ARM).op("S");
            } else if filled {
                text.nums(&[l + w / 2.0, b + w / 2.0, r - l - w, t - b - w])
                    .op("re S");
            } else {
                // Without `/IC` the border is by contour (`p0_sq_ca_noic`).
                text.nums(&[l, b, r - l, t - b]).op("re S");
            }
        }
        // One piece where both have one opacity.
        pieces.extend(text.piece(opacities.stroke));
        if wrong {
            return Ok(self.halted(pieces, b"C"));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note,
            font: None,
        }))
    }

    /// `Polygon`: the `/IC` fill, then the `/C` border of the closed path, each under its
    /// opacity.
    fn polygon(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // `/Path` without `/Vertices`, nothing, a note.
        if !self.has(reads, b"Vertices")? && self.has(reads, b"Path")? {
            self.marks.empty.set(true);
            return Ok(Some(OwnDrawing {
                pieces: Vec::new(),
                note: Some(BorderNote {
                    code: "pdf.gs_reading",
                    text: OWN_POLYGON_PATH,
                }),
                font: None,
            }));
        }
        let points = self.points(reads, b"Vertices")?;
        let (fill, stroke) = (self.paint(reads, b"IC")?, self.paint(reads, b"C")?);
        let (Some(points), Some((w, dash))) = (points, self.style(reads)?) else {
            return Ok(None);
        };
        let opacities = self.opacities(reads)?;
        // `/RD` (`rd_pg`) and `/IC []` (`ic_e_pg_n`) are read as absent; D9: a vertex outside
        // `/Rect` is drawn unclipped.
        if matches!(fill, Paint::Wrong) {
            return Ok(self.halted(Vec::new(), b"IC"));
        }
        self.marks.fills.set(matches!(fill, Paint::Set(_)));
        let wrong = matches!(stroke, Paint::Wrong);
        if wrong && w <= 0.0 {
            return Ok(None);
        }
        reads.hold(2 * written(&points))?;
        let stroked = matches!(stroke, Paint::Set(_)) && w > 0.0;
        // gs: one value on both (measure `s358_own`).
        self.marks.differs.set(
            matches!(fill, Paint::Set(_))
                && (opacities.fill != opacities.gs
                    || (stroked && opacities.stroke != opacities.gs)),
        );
        let mut pieces = Vec::new();
        let mut text = Text::default();
        if let Paint::Set(fill) = &fill {
            text.color(fill, false).path(&points).op("h f");
            if opacities.split() {
                pieces.extend(std::mem::take(&mut text).piece(opacities.fill));
            }
        }
        if let Paint::Set(color) = &stroke
            && w > 0.0
        {
            text.color(color, true)
                .nums(&[w])
                .op("w")
                .dash(&dash)
                .path(&points)
                .op("h S");
        }
        pieces.extend(text.piece(opacities.stroke));
        if wrong {
            return Ok(self.halted(pieces, b"C"));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }

    /// `Line` and `PolyLine`: the `/C` colour (absent: black), the endings of a `Line` at
    /// both points, then the line. A `PolyLine` with `/LE` (P2 E12): the line, then each
    /// ending after it, painted with the polyline as one more subpath of its stroke and of
    /// its `/IC` fill.
    fn line(&self, reads: &mut dyn Resolve, line: bool) -> Result<Option<OwnDrawing>, Error> {
        // `/RD` is read as absent (`rd_ln`, `rd_pl`).
        let color = self.paint(reads, b"C")?;
        let Some((w, dash)) = self.style(reads)? else {
            return Ok(None);
        };
        if w <= 0.0 {
            // A `Line` of width 0 by `/BS`, or without `/LE`, or of a negative width by `/BS`
            // with `/C` and without `/LE`: nothing, silently. With `/LE` a width 0 of `/Border`
            // and a negative one leave the ending fills, below.
            //
            if !line || matches!(color, Paint::Wrong) {
                return Ok(None);
            }
            let by_bs =
                matches!(self.key(reads, b"BS")?, Key::Found(style) if style.dict().is_some());
            let le = matches!(self.key(reads, b"LE")?, Key::Found(_));
            let colored = matches!(color, Paint::Set(_));
            if (w == 0.0 && (by_bs || !le)) || (by_bs && !le && colored) {
                self.marks.empty.set(true);
                return Ok(Some(OwnDrawing {
                    pieces: Vec::new(),
                    note: None,
                    font: None,
                }));
            }
            if !le {
                return Ok(None);
            }
        }
        // P2 E11 (§1.6.18): a wrong `/C` is read first, nothing is drawn. `/C []` is black, as
        // without `/C` (`ce_ln`, `ce_pl`).
        let (color, wrong) = match color {
            Paint::Set(color) => (Some(color), false),
            Paint::Not => (None, false),
            Paint::Wrong => (None, true),
        };
        let mut path = None;
        let points = if line {
            match self.key(reads, b"L")? {
                // `[0 0 1 1]` (§1.6.6; `p0_li_nol`).
                Key::Absent => vec![0.0, 0.0, 1.0, 1.0],
                Key::Loop => return Ok(None),
                Key::Found(found) => match numbers_of(reads, &found)? {
                    // float32, the order unchanged (§1.6.6).
                    Some(points) if points.len() == 4 && points.iter().all(|p| p.is_finite()) => {
                        points.iter().map(|p| f64::from(*p as f32)).collect()
                    }
                    _ => return Ok(None),
                },
            }
        } else if !matches!(self.key(reads, b"Path")?, Key::Absent) {
            // D6 (`path_pl_v`): with `/Vertices` too, nothing, then the stop.
            match self.key(reads, b"Vertices")? {
                Key::Found(_) if !wrong && !self.loops(b"Path") => {
                    return Ok(self.stopped(Vec::new(), 7));
                }
                Key::Absent => {}
                _ => return Ok(None),
            }
            //
            //
            //
            let Some(items) = self.path_items(reads, true)? else {
                return Ok(None);
            };
            let points = items.concat();
            path = Some(items);
            points
        } else {
            match self.points(reads, b"Vertices")? {
                Some(points) => points,
                None => return Ok(None),
            }
        };
        let mut ic_wrong = false;
        let mut le_name = false;
        let endings = match self.key(reads, b"LE")? {
            Key::Absent => None,
            // A `PolyLine` keeps its path, a `Line` nothing.
            Key::Loop if line => return Ok(None),
            Key::Loop => None,
            Key::Found(found) => {
                let names = match found.object() {
                    // D8 (`le1_pl` against `/LE [/Circle /None]`): one name, at the first point.
                    Some(Object::Name(name)) if !line => {
                        le_name = true;
                        vec![name.as_bytes().to_vec(), b"None".to_vec()]
                    }
                    Some(Object::Array(items)) if items.len() == 2 => {
                        let mut names = Vec::new();
                        for index in 0..2 {
                            let name = match found.item(index) {
                                Some(item) => reads.resolve(item)?,
                                None => None,
                            };
                            match name.as_ref().and_then(|name| name.object()) {
                                Some(Object::Name(name)) => names.push(name.as_bytes().to_vec()),
                                _ => return Ok(None),
                            }
                        }
                        names
                    }
                    _ => return Ok(None),
                };
                let fill = match self.paint(reads, b"IC")? {
                    Paint::Set(color) => Some(color),
                    Paint::Not if !self.has(reads, b"IC")? => None,
                    Paint::Not => return Ok(None),
                    Paint::Wrong => {
                        ic_wrong = !self.loops(b"IC");
                        None
                    }
                };
                Some((names, fill))
            }
        };
        // An `/IC` that loops, all but the endings.
        let endings = endings.filter(|_| !self.loops(b"IC"));
        le_name &= endings.is_some();
        let filled = endings.as_ref().is_some_and(|(names, fill)| {
            fill.is_some() && names.iter().any(|name| ending_fills(name))
        });
        // gs: `/CA`, else `/ca`, on each ending fill of a `Line` alone, the strokes at 100 %
        // (`ca_ln_le_t`, `cal_ln_le_t`; measure `s358_own`); neither key on a `PolyLine` (`plca`).
        self.marks.fills.set(filled && line);
        let looped = self.looped(reads)?;
        if (ic_wrong || (filled && !line)) && looped.is_some() {
            return Ok(None);
        }
        // By Table 166.
        let opacities = self.opacities(reads)?;
        self.marks.differs.set(
            filled
                && line
                && (opacities.fill != opacities.gs || (w > 0.0 && opacities.stroke.is_some())),
        );
        // Without an ending fill every paint is a stroke.
        let split = filled && opacities.faded();
        // `/ca` that loops, the line without its endings.
        //
        let endings = endings.filter(|_| !(filled && line && looped == Some(b"ca".as_slice())));
        // The ending size: `/BS /W`, 1 without `/BS`; `/Border` does not size an ending
        // (`ca_ln_le_t`, `/Border [0 0 3]`).
        let size = if self.has(reads, b"BS")? {
            w.abs()
        } else {
            1.0
        };
        if wrong {
            return Ok(self.halted(Vec::new(), b"C"));
        }
        fn fill_of(fill: &Option<Vec<f64>>, wrong: bool) -> Fill<'_> {
            match fill {
                _ if wrong => Fill::Wrong,
                Some(fill) => Fill::Set(fill),
                None => Fill::No,
            }
        }
        // The ending fills alone.
        if w <= 0.0 {
            if ic_wrong || looped.is_some() {
                return Ok(None);
            }
            let mut pieces = Vec::new();
            if let Some((names, fill)) = &endings
                && let Some(&[x1, y1, x2, y2]) = points.first_chunk::<4>()
            {
                let theta = (y2 - y1).atan2(x2 - x1).to_degrees();
                for ((x, y, alpha), name) in [(x1, y1, theta + 180.0), (x2, y2, theta)]
                    .into_iter()
                    .zip(names)
                {
                    let mut at = Text::default();
                    at.at(x, y, alpha);
                    let fill = fill_of(fill, false);
                    if filled && ending_fills(name) {
                        ending_part(&mut at, name, size, fill, None, Part::Fill);
                        pieces.extend(at.piece(opacities.fill));
                    }
                }
            }
            self.marks.empty.set(pieces.is_empty());
            return Ok(Some(OwnDrawing {
                pieces,
                note: (w < 0.0).then_some(BorderNote {
                    code: "pdf.gs_repair",
                    text: OWN_LINE_NEGATIVE,
                }),
                font: None,
            }));
        }
        reads.hold(written(&points))?;
        let mut text = Text::default();
        if let Some(color) = &color {
            text.color(color, true);
        }
        let start = text.0.clone();
        text.nums(&[w]).op("w").dash(&dash);
        if line
            && split
            && let Some((names, fill)) = &endings
            && let Some(&[x1, y1, x2, y2]) = points.first_chunk::<4>()
        {
            let prefix = text.0.clone();
            let mut pieces = Vec::new();
            let theta = (y2 - y1).atan2(x2 - x1).to_degrees();
            for ((x, y, alpha), name) in [(x1, y1, theta + 180.0), (x2, y2, theta)]
                .into_iter()
                .zip(names)
            {
                let mut at = Text(prefix.clone());
                at.at(x, y, alpha);
                ending_split(
                    &mut pieces,
                    &at,
                    name,
                    size,
                    fill_of(fill, false),
                    None,
                    opacities,
                );
            }
            let mut stroke = Text(prefix);
            stroke.path(&points).op("S");
            pieces.extend(stroke.piece(opacities.stroke));
            return Ok(Some(OwnDrawing {
                pieces,
                note: None,
                font: None,
            }));
        }
        if line
            && let Some((names, fill)) = &endings
            && let Some(&[x1, y1, x2, y2]) = points.first_chunk::<4>()
        {
            let theta = (y2 - y1).atan2(x2 - x1).to_degrees();
            for ((x, y, alpha), name) in [(x1, y1, theta + 180.0), (x2, y2, theta)]
                .into_iter()
                .zip(names)
            {
                text.op("q").at(x, y, alpha);
                ending(&mut text, name, size, fill_of(fill, ic_wrong), None);
                text.op("Q");
            }
        }
        let prefix = text.0.clone();
        let mut pieces = Vec::new();
        if let Some(items) = &path {
            text = Text(start);
            text.op("1 w");
            path_of(&mut text, items);
            text.op("S");
            if endings.is_some() {
                text.nums(&[w]).op("w").dash(&dash);
            }
        } else {
            text.path(&points).op("S");
        }
        // P2 E12: a `PolyLine` strokes the line, then paints each ending with the polyline as one
        // more subpath of its stroke and of its `/IC` fill; not so beside a `/Path`.
        //
        if !line
            && let Some((names, fill)) = &endings
            && let (Some(&[x1, y1, x2, y2]), Some(&[x3, y3, x4, y4])) =
                (points.first_chunk::<4>(), points.last_chunk::<4>())
        {
            let first = libm::atan2(y2 - y1, x2 - x1).to_degrees() + 180.0;
            let last = libm::atan2(y4 - y3, x4 - x3).to_degrees();
            for ((x, y, alpha), name) in [(x1, y1, first), (x4, y4, last)].into_iter().zip(names) {
                let mut m = rotation(alpha);
                m[4] = x;
                m[5] = y;
                let extra = path.is_none().then_some(Extra { points: &points, m });
                // An ending has up to 3 paints, each with the line.
                reads.hold(extra.map_or(0, |extra| 3 * written(&extra.local())))?;
                if split {
                    pieces.extend(std::mem::take(&mut text).piece(opacities.stroke));
                    let mut at = Text(prefix.clone());
                    at.at(x, y, alpha);
                    ending_split(
                        &mut pieces,
                        &at,
                        name,
                        size,
                        fill_of(fill, ic_wrong),
                        extra,
                        opacities,
                    );
                    continue;
                }
                text.op("q").at(x, y, alpha);
                ending(&mut text, name, size, fill_of(fill, ic_wrong), extra);
                text.op("Q");
            }
        }
        if ic_wrong && le_name {
            return Ok(None);
        }
        let note = if le_name {
            Some(BorderNote {
                code: "pdf.gs_reading",
                text: OWN_POLYLINE_LE,
            })
        } else {
            ic_wrong.then_some(BorderNote {
                code: "pdf.gs_reading",
                text: if line { OWN_LINE_IC } else { OWN_POLYLINE_IC },
            })
        };
        pieces.extend(text.piece(opacities.stroke));
        Ok(Some(OwnDrawing {
            pieces,
            note,
            font: None,
        }))
    }

    /// `Ink`: width 1, round cap and join, each sub-array of `/InkList` a polyline
    /// stroked apart; `/BS`, `/Border` not read (`ink_two`).
    fn ink(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // `/RD` is read as absent (`rd_ink`); `/C []`, nothing (`ce_ink`).
        let (color, wrong) = match self.paint(reads, b"C")? {
            Paint::Set(color) => (color, false),
            Paint::Wrong => (Vec::new(), true),
            Paint::Not if self.has(reads, b"C")? => return Ok(self.nothing()),
            Paint::Not => return Ok(None),
        };
        let opacities = self.opacities(reads)?;
        let list = match self.key(reads, b"InkList")? {
            Key::Found(_) if matches!(self.key(reads, b"Path")?, Key::Found(_)) => {
                return Ok(None);
            }
            Key::Found(list) => list,
            //
            //
            //
            Key::Absent => {
                let (Some((w, dash)), Some(items)) =
                    (self.style(reads)?, self.path_items(reads, true)?)
                else {
                    return Ok(None);
                };
                if w <= 0.0 {
                    return Ok(None);
                }
                if wrong {
                    return Ok(self.halted(Vec::new(), b"C"));
                }
                let mut text = Text::default();
                text.color(&color, true)
                    .nums(&[w])
                    .op("w 1 J 1 j")
                    .dash(&dash);
                path_of(&mut text, &items);
                text.op("S");
                return Ok(Some(OwnDrawing {
                    pieces: text.piece(opacities.stroke).into_iter().collect(),
                    note: None,
                    font: None,
                }));
            }
            _ => return Ok(None),
        };
        let count = match list.object() {
            Some(Object::Array(items)) if !items.is_empty() => items.len(),
            _ => return Ok(None),
        };
        reads.charge(count)?;
        let mut text = Text::default();
        text.color(&color, true).op("1 w 1 J 1 j");
        for index in 0..count {
            let stroke = match list.item(index) {
                Some(item) => reads.resolve(item)?,
                None => None,
            };
            let Some(points) = (match stroke {
                Some(stroke) => numbers_of(reads, &stroke)?,
                None => None,
            })
            .filter(|points| points.len() >= 4 && points.len() % 2 == 0)
            .filter(|points| points.iter().all(|point| point.is_finite())) else {
                return Ok(None);
            };
            reads.hold(written(&points))?;
            text.path(&points).op("S");
        }
        if wrong {
            return Ok(self.halted(Vec::new(), b"C"));
        }
        Ok(Some(OwnDrawing {
            pieces: text.piece(opacities.stroke).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Underline`, `StrikeOut`, `Squiggly`.
    fn markup(&self, reads: &mut dyn Resolve, subtype: &[u8]) -> Result<Option<OwnDrawing>, Error> {
        // `/RD` is read as absent (`rd_ul`); `/C []`, nothing (`ce_ul`).
        let stroke = self.opacities(reads)?.stroke;
        let (color, wrong) = match self.paint(reads, b"C")? {
            Paint::Set(color) => (color, false),
            Paint::Wrong => (Vec::new(), true),
            Paint::Not if self.has(reads, b"C")? => return Ok(self.nothing()),
            Paint::Not => return Ok(None),
        };
        let Key::Found(found) = self.key(reads, b"QuadPoints")? else {
            return Ok(None);
        };
        let Some(numbers) = numbers_of(reads, &found)?
            .filter(|numbers| numbers.len() >= 8 && numbers.iter().all(|n| n.is_finite()))
        else {
            return Ok(None);
        };
        if wrong {
            return Ok(self.halted(Vec::new(), b"C"));
        }
        // Every tooth counted before one is written.
        if subtype == b"Squiggly" {
            let mut teeth = 0.0;
            for &[x0, y0, x1, y1, x2, y2, x3, y3] in numbers.as_chunks::<8>().0 {
                let (_, d1, d2) = sides([[x0, y0], [x1, y1], [x2, y2], [x3, y3]]);
                let (p1, p2) = (d1[0].hypot(d1[1]), d2[0].hypot(d2[1]));
                if p1 != 0.0 && p2 != 0.0 {
                    teeth += teeth_of(p1, p2);
                }
            }
            if teeth.is_nan() || teeth > MAX_TEETH {
                return Ok(None);
            }
            reads.charge(teeth as usize)?;
        }
        let mut pieces = Vec::new();
        let mut text = Text::default();
        for &[x0, y0, x1, y1, x2, y2, x3, y3] in numbers.as_chunks::<8>().0 {
            let q = [[x0, y0], [x1, y1], [x2, y2], [x3, y3]];
            let (v0, d1, d2) = sides(q);
            let (p1, p2) = (d1[0].hypot(d1[1]), d2[0].hypot(d2[1]));
            if subtype == b"Squiggly" {
                if p1 == 0.0 || p2 == 0.0 {
                    continue;
                }
                let n = teeth_of(p1, p2) - 1.0;
                let mut piece = Text::default();
                piece
                    .path(&[
                        q[3][0], q[3][1], q[2][0], q[2][1], q[0][0], q[0][1], q[1][0], q[1][1],
                    ])
                    .op("h W n")
                    .color(&color, true);
                let shift = 1.0 / 56.0 + 1.0 / 72.0;
                piece
                    .nums(&[
                        d1[0] * p2 / p1 / 40.0,
                        d1[1] * p2 / p1 / 40.0,
                        d2[0] / 72.0,
                        d2[1] / 72.0,
                        v0[0] + d2[0] * shift,
                        v0[1] + d2[1] * shift,
                    ])
                    .op("cm 1 w 1 J 1 j 0 0 m");
                for tooth in 0..=(n as u64) {
                    let x = 10.0 * tooth as f64;
                    piece
                        .nums(&[x + 5.0, 10.0])
                        .op("l")
                        .nums(&[x + 10.0, 0.0])
                        .op("l");
                }
                piece.op("S");
                reads.hold(piece.0.len())?;
                pieces.extend(piece.piece(stroke));
                continue;
            }
            if p2 == 0.0 {
                return Ok(None);
            }
            let at = if subtype == b"Underline" {
                1.0 / 7.0
            } else {
                3.0 / 7.0
            };
            let start = [v0[0] + at * d2[0], v0[1] + at * d2[1]];
            let before = text.0.len();
            text.color(&color, true)
                .nums(&[p2 / 16.0])
                .op("w")
                .path(&[start[0], start[1], start[0] + d1[0], start[1] + d1[1]])
                .op("S");
            reads.hold(text.0.len() - before)?;
        }
        pieces.extend(text.piece(stroke));
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }

    /// `Text`: the Note icon at the top-left corner of `/Rect`, whatever `/Name` and `/C`.
    ///
    fn text(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // `/RD` is read as absent (`rd_tx`).
        let opacities = self.opacities(reads)?;
        let [l, _, _, t] = self.rect;
        let mut text = Text::default();
        text.nums(&[1.0, 0.0, 0.0, 1.0, l + 0.5, t - 18.5]);
        let at = std::mem::take(&mut text.0);
        const SHADE: &str = "0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S";
        const SHEET: &str = "0 0 m 9 0 l 14 5 l 14 18 l 0 18 l h";
        const LINES: &str =
            "3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S";
        let parts = if opacities.faded() {
            vec![
                (SHADE.to_string(), opacities.stroke),
                (format!("0.5 g {SHEET} f"), opacities.fill),
                (format!("0 G {SHEET} S {LINES}"), opacities.stroke),
            ]
        } else {
            vec![(format!("{SHADE} 0.5 g 0 G {SHEET} B {LINES}"), None)]
        };
        let pieces = parts.into_iter().filter_map(|(part, alpha)| {
            let mut text = Text(at.clone());
            text.op("cm 1 w").op(&part);
            text.piece(alpha)
        });
        Ok(Some(OwnDrawing {
            pieces: pieces.collect(),
            note: None,
            font: None,
        }))
    }

    /// `Widget`: the `/MK` border of a widget with its own `/FT` and its own `/T` or a
    /// `/Parent`, or without `/FT` and with a `/Parent` (of a `/Tx` or `/Ch` the caller then
    /// takes the field `/DA` font); with an own string `/V` of a `/Tx` or `/Ch` also its text
    /// (P2 E7, `/MK` then optional); `/BS`, `/Border` not read. A value of the `/Parent` chain
    /// is the caller's.
    fn widget(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // `/RD` is read as absent (`rd_wd`).
        let opacities = self.opacities(reads)?;
        let parent = !matches!(self.key(reads, b"Parent")?, Key::Absent);
        let ft = match self.key(reads, b"FT")? {
            Key::Found(ft) => ft,
            // Measured without `/Parent` only.
            Key::Loop => {
                self.marks.unmeasured.set(parent);
                return Ok(None);
            }
            // A widget with `/Parent` and without its own `/FT` draws its `/MK`, and the value
            // the caller found.
            //
            Key::Absent if parent => {
                let mk = match self.key(reads, b"MK")? {
                    Key::Found(mk) if mk.stream().is_none() && mk.dict().is_some() => Some(mk),
                    Key::Absent => None,
                    _ => return Ok(None),
                };
                return match (self.field, mk) {
                    (Some(value), mk) => self.field(reads, mk, value.to_vec(), opacities),
                    (None, Some(mk)) => self.on(&mk).mk(reads, opacities),
                    (None, None) => Ok(None),
                };
            }
            _ => return Ok(None),
        };
        let field = match ft.object().and_then(Object::as_name) {
            Some(b"Btn" | b"Sig") => false,
            Some(b"Tx" | b"Ch") => true,
            _ => return Ok(None),
        };
        if !parent && !matches!(self.key(reads, b"T")?, Key::Found(_)) {
            return Ok(None);
        }
        let value = match self.key(reads, b"V")? {
            Key::Found(found) if field => match found.object() {
                Some(Object::Str(bytes)) if found.stream().is_none() => {
                    reads.charge(bytes.len())?;
                    Some(bytes.clone())
                }
                _ => return Ok(None),
            },
            Key::Absent if field => self.field.map(<[u8]>::to_vec),
            _ => None,
        };
        let mk = match self.key(reads, b"MK")? {
            Key::Found(mk) if mk.stream().is_none() && mk.dict().is_some() => Some(mk),
            Key::Absent => None,
            _ => return Ok(None),
        };
        // `/V` or `/Parent` that loops, the `/MK` colours.
        if self.loops(b"V") || self.loops(b"Parent") {
            return match &mk {
                Some(mk) => self.on(mk).mk(reads, opacities),
                None => Ok(Some(OwnDrawing {
                    pieces: Vec::new(),
                    note: None,
                    font: None,
                })),
            };
        }
        if let Some(value) = value {
            return self.field(reads, mk, value, opacities);
        }
        let Some(mk) = mk else {
            return Ok(None);
        };
        let Some(mut drawing) = self.on(&mk).mk(reads, opacities)? else {
            return Ok(None);
        };
        if self.marks.halt.get().is_none() {
            drawing.font = field.then_some(OwnFont {
                name: None,
                missing: OWN_WIDGET_FONT,
            });
        }
        Ok(Some(drawing))
    }

    /// The `/MK` piece of a widget (this reader the `/MK` dictionary): `/R` turns the text of a field
    /// alone ([`OwnField::turn`]), the `/BG` fill, the `/BC` stroke of width 1; a wrong colour stops
    /// the annotation (P2 E11: a wrong `/BG` draws nothing, a wrong `/BC` keeps the fill).
    fn mk(
        &self,
        reads: &mut dyn Resolve,
        opacities: Opacities,
    ) -> Result<Option<OwnDrawing>, Error> {
        let (background, border) = (self.paint(reads, b"BG")?, self.paint(reads, b"BC")?);
        if matches!(background, Paint::Wrong) {
            return Ok(self.halted(Vec::new(), b"BG"));
        }
        let [l, b, r, t] = self.rect;
        let mut text = Text::default();
        if let Paint::Set(color) = &background {
            text.color(color, false)
                .nums(&[l, b, r - l, t - b])
                .op("re f");
        }
        if matches!(border, Paint::Wrong) {
            return Ok(self.halted(text.piece(opacities.fill).into_iter().collect(), b"BC"));
        }
        let mut pieces = Vec::new();
        if opacities.faded() {
            pieces.extend(std::mem::take(&mut text).piece(opacities.fill));
        }
        if let Paint::Set(color) = &border {
            text.color(color, true)
                .op("1 w")
                .nums(&[l, b, r - l, t - b])
                .op("re S");
        }
        pieces.extend(text.piece(opacities.stroke));
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }
}

/// The `/AcroForm` entry of the catalog of `doc` as a value, a reference not resolved, for the
/// font lookup of own appearance text only (the `/DA` font is first looked up in `/AcroForm /DR
/// /Font`, ISO 32000-2 12.7.4.3): its direct dictionaries are values of the catalog, so a font
/// dictionary that lies directly in them can be loaded. `None`: no such entry, or a catalog
/// without a trailer `/Root` of its own.
pub fn own_form(doc: &crate::Document) -> Result<Option<Value>, Error> {
    let Some(root) = doc.store.root() else {
        return Ok(None);
    };
    Ok(doc
        .value(root)?
        .and_then(|catalog| catalog.key(b"AcroForm")))
}

mod highlight;
mod text;

pub use text::{OWN_FREETEXT_ROTATE, OwnField};

#[cfg(test)]
pub(super) mod tests;
