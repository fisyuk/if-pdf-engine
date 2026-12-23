//! The own appearance gs draws for a print annotation without `/AP` (brief S1-171 P1, D1–D4):
//! pieces of content text that the render runs as it runs the border of a `Link`
//! ([`super::LinkBorder::content`]), each in the initial graphics state with the page resources.
//! The text of every subtype is the twin content of `docs/research/29` §1.6 that gs 10.08 draws
//! the annotation equal to (measure `s1171_twins`; its generator
//! `docs/tasks/S1-171/method/s1171_twins_gen.py` writes the same text). Numbers are written in
//! Rust `{}` form, with no exponent.
use std::cell::Cell;
use std::fmt::Write as _;

use ifpdf_cos::{Error, ErrorKind, Object};

use super::Annotation;
use super::border::{
    BorderNote, Dash, Key, LinkView, Resolve, Styles, dash_of, number, numbers_of, read,
};
use crate::value::Value;

/// The `pdf.gs_reading` notes of a drawn own appearance (brief S1-171, D2): ISO 32000-2 Table 166
/// requires `/AP` for the subtype (not for a `/Rect` of zero width and height); gs 10.08 draws its
/// own appearance, silently (measure `s1171_twins`).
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
/// 14 gs draws (brief S1-179 P2, D7; measure `s1179_p2`, `st_unk`): gs warns, draws nothing and
/// never stops on it. Given as [`OwnAppearance::Empty`] with the note.
pub const OWN_STAMP_UNKNOWN: &str = "Stamp without /AP (ISO 32000-2 Table 166: required) of a /Name outside Table 184: nothing drawn";

/// The `pdf.gs_reading` note of a `Polygon` without `/AP` with `/Path` and without `/Vertices`
/// (brief S1-179 P2, D7; measure `s1179_p2`, `path_pg`): gs draws nothing, silently. Given as
/// [`OwnAppearance::Empty`] with the note.
pub const OWN_POLYGON_PATH: &str = "Polygon without /AP (ISO 32000-2 Table 166: required) with /Path and no /Vertices: nothing drawn";

/// The drawn `pdf.gs_repair` note of a `Stamp` without `/AP` (S1-171 P2, E3; A66): gs reports
/// "BT found inside a text block" for its caption and never stops on it.
pub const OWN_STAMP: &str =
    "Stamp without /AP (ISO 32000-2 Table 166: required): its caption drawn";

/// The `pdf.gs_reading` notes of a line ending's `/IC` of a wrong form (S1-171 P2, E11; A64): an
/// ending that fills first is not drawn, `ClosedArrow` without its fill, silently as gs does.
pub const OWN_LINE_IC: &str = "Line /IC not 0, 1, 3 or 4 numbers (ISO 32000-2 Table 178): the endings drawn without their fill";
pub const OWN_POLYLINE_IC: &str = "PolyLine /IC not 0, 1, 3 or 4 numbers (ISO 32000-2 Table 181): the endings drawn without their fill";
pub const OWN_FREETEXT_IC: &str = "FreeText /IC not 0, 1, 3 or 4 numbers (ISO 32000-2 Table 177): the callout ending drawn without its fill";

/// The `pdf.gs_reading` note of a `FreeText` callout `/LE` array (S1-171 P2, E5; A61): ISO
/// 32000-2 Table 177 types `LE` a name; gs draws the first item.
pub const OWN_FREETEXT_LE: &str =
    "FreeText /LE an array (ISO 32000-2 Table 177: a name): its first name drawn";

/// The `pdf.by_standard` note of a widget `/Q 2` (brief S1-179 P2, D8; measure `s1179_p2`,
/// `wd_q2`).
pub const OWN_WIDGET_Q2: &str =
    "Widget /Q 2 right-justified by ISO 32000-2 Table 228 at x1 - 2 - the advance";

/// The `pdf.gs_reading` note of a `PolyLine` `/LE` that is one name (brief S1-179 P2, D8;
/// measure `s1179_p2`, `le1_pl` against `/LE [/Circle /None]`).
pub const OWN_POLYLINE_LE: &str = "PolyLine /LE a name (ISO 32000-2 Table 181: an array): its ending drawn at the first point only";

/// The `pdf.gs_repair` note of an open `Popup` whose source dictionary is the page (S1-171 P2,
/// E8; A65): gs draws the window and its frame, then ends the annotation with an error.
pub const OWN_POPUP_PAGE: &str = "Popup without /AP whose /Parent is absent and /P a page: the window drawn, then the annotation ends (the page /Contents is not a string)";

/// The drawn-then-stop `pdf.gs_repair` text of a colour key of a wrong form (S1-171 P2, E11;
/// `docs/research/29` §1.6.18): what the subtype drew before the key stays, then gs ends the
/// annotation with an error, a stop under `-dPDFSTOPONERROR`.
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

/// The drawn-then-stop `pdf.gs_repair` text of a key of a wrong type (brief S1-179 P2, D6; measures
/// `s1179_p2`, `s1179_p2b`): what the subtype drew before the key stays, then gs ends the
/// annotation with an error, a stop under `-dPDFSTOPONERROR`.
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
/// any subtype (brief S1-308 P1, D14, D16; measures `s308_loop`, `s308_kinds`): `/CA`, all drawn
/// opaque (9); `/ca` on a drawing without a fill under the opacity, all drawn (10), and on one
/// with it, drawn up to the first such fill (11).
pub const OWN_STOP: [&str; 12] = [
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
];

/// The `pdf.by_standard` note of `/ca` null, or a valid `/ca` beside a null `/CA`, on a drawing
/// with a fill under the opacity (brief S1-308 P1, D13; measures `s308_loop`, `s308_kinds`): gs
/// draws nothing at the first and draws opaque at the second.
pub const OWN_NULL_ALPHA: &str =
    "annotation without /AP: a null /CA or /ca is an absent key (ISO 32000-2 7.3.7)";

/// The `pdf.by_standard` note of a `FreeText` `/RD` whose top and bottom differ (brief S1-179 P2,
/// D8): ISO 32000-2 Table 177 orders it left, top, right, bottom; gs 10.08 reads left, bottom,
/// right, top (measure `s1179_p2`, `rd_ft_gs` `eq`, `rd_ft_std` `ne`).
pub const OWN_FREETEXT_RD_ORDER: &str =
    "/RD read as [left top right bottom] (ISO 32000-2 Table 177)";

/// The `pdf.by_standard` note of a `Square` or `Circle` `/RD` whose top and bottom differ (brief
/// S1-171, D3): ISO 32000-2 Table 180 orders it left, top, right, bottom; gs 10.08 reads left,
/// bottom, right, top (measure `s1171_twins`, `sq_rd_asym`, `p0_ci_rd_asym`).
pub const OWN_RD_ORDER: &str = "/RD read as [left top right bottom] (ISO 32000-2 Table 180)";

/// The drawn `pdf.gs_repair` note of a `FreeText` whose `/DA` holds a token that is no content
/// operator (brief S1-171, D2 (d); measure `s1171_twins`, `ft_da_bad`, `ft_da_bad_c`,
/// `ft_da_bad_b1`: gs reports it and draws the rest).
pub const OWN_FREETEXT_DA: &str = "FreeText /DA: unknown operator, skipped";

/// The drawn `pdf.gs_repair` notes of a `/DA` font not found (brief S1-171, D2 (d), (e); measure
/// `s1171_twins`, `ft_da_ok_b0c`, `wd_tx_nov`, `p0_wd_ch`: gs reports it, draws the appearance and
/// does not stop under `-dPDFSTOPONERROR`).
pub const OWN_FREETEXT_FONT: &str = "FreeText without /AP: font of /DA not found, drawn";
pub const OWN_WIDGET_FONT: &str = "Widget without /AP: font of /DA not found, drawn";

/// The largest text size of an own appearance drawn in any font (S1-179 P1, D3, coordinator
/// decision P1 (1)): the render device's h of "Hy" equals the gs gauge in every face measured up to
/// 45 pt (Helvetica, measure `s1179_p1`; Times-Bold and Courier, `s1179_p1c`); between 48 and 55 pt
/// nine of the eleven gauges measured differ by one 720 ppi pixel (`s1179_p1c`), so a size above
/// 45 and below the first of [`OWN_TEXT_MAP_FONT_SIZES`] is not drawn here.
pub const OWN_TEXT_MAX_SIZE: f64 = 45.0;

/// The sizes, both included, at which an own appearance text is drawn by the outline gauge (S1-179
/// P1, D3 outcome A, coordinator decision P1 (1)): only in a non-embedded font whose name the
/// engine's font map holds, which the run decides; elsewhere up to [`OWN_TEXT_MAX_SIZE`]. Every gs
/// gauge measured from 58 to 97 pt (Helvetica, Times-Bold, Courier; measures `s1179_p1`,
/// `s1179_p1b`, `s1179_p1c`) equals the device's; from 97.25 pt gs places the text at h 0
/// (`s1179_p1`), not drawn here.
pub const OWN_TEXT_MAP_FONT_SIZES: [f64; 2] = [58.0, 97.0];

/// The largest text size of a widget whose `/DA` sets a `Tz` other than 100 that is drawn (S1-179
/// P1, D3): the gauges of S1-171 P2, the only ones measured with `Tz`.
pub const OWN_TEXT_TZ_MAX_SIZE: f64 = 30.0;

/// Whether an own appearance text of `size` is drawn by the model's limits: up to
/// [`OWN_TEXT_MAX_SIZE`], or within [`OWN_TEXT_MAP_FONT_SIZES`] (the run then checks the font).
pub(crate) fn own_text_size_drawn(size: f64) -> bool {
    let [low, high] = OWN_TEXT_MAP_FONT_SIZES;
    size.is_finite() && (size <= OWN_TEXT_MAX_SIZE || (low..=high).contains(&size))
}

/// The arm of the `Circle` ellipse (`docs/research/29` §1.6.4: 0.55228475 − 0.00045).
const CIRCLE_ARM: f64 = 0.551_834_75;
/// The arm of the `Circle` line ending (`docs/research/29` §1.6.5).
const ENDING_ARM: f64 = 0.552_284_7;
/// The teeth of every `Squiggly` quadrilateral of one annotation together: more is not drawn here,
/// so that a tiny height cannot make the text grow without bound.
const MAX_TEETH: f64 = 100_000.0;

/// One piece of an own appearance: a content text that starts with `q` and ends with `Q`, and
/// the opacity set on the initial graphics state for fill and stroke alike.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnPiece {
    /// Empty for [`OwnKind::Text`] and [`OwnKind::Field`].
    pub text: String,
    pub opacity: Option<f64>,
    pub kind: OwnKind,
}

/// How the run executes a piece (S1-171 P2, E1; `design.md`, "New answers of the builder").
#[derive(Clone, Debug, PartialEq)]
pub enum OwnKind {
    /// The content text as it is.
    Plain,
    /// The content text inside a transparency group, non-isolated, non-knockout, opacity 1,
    /// `bbox` `[l b r t]` holding its contour, the blend mode Multiply in its initial state;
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

/// Where the run places the lines of a text piece (`design.md`, "Text piece: model → run").
#[derive(Clone, Debug, PartialEq)]
pub enum OwnLayout {
    /// One line of a widget in the field `[x0 y0 x1 y1]`: x = x0 + 2, or centred when `centred`
    /// (`/Q 1`); y = y0 + (height − h)/2 + (h + 6)/10.
    Line { field: [f64; 4], centred: bool },
    /// One line of a widget `/Q 2` in the field `[x0 y0 x1 y1]` (brief S1-179 P2, D8; ISO 32000-2
    /// Table 228, right-justified): x = x1 − 2 − the advance, the mirror of `/Q 0`; y as
    /// [`OwnLayout::Line`].
    Right { field: [f64; 4] },
    /// `/Contents` in the field `[x0 y0 x1 y1]`: the first baseline y1 − h at x0, the line step
    /// h, wrapped by bytes, CR or LF a new line.
    Formatted { field: [f64; 4] },
    /// The `Popup` title: x = `x0` + (`width` − advance)/2, baseline `y`.
    Title { x0: f64, width: f64, y: f64 },
    /// One `Stamp` caption line: x = 95 − W/2, baseline `y`; shown in gray 0.75 at
    /// (x + 1, y − 1), then in the colour at (x, y), each its own text object.
    Caption { y: f64 },
}

/// A text piece: what the model knows without fonts (`design.md`, "Text piece: model → run").
#[derive(Clone, Debug, PartialEq)]
pub struct OwnText {
    pub font: OwnTextFont,
    pub size: f64,
    /// 1, 3 or 4 numbers: `g`, `rg` or `k`; `None`: the initial black.
    pub color: Option<Vec<f64>>,
    /// The kept state operators with their operand (`Tz`, `Tc`, `Tw` of a widget `/DA`), in order.
    pub state: Vec<(f64, &'static str)>,
    /// Content operators before the colour (`cm` of a `FreeText` `/Rotate` or a `Stamp`).
    pub prefix: String,
    pub layout: OwnLayout,
    pub bytes: Vec<u8>,
}

/// The `/DA` font the drawing names, looked up by the caller as a widget's `/DA` font is
/// (`docs/research/29` §1.6.16); not found, the drawn `pdf.gs_repair` note `missing` replaces the
/// drawing's note.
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
    /// Not drawn here: the caller's answer before brief S1-171.
    Other,
    /// The pieces drawn (none at all for some), then the `pdf.gs_repair` note of the text, a stop
    /// under `-dPDFSTOPONERROR`, else drawn (S1-171 P2, E1: E8 and E11). Under a switched-off
    /// `/OC` it is not drawn and gives no note, as [`OwnAppearance::Stop`].
    Halted(OwnDrawing, &'static str),
}

impl Annotation {
    /// The own appearance gs draws for this annotation without `/AP` (brief S1-171, D1–D4;
    /// `docs/research/29` §1.6). A `Link` is answered by [`Annotation::link_view`], and where it
    /// answers [`LinkView::Other`] by the shapes of D4. The other subtypes of D2 are drawn in the
    /// shapes measured equal to their twins; every other shape, a subtype outside D2, or an
    /// annotation with `/IT` outside a `FreeText` callout and a `Line` or `/Path` outside a
    /// `Polygon`, a `PolyLine`, an `Ink` and a `Square`, is [`OwnAppearance::Other`]. `NoRotate`
    /// on a rotated page and `/BM` are not read here: the render turns and blends the pieces
    /// (brief S1-280 P3, M5). A key
    /// of a wrong type gs stops on is [`OwnAppearance::Halted`] with a text of [`OWN_STOP`] (brief
    /// S1-179 P2, D6).
    pub fn own_appearance(&self, reads: &mut dyn Resolve) -> Result<OwnAppearance, Error> {
        self.own_appearance_read(reads, false)
    }

    /// [`Annotation::own_appearance`] in the standard reading (`gs` false) or the gs reading
    /// (`gs` true; the render's gs mode): a `Link` without `/AP` with `/BS /S` of `/B`, `/I`, `/U`
    /// or `/Border` corner radii is drawn by its style (brief S1-280 P3, M5; coordinator ruling
    /// 2): `/U` one line along the bottom of `/Rect` and the radii the rounded frame in the
    /// standard reading, the solid frame in the gs reading; `/B` and `/I` the solid frame in both
    /// (`Annotation::link_styled`).
    pub fn own_appearance_read(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
    ) -> Result<OwnAppearance, Error> {
        Ok(self.own_appearance_noted(reads, gs)?.0)
    }

    /// [`Annotation::own_appearance_read`] with the note given beside the drawing's own:
    /// [`OWN_NULL_ALPHA`] (brief S1-308 P1, D13).
    pub fn own_appearance_noted(
        &self,
        reads: &mut dyn Resolve,
        gs: bool,
    ) -> Result<(OwnAppearance, Option<BorderNote>), Error> {
        let reader = Reader {
            value: &self.value,
            rect: self
                .rect
                .map(|rect| [rect.left, rect.bottom, rect.right, rect.top])
                .unwrap_or_default(),
            subtype: self.subtype.as_bytes(),
            halt: Cell::new(None),
            empty: Cell::new(false),
            fills: Cell::new(false),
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
        let noted = matches!(own, OwnAppearance::Drawn(_) | OwnAppearance::Halted(..))
            && reader.fills.get()
            && reader.null_alpha(reads)?;
        let note = noted.then_some(BorderNote {
            code: "pdf.by_standard",
            text: OWN_NULL_ALPHA,
        });
        Ok((own, note))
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
                        opacity: None,
                        kind: OwnKind::Plain,
                    }],
                    note,
                    font: None,
                }),
                LinkView::Stop => OwnAppearance::Stop(stop),
                LinkView::Other => OwnAppearance::Other,
            });
        }
        let value = &self.value;
        let Some(rect) = self.rect else {
            return Ok(OwnAppearance::Other);
        };
        // `/IT` is read only on a `FreeText` with `/CL` (P2 E5); a `Line` draws as without it
        // (brief S1-280 P3, M5: gs draws `/IT /LineArrow` and `/LineDimension` as the `Line`
        // without `/IT`, measure `m5_other2`, `ln_it`, `ln_it_dim`; Table 178 names an intent,
        // not a look).
        let it_read = (subtype == b"FreeText" && value.key(b"CL").is_some()) || subtype == b"Line";
        // Brief S1-179 P2, D5: `/BE` is not read (`be_*`), nor `/Path` on a `Polygon` (`path_pg_v`;
        // without `/Vertices`, D7); a `PolyLine` and an `Ink` read it (D6, D8). A `Square` draws as
        // without it (brief S1-280 P3, M5: not a `Square` key, ISO 32000-2 Table 180; gs draws it
        // so, measure `m5_other2`, `sq_path`). `NoRotate` on a turned page and `/BM` are the
        // render's: it turns and blends the pieces (brief S1-280 P3, M5; §12.5.3, Table 166).
        if (value.key(b"Path").is_some()
            && !matches!(subtype, b"Polygon" | b"PolyLine" | b"Ink" | b"Square"))
            || (value.key(b"IT").is_some() && !it_read)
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
        let Some(mut drawing) = drawing else {
            return Ok(OwnAppearance::Other);
        };
        if let Some(text) = reader.halt.get() {
            return Ok(OwnAppearance::Halted(drawing, text));
        }
        if reader.empty.get() {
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

/// A colour key read: `None` is not drawn here.
enum Paint {
    /// Absent or `[]`: that part is not drawn.
    Not,
    /// 1, 3 or 4 numbers.
    Set(Vec<f64>),
    /// 2 or 5 and more numbers, a value that is not an array, an array with an item that is not
    /// a number and not null (`docs/research/29` §1.6.18; P2 E11).
    Wrong,
}

/// The reading of one annotation dictionary.
struct Reader<'v> {
    value: &'v Value,
    /// The normalised `/Rect` `[l b r t]`.
    rect: [f64; 4],
    /// The subtype.
    subtype: &'v [u8],
    /// Set by a reader whose drawing ends in a stop (P2 E1): [`OwnAppearance::Halted`].
    halt: Cell<Option<&'static str>>,
    /// Set by a reader with nothing to draw (P2 E9, E10): [`OwnAppearance::Empty`].
    empty: Cell<bool>,
    /// Set by a reader whose drawing has a fill under the opacity of `/CA`, `/ca` (brief S1-308
    /// P1, D13).
    fills: Cell<bool>,
}

/// What `/CA`, else `/ca`, says (`docs/research/29` §1.6.3; brief S1-308 P1, D13, D14).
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

    /// The ellipse of `docs/research/29` §1.6.4: from (cx − a, cy) four curves through
    /// (cx, cy + b), (cx + a, cy), (cx, cy − b), (cx − a, cy), arms k·a and k·b, not closed.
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

    /// `1 0 0 1 x y cm cos sin −sin cos 0 0 cm` (`docs/research/29` §1.6.5).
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

/// A line ending of `docs/research/29` §1.6.5 at the origin, the x axis along the line; `fill` the
/// `/IC` colour.
/// The polyline of a `PolyLine` written as one more subpath before every paint of its endings
/// (P2 E12; measure `s1171_p2`, `g_pl_le`; `s1171_p2_twins`, `pl_le*`): its page points and the
/// matrix from the ending's space to the page.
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
        let [a, b, c, d, e, f] = self.m;
        let det = a * d - b * c;
        let local: Vec<f64> = self
            .points
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[x, y]| {
                let (x, y) = (x - e, y - f);
                [(d * x - c * y) / det, (-b * x + a * y) / det]
            })
            .collect();
        text.path(&local);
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

/// The parts of a line ending written (brief S1-179 P2, D8: a `Line` ending fill under `/CA` is
/// a piece of its own).
#[derive(Clone, Copy, PartialEq)]
enum Part {
    All,
    Stroke,
    Fill,
}

fn ending(text: &mut Text, name: &[u8], w: f64, fill: Fill<'_>, extra: Option<Extra<'_>>) {
    ending_part(text, name, w, fill, extra, Part::All);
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

/// What a `/DA` string holds (brief S1-171, D2 (d); P2 E4).
#[derive(Default)]
struct Da {
    /// A token that is no content operator (gs skips it with a message).
    unknown: bool,
    /// A content operator outside `Tf`, `g`, `rg`, `k`, `G`, `RG`, `K`, `Tc`, `Tw`, `Tz`, `TL`,
    /// `Ts`, `Tr`, more than one `Tf`, a `Tf` font operand that is not a name, or a fill colour
    /// operator with other operands than 1, 3 or 4 numbers (unmeasured: not drawn here).
    other: bool,
    /// The operands of the last `g`, `rg` or `k`: the colour T of the border, the callout and
    /// the text (`docs/research/29` §1.6.12 step 4).
    fill: Option<Vec<f64>>,
    font: Option<Vec<u8>>,
    /// The size operand of `Tf`, and whether its token is exactly `0` (P2 E7).
    size: Option<(f64, bool)>,
    /// `Tz`, `Tc`, `Tw`, `TL`, `Ts`, `Tr` with one number each, in order (P2 E7; brief S1-179
    /// P2, D8).
    state: Vec<(f64, &'static str)>,
    /// A `Tf` whose font operand is a string (brief S1-179 P2, D5: a `FreeText` reads it as no
    /// `Tf`, `ft_da_tfstr`).
    font_string: bool,
    /// A `Tc`, `Tw`, `Tz`, `TL`, `Ts` or `Tr` (P2 E4: with text not drawn here).
    text_state: bool,
    /// The operands of one `cm` of a `FreeText` (brief S1-179 P2, D8, `ft_da_cm_t`).
    cm: Option<Vec<f64>>,
    /// A `Tz`, `Tc`, `Tw`, `TL`, `Ts`, `Tr` of other operands than one number (P2 E7).
    line_other: bool,
}

/// The `/DA` operators of a `FreeText` drawn (P2 E4); `G`, `RG`, `K` have no effect (A60).
const DA_OPERATORS: [&[u8]; 13] = [
    b"Tf", b"g", b"rg", b"k", b"G", b"RG", b"K", b"Tc", b"Tw", b"Tz", b"TL", b"Ts", b"Tr",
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
/// (not measured). With `cs`, one `cm` of six numbers is kept. The operators of `ignored` are read as absent, with their operands (brief
/// S1-179 P2, D5: gs does not read them, `ft_da_w`, `ft_da_d`, `ft_da_cap`, `ft_da_join`,
/// `wd_da_w`, `ft_da_join_cl`); with `cs`, a `cs` of `/DeviceGray`, `/DeviceRGB`, `/DeviceCMYK`
/// then `sc` or `scn` of 1, 3, 4 numbers is read as `g`, `rg`, `k` (`ft_da_cs`). Of two `Tf`, the
/// last (`ft_da_2tf`, `wd_da_2tf`).
fn da_scan(bytes: &[u8], ignored: &[&[u8]], cs: bool) -> Option<Da> {
    let tokens: Vec<&[u8]> = bytes
        .split(|byte| matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' '))
        .filter(|token| !token.is_empty())
        .collect();
    let mut da = Da::default();
    let mut space: Option<usize> = None;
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
            operands.clear();
            continue;
        }
        let device = cs && matches!(*token, b"cs" | b"sc" | b"scn" | b"cm");
        if !DA_OPERATORS.contains(token) && !device {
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
            b"cs" if device => {
                space = match operands.as_slice() {
                    [b"/DeviceGray"] => Some(1),
                    [b"/DeviceRGB"] => Some(3),
                    [b"/DeviceCMYK"] => Some(4),
                    _ => {
                        da.other = true;
                        None
                    }
                };
            }
            b"cm" if device => {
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
            b"sc" | b"scn" if device => {
                let values: Option<Vec<f64>> = operands
                    .iter()
                    .map(|operand| {
                        std::str::from_utf8(operand)
                            .ok()
                            .and_then(|text| text.parse::<f64>().ok())
                    })
                    .collect();
                match (values, space) {
                    (Some(values), Some(count)) if values.len() == count => da.fill = Some(values),
                    _ => da.other = true,
                }
            }
            op @ (b"Tz" | b"Tc" | b"Tw" | b"TL" | b"Ts" | b"Tr") => {
                // Brief S1-179 P2, D8 (`ft_da_tc_t`, `wd_da_ts_t`): all six kept.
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
                    Some(values) if values.len() == wanted => da.fill = Some(values),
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
    Some(da)
}

/// Whether a colour value that is not an array of numbers is of the wrong form of
/// `docs/research/29` §1.6.18: not an array, or an array whose items are numbers or values that
/// are not null, one at least not a number. Null, or an array with a null or missing item: no.
fn wrong_form(reads: &mut dyn Resolve, found: &Value) -> Result<bool, Error> {
    let Some(Object::Array(items)) = found.object() else {
        return Ok(!matches!(found.object(), Some(Object::Null)) || found.stream().is_some());
    };
    for index in 0..items.len() {
        let item = match found.item(index) {
            Some(item) => reads.resolve(item)?,
            None => None,
        };
        match item.as_ref().and_then(Value::object) {
            None | Some(Object::Null) => return Ok(false),
            _ => {}
        }
    }
    Ok(true)
}

impl Reader<'_> {
    fn key(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Key, Error> {
        read(reads, self.value, key)
    }

    /// A colour key (`docs/research/29` §1.6.2): absent or `[]` not drawn, 1, 3 or 4 numbers;
    /// any other value, null included, `None`.
    fn paint(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Option<Paint>, Error> {
        Ok(match self.key(reads, key)? {
            Key::Absent => Some(Paint::Not),
            Key::Null => None,
            Key::Found(found) => match numbers_of(reads, &found)? {
                Some(numbers) if numbers.is_empty() => Some(Paint::Not),
                Some(numbers) if matches!(numbers.len(), 1 | 3 | 4) => Some(Paint::Set(numbers)),
                Some(_) => Some(Paint::Wrong),
                None => wrong_form(reads, &found)?.then_some(Paint::Wrong),
            },
        })
    }

    /// The drawing so far, then the stop of the wrong colour `key` (P2 E11).
    fn halted(&self, pieces: Vec<OwnPiece>, key: &[u8]) -> Option<OwnDrawing> {
        self.halt.set(Some(wrong_text(self.subtype, key)));
        Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        })
    }

    /// The drawing so far, then the stop of the key of [`OWN_STOP`] `index` (brief S1-179 P2,
    /// D6).
    fn stopped(&self, pieces: Vec<OwnPiece>, index: usize) -> Option<OwnDrawing> {
        self.halt
            .set(Some(OWN_STOP.get(index).copied().unwrap_or_default()));
        Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        })
    }

    /// Nothing drawn, silently: [`OwnAppearance::Empty`] (brief S1-179 P2, D5: `/C []` on `Ink`
    /// and the markup subtypes).
    fn nothing(&self) -> Option<OwnDrawing> {
        self.empty.set(true);
        Some(OwnDrawing {
            pieces: Vec::new(),
            note: None,
            font: None,
        })
    }

    /// The width and dash of the border (`docs/research/29` §1.6.2, design "Common reading"):
    /// `/BS` a dictionary, `/W` (absent: 1), with `/S /D` the dash `/D` (absent: `[3]`), any other
    /// `/S` name solid; else `/Border [0 0 w dash]` of 3 or 4 items; neither: 1, solid. Any other
    /// shape, a null key, a width that is not a finite number or a dash that is not usable: `None`.
    fn style(&self, reads: &mut dyn Resolve) -> Result<Option<(f64, Vec<f64>)>, Error> {
        match self.key(reads, b"BS")? {
            Key::Null => return Ok(None),
            Key::Found(style) => {
                if style.stream().is_some() || style.dict().is_none() {
                    return Ok(None);
                }
                let width = match read(reads, &style, b"W")? {
                    Key::Absent => Some(1.0),
                    Key::Null => None,
                    Key::Found(width) => width.object().and_then(number),
                };
                let dash = match read(reads, &style, b"S")? {
                    Key::Absent => Some(Vec::new()),
                    Key::Null => None,
                    Key::Found(kind) => match kind.object() {
                        Some(Object::Name(name)) if name.as_bytes() == b"D" => {
                            match style.key(b"D") {
                                None => Some(vec![3.0]),
                                Some(dash) => match dash_of(reads, dash)? {
                                    Dash::Usable(dash) => Some(dash),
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
            Key::Null => return Ok(None),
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
                Dash::Usable(dash) => dash,
                _ => return Ok(None),
            },
        };
        Ok(Some((width, dash)))
    }

    /// The one reading of `/CA` and `/ca` (brief S1-308 P1, D13, D14). A broken object that does
    /// not loop is the error of the read.
    fn alpha(&self, reads: &mut dyn Resolve) -> Result<Alpha, Error> {
        let mut past_null = false;
        for key in [b"CA".as_slice(), b"ca"] {
            match self.key(reads, key) {
                Ok(Key::Absent) => {}
                Ok(Key::Null) => past_null = true,
                Ok(Key::Found(value)) => return Ok(Alpha::Found { value, past_null }),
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
        match (self.key(reads, key), self.value.key(key)) {
            (Err(error), Some(raw)) if error.kind == ErrorKind::Malformed => reads.loops(&raw),
            (Err(error), _) if error.kind != ErrorKind::Malformed => Err(error),
            _ => Ok(false),
        }
    }

    /// `/CA`, else `/ca` (`docs/research/29` §1.6.3): a number in [0, 1]; neither, or one that
    /// loops: `Some(None)`; any other value: `None`.
    fn opacity(&self, reads: &mut dyn Resolve) -> Result<Option<Option<f64>>, Error> {
        Ok(match self.alpha(reads)? {
            Alpha::Absent | Alpha::Loop(_) => Some(None),
            Alpha::Found { value, .. } => value
                .object()
                .and_then(number)
                .filter(|alpha| (0.0..=1.0).contains(alpha))
                .map(|alpha| (alpha < 1.0).then_some(alpha)),
        })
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

    /// The finished `drawing` of an annotation whose `key` loops (brief S1-308 P1, D14): what gs
    /// draws, then its error, a stop under `-dPDFSTOPONERROR`. A `Popup` is not measured.
    fn past_loop(&self, mut drawing: OwnDrawing, key: &[u8]) -> OwnAppearance {
        if self.subtype == b"Popup" {
            return OwnAppearance::Other;
        }
        let index = match (key, self.fills.get()) {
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
            Alpha::Found {
                past_null: true, ..
            } => matches!(self.opacity(reads)?, Some(Some(_))),
            Alpha::Found { .. } | Alpha::Loop(_) => false,
        })
    }

    /// The `/Path` of a `PolyLine` or `Ink` (`docs/research/29` §1.6.6): two items at least, the
    /// first of 2 finite numbers, the others of 2 or, when `curves`, 6.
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
            items.push(numbers);
        }
        Ok(Some(items))
    }

    /// Whether `/CA` or `/ca` has a value, a broken object that does not loop included.
    fn has_opacity(&self, reads: &mut dyn Resolve) -> Result<bool, Error> {
        match self.alpha(reads) {
            Ok(alpha) => Ok(matches!(alpha, Alpha::Found { .. })),
            Err(error) if error.kind == ErrorKind::Malformed => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// The numbers of the array `key`, an even count of at least 4.
    fn points(&self, reads: &mut dyn Resolve, key: &[u8]) -> Result<Option<Vec<f64>>, Error> {
        let Key::Found(found) = self.key(reads, key)? else {
            return Ok(None);
        };
        Ok(numbers_of(reads, &found)?
            .filter(|points| points.len() >= 4 && points.len() % 2 == 0)
            .filter(|points| points.iter().all(|point| point.is_finite())))
    }

    /// `/Rect` reduced by `/RD` read as ISO 32000-2 Table 180 orders it, left, top, right, bottom
    /// (brief S1-171, D3), with the note when top and bottom differ; no `/RD`: `/Rect`. Values
    /// negative, or sums not below the side: `None`.
    fn inner(&self, reads: &mut dyn Resolve) -> Result<Option<Inner>, Error> {
        let [l, b, r, t] = self.rect;
        let found = match self.key(reads, b"RD")? {
            Key::Absent => return Ok(Some((self.rect, None))),
            Key::Null => return Ok(None),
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

    /// `Square` and `Circle` (`docs/research/29` §1.6.4, design "Content by subtype").
    fn shape(&self, reads: &mut dyn Resolve, circle: bool) -> Result<Option<OwnDrawing>, Error> {
        let (Some(fill), Some(stroke), Some((w, dash)), Some((inner, note)), Some(opacity)) = (
            self.paint(reads, b"IC")?,
            self.paint(reads, b"C")?,
            self.style(reads)?,
            self.inner(reads)?,
            self.opacity(reads)?,
        ) else {
            return Ok(None);
        };
        // Brief S1-179 P2, D5: `/IC []` is read as absent (`ic_e_sq_n`).
        // P2 E11 (§1.6.18): a wrong `/IC` draws nothing; a wrong `/C` keeps the fill.
        if matches!(fill, Paint::Wrong) {
            return Ok(self.halted(Vec::new(), b"IC"));
        }
        self.fills.set(matches!(fill, Paint::Set(_)));
        let wrong = matches!(stroke, Paint::Wrong);
        if wrong && w <= 0.0 {
            return Ok(None);
        }
        let stroke = match stroke {
            Paint::Set(color) if w > 0.0 => Some(color),
            _ => None,
        };
        let [l, b, r, t] = inner;
        let mut pieces = Vec::new();
        if circle {
            let (cx, cy, a, bb) = ((l + r) / 2.0, (b + t) / 2.0, (r - l) / 2.0, (t - b) / 2.0);
            let mut first = Text::default();
            if let Paint::Set(fill) = &fill {
                first
                    .color(fill, false)
                    .ellipse(cx, cy, a, bb, CIRCLE_ARM)
                    .op("f");
            }
            // The opacity is on the fill only (§1.6.3, `ci_ca`): the border is its own piece.
            let mut second = Text::default();
            if let Some(color) = &stroke {
                let text = if opacity.is_some() {
                    &mut second
                } else {
                    &mut first
                };
                text.color(color, true)
                    .nums(&[w])
                    .op("w")
                    .dash(&dash)
                    .ellipse(cx, cy, a, bb, CIRCLE_ARM)
                    .op("S");
            }
            pieces.extend(first.piece(opacity));
            pieces.extend(second.piece(None));
        } else {
            let mut text = Text::default();
            let opacity = match &fill {
                Paint::Set(fill) => {
                    text.color(fill, false)
                        .nums(&[l, b, r - l, t - b])
                        .op("re f");
                    if let Some(color) = &stroke {
                        text.color(color, true)
                            .nums(&[w])
                            .op("w")
                            .dash(&dash)
                            .nums(&[l + w / 2.0, b + w / 2.0, r - l - w, t - b - w])
                            .op("re S");
                    }
                    opacity
                }
                // Without `/IC` the border is by contour and `/CA` is not read (`p0_sq_ca_noic`).
                Paint::Not => {
                    if let Some(color) = &stroke {
                        text.color(color, true)
                            .nums(&[w])
                            .op("w")
                            .dash(&dash)
                            .nums(&[l, b, r - l, t - b])
                            .op("re S");
                    }
                    None
                }
                Paint::Wrong => None,
            };
            pieces.extend(text.piece(opacity));
        }
        if wrong {
            return Ok(self.halted(pieces, b"C"));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note,
            font: None,
        }))
    }

    /// `Polygon` (`docs/research/29` §1.6.4): the `/IC` fill, then the `/C` border of the closed
    /// path; `/CA` on both with `/IC`, unread without.
    fn polygon(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // Brief S1-179 P2, D7 (`path_pg`): `/Path` without `/Vertices`, nothing, a note.
        if self.value.key(b"Vertices").is_none() && self.value.key(b"Path").is_some() {
            self.empty.set(true);
            return Ok(Some(OwnDrawing {
                pieces: Vec::new(),
                note: Some(BorderNote {
                    code: "pdf.gs_reading",
                    text: OWN_POLYGON_PATH,
                }),
                font: None,
            }));
        }
        let (Some(points), Some(fill), Some(stroke), Some((w, dash)), Some(opacity)) = (
            self.points(reads, b"Vertices")?,
            self.paint(reads, b"IC")?,
            self.paint(reads, b"C")?,
            self.style(reads)?,
            self.opacity(reads)?,
        ) else {
            return Ok(None);
        };
        // Brief S1-179 P2, D5: `/RD` (`rd_pg`) and `/IC []` (`ic_e_pg_n`) are read as absent; D9
        // (measure `s1179_p2b`, `pg_ic_out_c`): a vertex outside `/Rect` is drawn unclipped.
        if matches!(fill, Paint::Wrong) {
            return Ok(self.halted(Vec::new(), b"IC"));
        }
        self.fills.set(matches!(fill, Paint::Set(_)));
        let wrong = matches!(stroke, Paint::Wrong);
        if wrong && w <= 0.0 {
            return Ok(None);
        }
        let mut text = Text::default();
        if let Paint::Set(fill) = &fill {
            text.color(fill, false).path(&points).op("h f");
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
        let opacity = match fill {
            Paint::Set(_) => opacity,
            _ => None,
        };
        let pieces = text.piece(opacity).into_iter().collect();
        if wrong {
            return Ok(self.halted(pieces, b"C"));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }

    /// `Line` and `PolyLine` (`docs/research/29` §1.6.5, §1.6.6): the `/C` colour (absent:
    /// black), the endings of a `Line` at both points, then the line. A `PolyLine` with `/LE`
    /// (P2 E12): the line, then each ending after it, painted with the polyline as one more
    /// subpath of its stroke and of its `/IC` fill (measure `s1171_p2_twins`, `pl_le`).
    fn line(&self, reads: &mut dyn Resolve, line: bool) -> Result<Option<OwnDrawing>, Error> {
        // Brief S1-179 P2, D5: `/RD` is read as absent (`rd_ln`, `rd_pl`).
        let (Some(color), Some((w, dash))) = (self.paint(reads, b"C")?, self.style(reads)?) else {
            return Ok(None);
        };
        if w <= 0.0 {
            // Brief S1-179 P2, D5 (`w0_ln`, `w0_ln_le`, `wn_ln`, each with `/C` and a `/BS`
            // width): a `Line`, nothing, silently. A width of `/Border`, or no `/C`, is
            // unmeasured: gs draws `/Border [0 0 0]` with `/LE` and `/IC` and without `/C`
            // otherwise (K3, measure `s1109_kinds`, `an_line_b0_le_ic`).
            let by_bs =
                matches!(self.key(reads, b"BS")?, Key::Found(style) if style.dict().is_some());
            if line && by_bs && matches!(color, Paint::Set(_)) {
                self.empty.set(true);
                return Ok(Some(OwnDrawing {
                    pieces: Vec::new(),
                    note: None,
                    font: None,
                }));
            }
            return Ok(None);
        }
        // P2 E11 (§1.6.18): a wrong `/C` is read first, nothing is drawn. Brief S1-179 P2, D5:
        // `/C []` is black, as without `/C` (`ce_ln`, `ce_pl`).
        let (color, wrong) = match color {
            Paint::Set(color) => (Some(color), false),
            Paint::Not => (None, false),
            Paint::Wrong => (None, true),
        };
        let points = if line {
            match self.key(reads, b"L")? {
                // `[0 0 1 1]` (§1.6.6; `p0_li_nol`).
                Key::Absent => vec![0.0, 0.0, 1.0, 1.0],
                Key::Null => return Ok(None),
                Key::Found(found) => match numbers_of(reads, &found)? {
                    // float32, the order unchanged (§1.6.6).
                    Some(points) if points.len() == 4 && points.iter().all(|p| p.is_finite()) => {
                        points.iter().map(|p| f64::from(*p as f32)).collect()
                    }
                    _ => return Ok(None),
                },
            }
        } else if self.value.key(b"Path").is_some() {
            // D6 (`path_pl_v`): with `/Vertices` too, nothing, then the stop.
            if self.value.key(b"Vertices").is_some() {
                if wrong {
                    return Ok(None);
                }
                return Ok(self.stopped(Vec::new(), 7));
            }
            // D8 (`docs/research/29` §1.6.6; `path_pl`, `path_pl_c`): the path at width 1, solid,
            // the border drawing nothing; endings with `/Path` are not measured.
            if self.value.key(b"LE").is_some() {
                return Ok(None);
            }
            let Some(items) = self.path_items(reads, true)? else {
                return Ok(None);
            };
            if wrong {
                return Ok(self.halted(Vec::new(), b"C"));
            }
            let mut text = Text::default();
            if let Some(color) = &color {
                text.color(color, true);
            }
            text.op("1 w");
            path_of(&mut text, &items);
            text.op("S");
            return Ok(Some(OwnDrawing {
                pieces: text.piece(None).into_iter().collect(),
                note: None,
                font: None,
            }));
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
            Key::Null => return Ok(None),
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
                    Some(Paint::Set(color)) => Some(color),
                    Some(Paint::Not) if self.value.key(b"IC").is_none() => None,
                    Some(Paint::Wrong) => {
                        ic_wrong = true;
                        None
                    }
                    _ => return Ok(None),
                };
                Some((names, fill))
            }
        };
        // Brief S1-179 P2, D5 (`ca_ln`, `ca_pl`): `/CA`, `/ca` are not read without an ending
        // fill; with one, not drawn here (D8).
        let filled = endings.as_ref().is_some_and(|(names, fill)| {
            fill.is_some()
                && names.iter().any(|name| {
                    matches!(
                        name.as_slice(),
                        b"Circle" | b"Square" | b"Diamond" | b"ClosedArrow" | b"RClosedArrow"
                    )
                })
        });
        // D8 (`ca_ln_le_t`, `cal_ln_le_t`): on a `Line` each ending fill under the opacity, the
        // strokes at 100 %; a `PolyLine` has no twin that keeps the key (step 7 of the brief).
        self.fills.set(filled && line);
        let opacity = if filled && line {
            match self.opacity(reads)? {
                Some(opacity) => opacity,
                None => return Ok(None),
            }
        } else {
            None
        };
        let looped = self.looped(reads)?;
        if (ic_wrong || (filled && !line)) && (looped.is_some() || self.has_opacity(reads)?) {
            return Ok(None);
        }
        // Brief S1-308 P1, D14 (measure `s308_kinds`, `lineend_cn`): `/ca` that loops, the line
        // without its endings.
        let endings = endings.filter(|_| !(filled && line && looped == Some(b"ca".as_slice())));
        let split = filled && opacity.is_some();
        // The ending size (`docs/research/29` §1.6.5): `/BS /W`, 1 without `/BS`; `/Border` does
        // not size an ending (`ca_ln_le_t`, `/Border [0 0 3]`).
        let size = if self.value.key(b"BS").is_some() {
            w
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
        let mut text = Text::default();
        if let Some(color) = &color {
            text.color(color, true);
        }
        text.nums(&[w]).op("w").dash(&dash);
        if split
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
                let order = if matches!(name.as_slice(), b"ClosedArrow" | b"RClosedArrow") {
                    [Part::Stroke, Part::Fill]
                } else {
                    [Part::Fill, Part::Stroke]
                };
                for part in order {
                    let mut piece = Text(prefix.clone());
                    piece.at(x, y, alpha);
                    let start = piece.0.len();
                    ending_part(&mut piece, name, size, fill_of(fill, false), None, part);
                    if piece.0.len() > start {
                        let alpha = if part == Part::Fill { opacity } else { None };
                        pieces.extend(piece.piece(alpha));
                    }
                }
            }
            let mut stroke = Text(prefix);
            stroke.path(&points).op("S");
            pieces.extend(stroke.piece(None));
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
        text.path(&points).op("S");
        // P2 E12: a `PolyLine` strokes the line, then paints each ending with the polyline as one
        // more subpath of its stroke and of its `/IC` fill.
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
                text.op("q").at(x, y, alpha);
                ending(
                    &mut text,
                    name,
                    size,
                    fill_of(fill, ic_wrong),
                    Some(Extra { points: &points, m }),
                );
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
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note,
            font: None,
        }))
    }

    /// `Ink` (`docs/research/29` §1.6.7): width 1, round cap and join, each sub-array of
    /// `/InkList` a polyline stroked apart; `/BS`, `/Border`, `/CA` not read (`ink_two`,
    /// `p0_ink_ca`).
    fn ink(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // Brief S1-179 P2, D5: `/RD` is read as absent (`rd_ink`); `/C []`, nothing (`ce_ink`).
        let (color, wrong) = match self.paint(reads, b"C")? {
            Some(Paint::Set(color)) => (color, false),
            Some(Paint::Wrong) => (Vec::new(), true),
            Some(Paint::Not) if self.value.key(b"C").is_some() => return Ok(self.nothing()),
            _ => return Ok(None),
        };
        let list = match self.key(reads, b"InkList")? {
            Key::Found(_) if self.value.key(b"Path").is_some() => return Ok(None),
            Key::Found(list) => list,
            // Brief S1-179 P2, D8 (`path_ink_round`): `/Path` without `/InkList` at the `/BS /W`
            // width, round caps and joins.
            Key::Absent
                if self.value.key(b"BS").is_some() && self.value.key(b"Border").is_none() =>
            {
                let (Some((w, dash)), Some(items)) =
                    (self.style(reads)?, self.path_items(reads, false)?)
                else {
                    return Ok(None);
                };
                if !dash.is_empty() || w <= 0.0 {
                    return Ok(None);
                }
                if wrong {
                    return Ok(self.halted(Vec::new(), b"C"));
                }
                let mut text = Text::default();
                text.color(&color, true).nums(&[w]).op("w 1 J 1 j");
                path_of(&mut text, &items);
                text.op("S");
                return Ok(Some(OwnDrawing {
                    pieces: text.piece(None).into_iter().collect(),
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
            text.path(&points).op("S");
        }
        if wrong {
            return Ok(self.halted(Vec::new(), b"C"));
        }
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Underline`, `StrikeOut`, `Squiggly` (`docs/research/29` §1.6.8, §1.6.10).
    fn markup(&self, reads: &mut dyn Resolve, subtype: &[u8]) -> Result<Option<OwnDrawing>, Error> {
        // Brief S1-179 P2, D5: `/RD` is read as absent (`rd_ul`); `/C []`, nothing (`ce_ul`).
        if self.has_opacity(reads)? {
            return Ok(None);
        }
        let (color, wrong) = match self.paint(reads, b"C")? {
            Some(Paint::Set(color)) => (color, false),
            Some(Paint::Wrong) => (Vec::new(), true),
            Some(Paint::Not) if self.value.key(b"C").is_some() => return Ok(self.nothing()),
            _ => return Ok(None),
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
        let mut pieces = Vec::new();
        let mut text = Text::default();
        let mut teeth = 0.0;
        for &[x0, y0, x1, y1, x2, y2, x3, y3] in numbers.as_chunks::<8>().0 {
            let q = [[x0, y0], [x1, y1], [x2, y2], [x3, y3]];
            // V₀ the point of least y, the left of a tie; then the next three around.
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
            let d1 = [v1[0] - v0[0], v1[1] - v0[1]];
            let d2 = [v2[0] - v0[0], v2[1] - v0[1]];
            let (p1, p2) = (d1[0].hypot(d1[1]), d2[0].hypot(d2[1]));
            if subtype == b"Squiggly" {
                if p1 == 0.0 || p2 == 0.0 {
                    continue;
                }
                let n = (4.0 * p1 / p2 + 1.0).floor();
                teeth += n + 1.0;
                if teeth.is_nan() || teeth > MAX_TEETH {
                    return Ok(None);
                }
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
                pieces.extend(piece.piece(None));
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
            text.color(&color, true)
                .nums(&[p2 / 16.0])
                .op("w")
                .path(&[start[0], start[1], start[0] + d1[0], start[1] + d1[1]])
                .op("S");
        }
        pieces.extend(text.piece(None));
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }

    /// `Text` (`docs/research/29` §1.6.11): the Note icon at the top-left corner of `/Rect`,
    /// whatever `/Name` and `/C` (brief S1-171, D2 (a)).
    fn text(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // Brief S1-179 P2, D5: `/RD` is read as absent (`rd_tx`).
        if self.has_opacity(reads)? {
            return Ok(None);
        }
        let [l, _, _, t] = self.rect;
        let mut text = Text::default();
        text.nums(&[1.0, 0.0, 0.0, 1.0, l + 0.5, t - 18.5]).op(
            "cm 1 w 0.75 G 0.5 -1 m 10 -1 l 15 4 l 15 17.5 l S 0.5 g 0 G 0 0 m 9 0 l 14 5 l 14 18 l \
             0 18 l h B 3 8 m 7.5 8 l S 3 11 m 10 11 l S 3 14 m 10 14 l S 9 0 m 9 5 l 14 5 l S",
        );
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: None,
        }))
    }

    /// `Widget` (brief S1-171, D2 (e); `docs/research/29` §1.6.16; brief S1-308 P1, D7): the
    /// `/MK` border of a widget with its own `/FT` and its own `/T` or a `/Parent`, or without
    /// `/FT` and with a `/Parent` (of a `/Tx` or `/Ch` the caller then takes the field `/DA`
    /// font); with an own string `/V` of a `/Tx` or `/Ch` also its text (P2 E7, `/MK` then
    /// optional); `/BS`, `/Border` not read. A value of the `/Parent` chain is the caller's.
    fn widget(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // Brief S1-179 P2, D5: `/RD` is read as absent (`rd_wd`).
        if self.has_opacity(reads)? {
            return Ok(None);
        }
        let parent = self.value.key(b"Parent").is_some();
        let ft = match self.key(reads, b"FT")? {
            Key::Found(ft) => ft,
            // Briefs S1-179 P2, D8, and S1-308 P1, D7 (measure `s308_wd`): a widget with
            // `/Parent` and without its own `/FT` draws its `/MK` alone.
            Key::Absent if parent => {
                let mk = match self.key(reads, b"MK")? {
                    Key::Found(mk) if mk.stream().is_none() && mk.dict().is_some() => mk,
                    _ => return Ok(None),
                };
                let reader = Reader {
                    value: &mk,
                    rect: self.rect,
                    subtype: self.subtype,
                    halt: Cell::new(None),
                    empty: Cell::new(false),
                    fills: Cell::new(false),
                };
                return reader.mk(reads, self);
            }
            _ => return Ok(None),
        };
        let field = match ft.object().and_then(Object::as_name) {
            Some(b"Btn" | b"Sig") => false,
            Some(b"Tx" | b"Ch") => true,
            _ => return Ok(None),
        };
        if !parent && !matches!(read(reads, self.value, b"T")?, Key::Found(_)) {
            return Ok(None);
        }
        let value = match self.key(reads, b"V")? {
            Key::Found(found) if field => match found.object() {
                Some(Object::Str(bytes)) if found.stream().is_none() => Some(bytes.clone()),
                _ => return Ok(None),
            },
            Key::Null if field => return Ok(None),
            _ => None,
        };
        let mk = match self.key(reads, b"MK")? {
            Key::Found(mk) if mk.stream().is_none() && mk.dict().is_some() => Some(mk),
            Key::Absent => None,
            _ => return Ok(None),
        };
        if let Some(value) = value {
            return self.field(reads, mk, value);
        }
        let Some(mk) = mk else {
            return Ok(None);
        };
        let reader = Reader {
            value: &mk,
            rect: self.rect,
            subtype: self.subtype,
            halt: Cell::new(None),
            empty: Cell::new(false),
            fills: Cell::new(false),
        };
        let Some(mut drawing) = reader.mk(reads, self)? else {
            return Ok(None);
        };
        if self.halt.get().is_none() {
            drawing.font = field.then_some(OwnFont {
                name: None,
                missing: OWN_WIDGET_FONT,
            });
        }
        Ok(Some(drawing))
    }

    /// The `/MK` piece of a widget (this reader the `/MK` dictionary): `/R` not read (brief
    /// S1-179 P2, D5, `wd_mkr90`), the `/BG` fill, the `/BC` stroke of width 1; a wrong colour
    /// stops `outer` (P2 E11: a wrong `/BG` draws nothing, a wrong `/BC` keeps the fill).
    fn mk(&self, reads: &mut dyn Resolve, outer: &Reader<'_>) -> Result<Option<OwnDrawing>, Error> {
        let (Some(background), Some(border)) =
            (self.paint(reads, b"BG")?, self.paint(reads, b"BC")?)
        else {
            return Ok(None);
        };
        if matches!(background, Paint::Wrong) {
            return Ok(outer.halted(Vec::new(), b"BG"));
        }
        let [l, b, r, t] = self.rect;
        let mut text = Text::default();
        if let Paint::Set(color) = &background {
            text.color(color, false)
                .nums(&[l, b, r - l, t - b])
                .op("re f");
        }
        if matches!(border, Paint::Wrong) {
            return Ok(outer.halted(text.piece(None).into_iter().collect(), b"BC"));
        }
        if let Paint::Set(color) = &border {
            text.color(color, true)
                .op("1 w")
                .nums(&[l, b, r - l, t - b])
                .op("re S");
        }
        Ok(Some(OwnDrawing {
            pieces: text.piece(None).into_iter().collect(),
            note: None,
            font: None,
        }))
    }
}

/// The `/AcroForm` entry of the catalog of `doc` as a value, a reference not resolved, for the
/// font lookup of own appearance text only (S1-171 P2, E2: the `/DA` font is first looked up in
/// `/AcroForm /DR /Font`, ISO 32000-2 12.7.4.3): its direct dictionaries are values of the
/// catalog, so a font dictionary that lies directly in them can be loaded. `None`: no such entry,
/// or a catalog without a trailer `/Root` of its own.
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
