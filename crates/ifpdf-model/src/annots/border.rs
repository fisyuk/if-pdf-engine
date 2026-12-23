//! The border of a print `Link` without `/AP` (briefs S1-109 P2, S1-156): one reading of `/BS`,
//! `/Border`, `/C` and `/Rect` for the three consumers, the render (`ifpdf-content`), the
//! flattening into the page content (`-dPreserveAnnots=false`) and the transfer of a page as a
//! form. Objects are read through a caller-given [`Resolve`], so that the render keeps reading
//! through its run memory.
use ifpdf_cos::{Error, Object};

use super::Annotation;
use crate::document::{Chain, Document};
use crate::value::Value;

/// The note of a print `Link` without `/AP` whose `/BS` is the annotation's own object, a number,
/// a name, an array or a stream, whose `/BS /S` is a number, a string, an array, a dictionary or a
/// boolean, whose `/Border` is a number or has a name for its width, or whose `/C` is a number, a
/// string, a name, a dictionary, an array with an item that is not a number, or of 2 or 5 and more
/// numbers (ISO 32000-2 Table 176: `/BS` is a dictionary; Table 168: its `/Type`, if present, is
/// `/Border`, its `/S` a name; Table 166: `/Border` an array of numbers, `/C` an array of 0, 1, 3
/// or 4 numbers), code `pdf.gs_repair`: nothing is drawn, as gs 10.08 draws it, which reports an
/// error and stops on it under `-dPDFSTOPONERROR` (briefs S1-156, D4, S1-162, D5 (b); measures
/// `s1156_bs`, `s1156_b0`, `s1162_link`, `s1162_link_rev`). With the switch the note refuses with
/// [`crate::GS_STOP`] after it. The own appearance ([`Annotation::own_appearance`]) also gives it
/// for a dash array, of `/Border` or of `/BS /D` under `/S /D`, with a negative item or only zeros
/// (ISO 32000-2 §8.4.3.6: "nonnegative and not all zero"; brief S1-171, D4 (a); measure
/// `s1171_twins`, `lk_dash_neg`, `lk_dash_zero`, `lk_bs_neg`).
pub const LINK_NO_STYLE: &str = "Link without /AP: /BS is the annotation itself or not a dictionary, /BS /S not a name, /Border not an array or its width a name, /C not 0, 1, 3 or 4 numbers, or a dash array with a negative item or only zeros: nothing drawn";

/// The note of a print `Link` without `/AP` whose fourth `/Border` item is a number or a name
/// (ISO 32000-2 Table 166: a dash array), code `pdf.gs_repair`, drawn and never stopping: the solid
/// border, as gs 10.08 draws it, which reports an error and goes on under `-dPDFSTOPONERROR`
/// (brief S1-171, D4 (b); measure `s1171_twins`, `lk_dash_num`, `lk_dash_name`). Given by the own
/// appearance ([`Annotation::own_appearance`]) only.
pub const LINK_DASH_SCALAR: &str = "Link without /AP: the fourth /Border item is a number or a name, not a dash array (ISO 32000-2 Table 166): the solid border drawn";

/// The `pdf.gs_repair` note of a print `Link` without `/AP` whose `/RD` is null, a number, or an
/// array of 0, 2 or 5 numbers or of four items with a name (not four numbers, ISO 32000-2 Table
/// 176 has no `/RD` for a `Link`): nothing is drawn, as gs 10.08 draws it, which reports an error
/// and stops under `-dPDFSTOPONERROR` (brief S1-179 P2, D4; measure `s1179_p2`, `lk_rd_two`,
/// `lk_rd_num`, `lk_rd_name`, `lk_rd_five`, `lk_rd_null`, `lk_rd_empty`). Answered by
/// [`Annotation::link_view`] and the own reading as [`LinkView::Stop`] with this text
/// ([`Annotation::link_view_text`]).
pub const LINK_RD_FORM: &str = "Link /RD not four numbers: nothing drawn";

/// The `pdf.by_standard` note of a print `Link` without `/AP` with `/BS /S /U` in the standard
/// reading (ISO 32000-2 Table 168: "a single line along the bottom of the annotation rectangle"):
/// one line of the border width and colour along the bottom of `/Rect`, inside it, where gs 10.08
/// draws the solid frame (`docs/FACTS.md`, measure `s1109_link`, `ln_bs_under`); the gs reading
/// draws that frame with no note (brief S1-280 P3, M5; coordinator ruling 2).
pub const LINK_UNDERLINE: &str =
    "Link without /AP: /BS /S /U is one line along the bottom of /Rect (ISO 32000-2 Table 168)";

/// The `pdf.by_standard` note of a print `Link` without `/AP` whose `/Border` has corner radii
/// both above 0 in the standard reading (ISO 32000-2 Table 166, `Border`: "drawn as a
/// rounded rectangle"): the frame with quarter-ellipse corners of the radii on the stroked path,
/// where gs 10.08 draws the plain solid frame (`docs/FACTS.md`, measure `s1109_link`, `ln_round`);
/// the gs reading draws that frame with no note (brief S1-280 P3, M5; coordinator ruling 2).
pub const LINK_ROUNDED: &str =
    "Link without /AP: the /Border corner radii round the frame (ISO 32000-2 Table 166)";

/// The `pdf.gs_reading` note of a print `Link` without `/AP` with `/BS /S` of `/B` or `/I`: ISO
/// 32000-2 Table 168 names a simulated embossed or engraved rectangle and no shades, so both
/// readings draw the solid frame of the width, as gs 10.08 draws it (`docs/FACTS.md`, measure
/// `s1109_link`, `ln_bs_bevel`, `ln_bs_inset`; brief S1-280 P3, M5; coordinator ruling 2).
pub const LINK_SHADES: &str = "Link without /AP: /BS /S /B or /I names no shades (ISO 32000-2 Table 168): the solid frame drawn";

/// The `pdf.by_standard` note of a print `Link` with an appearance stream and `/C` null, `/BS`
/// absent or null, a `/Border` absent or of brief S1-179 D1 (a): `/C` is absent by ISO 32000-2
/// §7.3.9, so the appearance only, where gs 10.08 draws neither the border nor the appearance,
/// with an error, and stops on it under `-dPDFSTOPONERROR` (brief S1-179 P2, D4; measure
/// `s1179_p2`, `k_cnull_*`). After a cut of the page content gs runs no appearance stream for it
/// (measure `s1179_p2b`, `cut_k_cnull`).
pub const LINK_AP_C_NULL: &str =
    "Link with /AP: /C is null: absent (ISO 32000-2 7.3.9), the appearance is drawn";

/// The `pdf.gs_reading` note of a print `Link` without `/AP` with `/RD` (not a `Link` key, ISO
/// 32000-2 Table 176): the border of `/Rect` reduced by `/RD` read as left, bottom, right, top, as
/// gs 10.08 draws it, silently (brief S1-171, D4 (c); measure `s1171_twins`, `lk_rd`,
/// `lk_rd_asym`). Given by the own appearance ([`Annotation::own_appearance`]) only.
pub const LINK_RD: &str = "Link without /AP: /RD (not a Link key, ISO 32000-2 Table 176) reduces /Rect read as [left bottom right top]";

/// The note of a print `Link` without `/AP` whose `/Border` has 0, 1 or 2 items (ISO 32000-2
/// Table 166: at least 3), code `pdf.gs_repair`, drawn and never stopping: nothing is drawn, as gs
/// 10.08 draws it, which reports a warning and goes on under `-dPDFSTOPONERROR` (brief S1-162, D5
/// (c); measure `s1162_link`, `b_0`, `b_1`, `b_2`).
pub const LINK_BORDER_SHORT: &str =
    "Link without /AP: /Border has fewer than 3 items (ISO 32000-2 Table 166): nothing drawn";

/// The `pdf.by_standard` note of a print `Link` with an appearance stream and a border gs strokes
/// before it: a `/BS` dictionary of a width other than 0, or, with `/BS` absent or null and `/C`
/// absent or of 1, 3 or 4 numbers, a `/Border` absent or of 3 or more items whose first three are
/// numbers, the third above 0, and whose fourth, if any, is a usable dash array, a number or a
/// name. By ISO 32000-2 §12.5.5 the appearance stream is the alternative to the simple border:
/// only the appearance is drawn; gs 10.08 strokes the border, then draws the appearance (brief
/// S1-179, D1 (a); measures `s1179_p1`, `k_` cases, `s1179_p1b`, `k_b_dname`, `k_b_dempty`).
/// Given once per page per reading mode.
pub const LINK_AP: &str = "annotation: by the standard a Link with /AP has only the appearance (ISO 32000-2 §12.5.5: appearance streams are 'an alternative to the simple border')";

/// The `pdf.by_standard` note of a print `Link` with an appearance stream whose `/Border` is null,
/// `/BS` absent or null, `/C` absent or of 1, 3 or 4 numbers: absent by ISO 32000-2 §7.3.9, so
/// the appearance only, where gs 10.08 draws nothing, with an error, and stops on it under
/// `-dPDFSTOPONERROR` (brief S1-179, D1 (c); measure `s1179_p1`, `k_b_null`).
pub const LINK_AP_BORDER_NULL: &str =
    "Link with /AP: /Border is null: absent (ISO 32000-2 7.3.9), the appearance is drawn";

/// The `pdf.gs_repair` note of a print `Link` with an appearance stream whose `/Border` has 0, 1
/// or 2 items (ISO 32000-2 Table 166: at least 3), `/BS` absent or null, `/C` absent or of 1, 3
/// or 4 numbers: the appearance only, as gs 10.08 draws it, with a warning, never stopping under
/// `-dPDFSTOPONERROR` (brief S1-179, D1 (d); measure `s1179_p1`, `k_b_short`). Drawn, never
/// stopping; the flattening refuses it ([`Annotation::link_ap_border`]).
pub const LINK_AP_BORDER_SHORT: &str =
    "Link with /AP: /Border has fewer than 3 items (ISO 32000-2 Table 166): the appearance only";

/// The `pdf.gs_repair` note of a print `Link` with an appearance stream whose `/Border` is a
/// number or a dictionary, whose third `/Border` item is a name or a string, or whose fourth is a
/// dash array with a negative item or only zeros (ISO 32000-2 Table 166: an array of numbers;
/// §8.4.3.6: dash numbers "nonnegative and not all zero"), `/BS` absent or null, `/C` absent or of
/// 1, 3 or 4 numbers: nothing is drawn, not the appearance either, as gs 10.08 draws it, which
/// reports an error and stops on it under `-dPDFSTOPONERROR` on raster devices and flattening
/// `pdfwrite` (brief S1-179, D1 (e); measure `s1179_p1`, `k_b_num`, `k_b_dict`, `k_b_wname`,
/// `k_b_wstr`, `k_b_dneg`, `k_b_dzero`). With the switch the note refuses with
/// [`crate::GS_STOP`] after it ([`Annotation::link_ap_border`]).
pub const LINK_AP_BORDER_BAD: &str = "Link with /AP: /Border is a number or a dictionary, its width a name or a string, or its dash array has a negative item or only zeros (ISO 32000-2 Table 166, 8.4.3.6): nothing drawn";

/// The `pdf.by_standard` notes of a null key read (brief S1-156, D3; ISO 32000-2 §7.3.9).
const BS_NULL: &str = "/BS is null: absent (ISO 32000-2 7.3.9)";
const BORDER_NULL: &str = "/Border is null: absent (ISO 32000-2 7.3.9)";
const C_NULL: &str = "/C is null: absent (ISO 32000-2 7.3.9)";
/// Brief S1-162, D5 (a) (measure `s1162_link_rev`, `bs_s_null`).
const S_NULL: &str = "/BS /S is null: absent (ISO 32000-2 7.3.9)";

/// The `pdf.gs_reading` note of a `/BS` dictionary with another `/Type` (brief S1-156, D5;
/// measure `s1156_bs`, `bs_copy`, `bs_type_annot`).
const BS_TYPE: &str = "Link without /AP: /BS has a /Type other than /Border (ISO 32000-2 Table 168): read as the border style";

/// The `pdf.gs_reading` note of a `/Border` of five items (brief S1-162, D5 (d); measures
/// `s1162_lb`, `lb_5`, `s1162_link`, `b_5`: gs draws the border of the first four, silently).
const BORDER_FIVE: &str =
    "Link without /AP: /Border has 5 items (ISO 32000-2 Table 166: 3 or 4): read by its first four";

/// Dereferencing for [`Annotation::link_view`].
pub trait Resolve {
    /// The value past a reference and a reference chain (ISO 32000-2 §7.3.10); `None`: a
    /// reference to a missing object. A value that is no reference is itself.
    fn resolve(&mut self, value: Value) -> Result<Option<Value>, Error>;

    /// Whether `value` is a reference whose chain loops (ISO 32000-2 §7.3.10): what
    /// [`Resolve::resolve`] refuses there, told from another broken object (brief S1-308 P1,
    /// D14). A value that is no reference does not loop.
    fn loops(&mut self, value: &Value) -> Result<bool, Error>;
}

/// The document's own objects, past a reference chain ([`Document::follow`]); a chain that loops
/// refuses.
impl Resolve for &Document {
    fn resolve(&mut self, value: Value) -> Result<Option<Value>, Error> {
        let Some(Object::Ref(id)) = value.object() else {
            return Ok(Some(value));
        };
        let id = *id;
        let found = self.value(id)?;
        if !matches!(found.as_ref().and_then(Value::object), Some(Object::Ref(_))) {
            return Ok(found);
        }
        match self.follow(id)? {
            Chain::End(end) => self.value(end),
            Chain::Loop(at) => Err(crate::transfer::malformed(
                Some(id),
                format!(
                    "object {} {} refers to a reference chain that loops at object {} {}",
                    id.num, id.r#gen, at.num, at.r#gen
                ),
            )),
        }
    }

    fn loops(&mut self, value: &Value) -> Result<bool, Error> {
        Ok(match value.object() {
            Some(Object::Ref(id)) => matches!(self.follow(*id)?, Chain::Loop(_)),
            _ => false,
        })
    }
}

/// A note of [`Annotation::link_view`], given at the annotation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BorderNote {
    /// `pdf.by_standard`, `pdf.gs_reading` or, for [`LINK_BORDER_SHORT`], `pdf.gs_repair`.
    pub code: &'static str,
    pub text: &'static str,
}

/// The border of a `Link` without `/AP` (brief S1-109 P2): where ISO 32000-2 Table 166
/// (`/Border`, its default `[0 0 1]`, `/C`) and Table 168 (`/BS`) and gs give the same solid or
/// dashed rectangular frame. On the page it is [`LinkBorder::content`] in the default user space
/// and the initial graphics state (measure `s1109_link`: gs draws the annotation byte-equal to
/// this content).
#[derive(Clone, Debug, PartialEq)]
pub struct LinkBorder {
    /// The stroke colour: 1 number for `G`, 3 for `RG`, 4 for `K`.
    pub color: Vec<f64>,
    pub width: f64,
    /// The dash array; empty is a solid line.
    pub dash: Vec<f64>,
    /// The operands of `re`: the normalised `/Rect` reduced by half the width on each side;
    /// negative extents for a width above a side (brief S1-156, D2).
    pub rect: [f64; 4],
}

impl LinkBorder {
    /// The twin content `q <colour> <width> w [<dash>] 0 d x y a b re S Q`: one writer for the
    /// render, the flattening and the transfer.
    pub fn content(&self) -> String {
        use std::fmt::Write as _;
        let mut text = self.head();
        let [x, y, wide, tall] = self.rect;
        let _ = write!(text, "{x} {y} {wide} {tall} re S Q");
        text
    }

    /// `q <colour> <width> w [<dash>] 0 d `: the state of every shape of the border.
    fn head(&self) -> String {
        use std::fmt::Write as _;
        let mut text = String::from("q ");
        for component in &self.color {
            let _ = write!(text, "{component} ");
        }
        text.push_str(match self.color.len() {
            1 => "G ",
            3 => "RG ",
            _ => "K ",
        });
        let _ = write!(text, "{} w [", self.width);
        for (index, item) in self.dash.iter().enumerate() {
            let _ = write!(text, "{}{item}", if index == 0 { "" } else { " " });
        }
        text.push_str("] 0 d ");
        text
    }
}

/// Which border styles the own reading draws (brief S1-280 P3, M5; coordinator ruling 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Styles {
    /// None: `/BS /S` of `/B`, `/I`, `/U` and corner radii are [`LinkView::Other`].
    Off,
    /// The standard reading: `/U` the bottom line, corner radii the rounded frame.
    Standard,
    /// The gs reading: both the solid frame, as gs 10.08 draws them.
    Gs,
}

/// The shape of a drawn border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shape {
    /// The rectangular frame of [`LinkBorder::content`].
    Frame,
    /// `/BS /S /U` in the standard reading: one line along the bottom of `/Rect`.
    Bottom,
    /// `/Border` corner radii (horizontal, vertical) in the standard reading.
    Rounded(f64, f64),
}

/// 4(√2 − 1)/3: the control distance of a cubic Bézier quarter circle of radius 1.
const KAPPA: f64 = 0.552_284_749_830_793_6;

impl Shape {
    /// The content of `border` in this shape, in the default user space and the initial graphics
    /// state: the frame `re S`; the bottom line `m l S` at the frame's lower edge from the left to
    /// the right side of `/Rect` (butt caps: exactly the width of `/Rect`); the rounded frame on
    /// the frame's path with the radii, each at most half the side, as four lines and four
    /// quarter-ellipse `c` curves.
    pub(super) fn content(self, border: &LinkBorder) -> String {
        use std::fmt::Write as _;
        let [x, y, wide, tall] = border.rect;
        match self {
            Shape::Frame => border.content(),
            Shape::Bottom => {
                let half = border.width / 2.0;
                let mut text = border.head();
                let (left, right) = (x - half, x + wide + half);
                let _ = write!(text, "{left} {y} m {right} {y} l S Q");
                text
            }
            Shape::Rounded(rx, ry) => {
                let (x0, x1) = (x.min(x + wide), x.max(x + wide));
                let (y0, y1) = (y.min(y + tall), y.max(y + tall));
                let rx = rx.min((x1 - x0) / 2.0);
                let ry = ry.min((y1 - y0) / 2.0);
                if !(rx > 0.0 && ry > 0.0) {
                    return border.content();
                }
                let (kx, ky) = (rx * (1.0 - KAPPA), ry * (1.0 - KAPPA));
                let mut text = border.head();
                let _ = write!(
                    text,
                    "{} {y0} m {} {y0} l {} {y0} {x1} {} {x1} {} c {x1} {} l {x1} {} {} {y1} {} {y1} c \
                     {} {y1} l {} {y1} {x0} {} {x0} {} c {x0} {} l {x0} {} {} {y0} {} {y0} c h S Q",
                    x0 + rx,
                    x1 - rx,
                    x1 - kx,
                    y0 + ky,
                    y0 + ry,
                    y1 - ry,
                    y1 - ky,
                    x1 - kx,
                    x1 - rx,
                    x0 + rx,
                    x0 + kx,
                    y1 - ky,
                    y1 - ry,
                    y0 + ry,
                    y0 + ky,
                    x0 + kx,
                    x0 + rx,
                );
                text
            }
        }
    }
}

/// The answer of [`Annotation::link_view`].
#[derive(Clone, Debug, PartialEq)]
pub enum LinkView {
    /// A width ≤ 0: nothing drawn; the `pdf.by_standard` note when a key read is null (D3). A
    /// `/Border` of 0, 1 or 2 items: nothing drawn, the `pdf.gs_repair` note
    /// [`LINK_BORDER_SHORT`] that never stops (S1-162 D5 (c)).
    Empty(Option<BorderNote>),
    /// The border, with at most one note: `pdf.by_standard` for a null key read (D3), else
    /// `pdf.gs_reading` for a `/Border` of five items (S1-162 D5 (d)) or a `/BS` `/Type` other
    /// than `/Border` (D5).
    Border(LinkBorder, Option<BorderNote>),
    /// Nothing drawn, gs reports an error and stops under `-dPDFSTOPONERROR` (D4, S1-162 D5 (b)):
    /// the note [`LINK_NO_STYLE`], `pdf.gs_repair`.
    Stop,
    /// Any other shape: not drawn here (`annotation_synth`).
    Other,
}

/// The number of a value after dereferencing.
pub(super) fn number_of(reads: &mut dyn Resolve, value: Value) -> Result<Option<f64>, Error> {
    Ok(reads
        .resolve(value)?
        .and_then(|found| found.object().and_then(number)))
}

/// A number: an integer or a real.
pub(super) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// The numbers of an array value; `None`: not an array, or an item that is not a number.
pub(super) fn numbers_of(
    reads: &mut dyn Resolve,
    found: &Value,
) -> Result<Option<Vec<f64>>, Error> {
    let Some(Object::Array(items)) = found.object() else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(items.len());
    for index in 0..items.len() {
        let item = match found.item(index) {
            Some(item) => number_of(reads, item)?,
            None => None,
        };
        match item {
            Some(item) => out.push(item),
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// The shape of a dash array value.
pub(super) enum Dash {
    /// Numbers, none negative, not all zeros; `[]` is solid.
    Usable(Vec<f64>),
    /// Numbers with a negative item or only zeros (ISO 32000-2 §8.4.3.6).
    Bad,
    /// A number or a name.
    Scalar,
    /// Anything else.
    Other,
}

/// The shape of the dash array `value`.
pub(super) fn dash_of(reads: &mut dyn Resolve, value: Value) -> Result<Dash, Error> {
    let Some(found) = reads.resolve(value)? else {
        return Ok(Dash::Other);
    };
    if found.stream().is_none()
        && matches!(
            found.object(),
            Some(Object::Int(_) | Object::Real(_) | Object::Name(_))
        )
    {
        return Ok(Dash::Scalar);
    }
    Ok(match numbers_of(reads, &found)? {
        Some(dash)
            if dash.iter().all(|item| *item >= 0.0)
                && (dash.is_empty() || dash.iter().any(|item| *item > 0.0)) =>
        {
            Dash::Usable(dash)
        }
        Some(_) => Dash::Bad,
        None => Dash::Other,
    })
}

/// A value read for a key: absent, null (a null object or a reference to a missing one, ISO
/// 32000-2 §7.3.9, §7.3.10), or the value.
pub(super) enum Key {
    Absent,
    Null,
    Found(Value),
}

pub(super) fn read(reads: &mut dyn Resolve, value: &Value, key: &[u8]) -> Result<Key, Error> {
    let Some(raw) = value.key(key) else {
        return Ok(Key::Absent);
    };
    Ok(match reads.resolve(raw)? {
        None => Key::Null,
        Some(found) if matches!(found.object(), Some(Object::Null)) => Key::Null,
        Some(found) => Key::Found(found),
    })
}

/// The width and the dash read from the style keys; `None` in either: not drawn here.
type Style = (Option<f64>, Option<Vec<f64>>);

/// Whether a found `/C` is a stop shape of S1-162 D5 (b): a number, a string, a name, a
/// dictionary, an array with an item that is not a number or of 2 or 5 and more numbers. A
/// boolean, a stream and the empty array are not (not measured; `/C []` is the model's).
fn color_stops(reads: &mut dyn Resolve, found: &Value) -> Result<bool, Error> {
    if found.stream().is_some() {
        return Ok(false);
    }
    Ok(match found.object() {
        Some(
            Object::Int(_) | Object::Real(_) | Object::Str(_) | Object::Name(_) | Object::Dict(_),
        ) => true,
        Some(Object::Array(items)) => {
            let count = items.len();
            match numbers_of(reads, found)? {
                None => true,
                Some(_) => count == 2 || count >= 5,
            }
        }
        _ => false,
    })
}

/// The answer at a width ≤ 0 (S1-162 D5 (b)): a `/C` stop shape stops (`w0_c2`, `bs_w0_c2`);
/// otherwise nothing drawn, with `note`. A null `/C` gives no note: it is not read further.
fn empty_or_stop(
    reads: &mut dyn Resolve,
    value: &Value,
    note: Option<BorderNote>,
) -> Result<LinkView, Error> {
    if let Key::Found(found) = read(reads, value, b"C")?
        && color_stops(reads, &found)?
    {
        return Ok(LinkView::Stop);
    }
    Ok(LinkView::Empty(note))
}

/// The form of a found `/RD` of a `Link` without `/AP` (brief S1-179 P2, D4).
enum RdForm {
    /// Four numbers.
    Four([f64; 4]),
    /// A number, an array of 0, 2 or 5 numbers, or four items of numbers and names with a name
    /// (measure `s1179_p2`, `lk_rd_*`): gs stops.
    Stop,
    /// Any other form: not measured.
    Other,
}

fn rd_form(reads: &mut dyn Resolve, found: &Value) -> Result<RdForm, Error> {
    if found.stream().is_some() {
        return Ok(RdForm::Other);
    }
    let count = match found.object() {
        Some(Object::Int(_) | Object::Real(_)) => return Ok(RdForm::Stop),
        Some(Object::Array(items)) => items.len(),
        _ => return Ok(RdForm::Other),
    };
    let mut numbers = Vec::with_capacity(count);
    let mut named = false;
    for index in 0..count {
        let item = match found.item(index) {
            Some(item) => reads.resolve(item)?,
            None => None,
        };
        match item.as_ref().and_then(Value::object) {
            Some(Object::Name(_)) => named = true,
            object => match object.and_then(number) {
                Some(number) => numbers.push(number),
                None => return Ok(RdForm::Other),
            },
        }
    }
    Ok(match (count, named) {
        (4, false) => match <[f64; 4]>::try_from(numbers) {
            Ok(sides) => RdForm::Four(sides),
            Err(_) => RdForm::Other,
        },
        (4, true) | (0 | 2 | 5, false) => RdForm::Stop,
        _ => RdForm::Other,
    })
}

impl Annotation {
    /// The border of a printable `Link` without `/AP` (briefs S1-109 P2, S1-156, S1-162): the
    /// reading of `/BS`, then `/Border` only when `/BS` is absent or null (§12.5.4; Table 166,
    /// `Border`), then the `/C` stop shapes, then the rest of `/C` only for a width > 0, then
    /// `/Rect`.
    ///
    /// - [`LinkView::Stop`] (S1-156 D4, S1-162 D5 (b)): `/BS` the annotation's own object, a
    ///   number, a name, an array or a stream; `/Border` a number, read; these and a `/C` stop
    ///   shape (a number, a string, a name, a dictionary, an array with an item that is not a
    ///   number or of 2 or 5 and more numbers) come before a width ≤ 0 (`s1156_b0`, `w0_c2`,
    ///   `bs_w0_c2`). At a width > 0: a `/BS /S` that is a number, a string, an array, a
    ///   dictionary or a boolean, a `/Border` width that is a name, and the `/C` stop shapes
    ///   where the reading reaches `/C` (after every [`LinkView::Other`] below but a `/C` of
    ///   another type).
    /// - [`LinkView::Empty`]: a width ≤ 0, before the shape of the dash, the corners and `/RD`;
    ///   a `/Border` of 0, 1 or 2 items with `/C` absent, null or of 0, 1, 3 or 4 numbers, with
    ///   the `pdf.gs_repair` note [`LINK_BORDER_SHORT`] (D5 (c), `b_0`, `b_1`, `b_2`).
    /// - A null key (D3, §7.3.9) is an absent one, with a `pdf.by_standard` note naming the first
    ///   null key read; `/BS` and `/Border` both absent or null are the solid frame of width 1; a
    ///   null `/BS /S` is the solid border (D5 (a), `bs_s_null`: gs draws nothing).
    /// - Any width > 0 is drawn (D2); a width that is not a finite number is not.
    /// - A `/BS /S` name other than `S`, `D`, `B`, `I` and `U` is the solid border, `/D` unread,
    ///   with no note (ISO 32000-2 Table 168: an unknown style is read as `S`; D5 (a), `bs_x`,
    ///   `bs_x_d`); a `/Border` of five items is the border of its first four, with a
    ///   `pdf.gs_reading` note (D5 (d), `lb_5`).
    /// - [`LinkView::Other`]: another subtype, rounded corners, a `/BS /S` of `/B`, `/I` or `/U`,
    ///   an `/RD` key, a `/BS`, `/BS /S` or `/Border` of a type not measured, a `/Border` of six
    ///   or more items, a `/Border` of 0 to 2 items with any other `/C` (not measured), a `/C`
    ///   that is a boolean, a stream or empty, no `/Rect`.
    pub fn link_view(&self, reads: &mut dyn Resolve) -> Result<LinkView, Error> {
        self.link_read(reads, false)
    }

    /// [`Annotation::link_view`] with the `pdf.gs_repair` text of its [`LinkView::Stop`] answer:
    /// [`LINK_RD_FORM`] for an `/RD` that is not four numbers, else [`LINK_NO_STYLE`]. With `own`,
    /// where `link_view` answers [`LinkView::Other`], the shapes of brief S1-171, D4, as
    /// [`Annotation::own_appearance`] reads them (brief S1-179 P2, D4: the render's answer).
    pub fn link_view_text(
        &self,
        reads: &mut dyn Resolve,
        own: bool,
    ) -> Result<(LinkView, &'static str), Error> {
        let (view, text, _) = self.link_styled(reads, own, Styles::Off)?;
        Ok((view, text))
    }

    /// [`Annotation::link_view_text`] with the border styles of `styles` in its `own` reading
    /// (brief S1-280 P3, M5; coordinator ruling 2), and the shape of a drawn border: with
    /// [`Styles::Standard`] a `/BS /S /U` is one line along the bottom of `/Rect` with the
    /// `pdf.by_standard` note [`LINK_UNDERLINE`], `/Border` corner radii, both finite and above 0,
    /// the rounded frame with [`LINK_ROUNDED`] (one radius 0 leaves square corners: the solid
    /// frame, no note); with [`Styles::Gs`] both are the solid frame, with no note of their own;
    /// with either a `/BS /S` of `/B` or `/I` is the solid frame with the `pdf.gs_reading` note
    /// [`LINK_SHADES`]. The rest of the reading
    /// (width, `/RD`, `/C`, the stops) is that of the solid frame.
    pub(super) fn link_styled(
        &self,
        reads: &mut dyn Resolve,
        own: bool,
        styles: Styles,
    ) -> Result<(LinkView, &'static str, Shape), Error> {
        let mut text = LINK_NO_STYLE;
        let mut shape = Shape::Frame;
        let view = match self.link_reading(reads, false, &mut text, Styles::Off, &mut shape)? {
            LinkView::Other if own => {
                self.link_reading(reads, true, &mut text, styles, &mut shape)?
            }
            view => view,
        };
        Ok((view, text, shape))
    }

    /// [`Annotation::link_view`], and with `own` the shapes of brief S1-171, D4 where it answers
    /// [`LinkView::Other`]: a dash array with a negative item or only zeros stops (D4 (a)); a
    /// fourth `/Border` item that is a number or a name is the solid border with the
    /// `pdf.gs_repair` note [`LINK_DASH_SCALAR`] (D4 (b)); `/RD` of four numbers, none negative,
    /// reduces `/Rect` read as `[left bottom right top]` before the half width, a negative side or
    /// sides that cross `/Rect` included (brief S1-179 P2, D4; measure `s1179_p2b`, `lk_rd_neg_t`,
    /// `lk_rd_big_t`), with the `pdf.gs_reading` note [`LINK_RD`] (D4 (c)). An `/RD` that is not
    /// four numbers ([`LINK_RD_FORM`]) stops in both readings; any other `/RD` stays
    /// [`LinkView::Other`]. Every other answer is that of `link_view`.
    pub(super) fn link_read(&self, reads: &mut dyn Resolve, own: bool) -> Result<LinkView, Error> {
        let mut text = LINK_NO_STYLE;
        self.link_reading(reads, own, &mut text, Styles::Off, &mut Shape::Frame)
    }

    /// [`Annotation::link_read`], setting `stop` to the text of a [`LinkView::Stop`] answer that
    /// is not [`LINK_NO_STYLE`], and `shape` to the shape of a drawn border of `styles`.
    fn link_reading(
        &self,
        reads: &mut dyn Resolve,
        own: bool,
        stop: &mut &'static str,
        styles: Styles,
        shape: &mut Shape,
    ) -> Result<LinkView, Error> {
        if self.subtype.as_bytes() != b"Link" {
            return Ok(LinkView::Other);
        }
        let value = &self.value;
        let mut null: Option<&'static str> = None;
        let mut typed = false;
        let mut five = false;
        let mut scalar = false;
        // Brief S1-280 P3, M5: the notes of the styles drawn with `styles` on.
        let mut under = false;
        let mut round = false;
        let mut shades = false;
        let style = match read(reads, value, b"BS")? {
            Key::Absent => None,
            Key::Null => {
                null = Some(BS_NULL);
                None
            }
            Key::Found(found) => {
                if found.stream().is_some() || (self.id.is_some() && found.id() == self.id) {
                    return Ok(LinkView::Stop);
                }
                match found.object() {
                    Some(Object::Dict(_)) => Some(found),
                    Some(Object::Int(_) | Object::Real(_) | Object::Name(_) | Object::Array(_)) => {
                        return Ok(LinkView::Stop);
                    }
                    _ => return Ok(LinkView::Other),
                }
            }
        };
        let (width, dash): Style = match style {
            Some(style) => {
                if let Key::Found(kind) = read(reads, &style, b"Type")? {
                    typed = kind.object().and_then(Object::as_name) != Some(b"Border");
                }
                let width = match style.key(b"W") {
                    Some(width) => number_of(reads, width)?,
                    None => Some(1.0),
                };
                if width.is_some_and(|width| width <= 0.0) {
                    return empty_or_stop(reads, value, None);
                }
                // D5 (a): a null `/S` is the absent one; an unknown name is `S` (Table 168).
                let dash = match read(reads, &style, b"S")? {
                    Key::Absent => Some(Vec::new()),
                    Key::Null => {
                        null = Some(S_NULL);
                        Some(Vec::new())
                    }
                    Key::Found(kind) if kind.stream().is_some() => None,
                    Key::Found(kind) => match kind.object() {
                        Some(Object::Name(name)) => match name.as_bytes() {
                            b"D" => match style.key(b"D") {
                                Some(dash) => match dash_of(reads, dash)? {
                                    Dash::Usable(dash) => Some(dash),
                                    Dash::Bad if own => return Ok(LinkView::Stop),
                                    _ => None,
                                },
                                None => Some(vec![3.0]),
                            },
                            b"B" | b"I" if styles != Styles::Off => {
                                shades = true;
                                Some(Vec::new())
                            }
                            b"U" if styles == Styles::Standard => {
                                *shape = Shape::Bottom;
                                under = true;
                                Some(Vec::new())
                            }
                            b"U" if styles == Styles::Gs => Some(Vec::new()),
                            b"B" | b"I" | b"U" => None,
                            _ => Some(Vec::new()),
                        },
                        Some(
                            Object::Int(_)
                            | Object::Real(_)
                            | Object::Str(_)
                            | Object::Array(_)
                            | Object::Dict(_)
                            | Object::Bool(_),
                        ) => return Ok(LinkView::Stop),
                        _ => None,
                    },
                };
                (width, dash)
            }
            None => match read(reads, value, b"Border")? {
                Key::Absent => (Some(1.0), Some(Vec::new())),
                Key::Null => {
                    null = null.or(Some(BORDER_NULL));
                    (Some(1.0), Some(Vec::new()))
                }
                Key::Found(border) => match border.object() {
                    Some(Object::Int(_) | Object::Real(_)) => return Ok(LinkView::Stop),
                    // D5 (c): gs warns and draws nothing with `/C` absent, null or of 0, 1, 3 or 4
                    // numbers; any other `/C` is not measured.
                    Some(Object::Array(items)) if items.len() < 3 => {
                        if let Key::Found(found) = read(reads, value, b"C")?
                            && !numbers_of(reads, &found)?
                                .is_some_and(|numbers| matches!(numbers.len(), 0 | 1 | 3 | 4))
                        {
                            return Ok(LinkView::Other);
                        }
                        return Ok(LinkView::Empty(Some(BorderNote {
                            code: "pdf.gs_repair",
                            text: LINK_BORDER_SHORT,
                        })));
                    }
                    Some(Object::Array(items)) => {
                        let count = items.len();
                        let third = match border.item(2) {
                            Some(width) => reads.resolve(width)?,
                            None => None,
                        };
                        let named = third
                            .as_ref()
                            .is_some_and(|third| matches!(third.object(), Some(Object::Name(_))));
                        let width = third
                            .as_ref()
                            .and_then(|third| third.object().and_then(number));
                        if width.is_some_and(|width| width <= 0.0) {
                            return empty_or_stop(reads, value, null.map(by_standard));
                        }
                        if !matches!(count, 3..=5) {
                            return Ok(LinkView::Other);
                        }
                        five = count == 5;
                        let mut corners = [None; 2];
                        for (index, slot) in corners.iter_mut().enumerate() {
                            *slot = match border.item(index) {
                                Some(item) => number_of(reads, item)?,
                                None => None,
                            };
                        }
                        if corners != [Some(0.0), Some(0.0)] {
                            let [Some(rx), Some(ry)] = corners else {
                                return Ok(LinkView::Other);
                            };
                            let usable = |radius: f64| radius >= 0.0 && radius.is_finite();
                            if styles == Styles::Off || !usable(rx) || !usable(ry) {
                                return Ok(LinkView::Other);
                            }
                            // A corner with one radius 0 is square: the plain frame, no note.
                            if styles == Styles::Standard && rx > 0.0 && ry > 0.0 {
                                *shape = Shape::Rounded(rx, ry);
                                round = true;
                            }
                        }
                        // D5 (b): a width that is a name stops (`b_w_name`).
                        if named {
                            return Ok(LinkView::Stop);
                        }
                        let dash = match border.item(3) {
                            Some(dash) => match dash_of(reads, dash)? {
                                Dash::Usable(dash) => Some(dash),
                                Dash::Bad if own => return Ok(LinkView::Stop),
                                Dash::Scalar if own => {
                                    scalar = true;
                                    Some(Vec::new())
                                }
                                _ => None,
                            },
                            None => Some(Vec::new()),
                        };
                        (width, dash)
                    }
                    _ => return Ok(LinkView::Other),
                },
            },
        };
        let (Some(width), Some(dash)) = (width, dash) else {
            return Ok(LinkView::Other);
        };
        // Written so that a NaN gives no border.
        if !(width > 0.0 && width.is_finite()) {
            return Ok(LinkView::Other);
        }
        let Some(mut rect) = self.rect else {
            return Ok(LinkView::Other);
        };
        let mut reduced = false;
        if value.key(b"RD").is_some() {
            // Brief S1-179 P2, D4 (measure `s1179_p2`, `lk_rd_*`): gs stops on an `/RD` that is
            // not four numbers, in both readings.
            let sides = match read(reads, value, b"RD")? {
                Key::Absent => None,
                Key::Null => {
                    *stop = LINK_RD_FORM;
                    return Ok(LinkView::Stop);
                }
                Key::Found(found) => match rd_form(reads, &found)? {
                    RdForm::Four(sides) => Some(sides),
                    RdForm::Stop => {
                        *stop = LINK_RD_FORM;
                        return Ok(LinkView::Stop);
                    }
                    RdForm::Other => return Ok(LinkView::Other),
                },
            };
            if !own {
                return Ok(LinkView::Other);
            }
            // D4 (c): `[left bottom right top]`, as gs reads it (`lk_rd_asym`); a negative side
            // and sides that cross `/Rect` too (S1-179 P2, D4: `lk_rd_neg_t`, `lk_rd_big_t`).
            let Some([left, bottom, right, top]) =
                sides.filter(|sides| sides.iter().all(|side| side.is_finite()))
            else {
                return Ok(LinkView::Other);
            };
            rect.left += left;
            rect.bottom += bottom;
            rect.right -= right;
            rect.top -= top;
            reduced = true;
        }
        let color = match read(reads, value, b"C")? {
            Key::Absent => vec![0.0],
            Key::Null => {
                null = null.or(Some(C_NULL));
                vec![0.0]
            }
            Key::Found(found) => {
                if color_stops(reads, &found)? {
                    return Ok(LinkView::Stop);
                }
                match numbers_of(reads, &found)? {
                    Some(color) if matches!(color.len(), 1 | 3 | 4) => color,
                    _ => return Ok(LinkView::Other),
                }
            }
        };
        let (wide, tall) = (rect.right - rect.left, rect.top - rect.bottom);
        let reading = |text| BorderNote {
            code: "pdf.gs_reading",
            text,
        };
        let note = match null {
            _ if scalar => Some(BorderNote {
                code: "pdf.gs_repair",
                text: LINK_DASH_SCALAR,
            }),
            _ if under => Some(by_standard(LINK_UNDERLINE)),
            _ if round => Some(by_standard(LINK_ROUNDED)),
            Some(text) => Some(by_standard(text)),
            None if reduced => Some(reading(LINK_RD)),
            None if five => Some(reading(BORDER_FIVE)),
            None if shades => Some(reading(LINK_SHADES)),
            None => typed.then(|| reading(BS_TYPE)),
        };
        Ok(LinkView::Border(
            LinkBorder {
                color,
                width,
                dash,
                rect: [
                    rect.left + width / 2.0,
                    rect.bottom + width / 2.0,
                    wide - width,
                    tall - width,
                ],
            },
            note,
        ))
    }
}

/// The `pdf.by_standard` note of D3 with `text`.
fn by_standard(text: &'static str) -> BorderNote {
    BorderNote {
        code: "pdf.by_standard",
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BORDER_FIVE, BORDER_NULL, BS_NULL, BS_TYPE, BorderNote, C_NULL, LINK_BORDER_SHORT,
        LINK_SHADES, LinkBorder, LinkView, S_NULL, Shape, Styles,
    };
    use crate::Document;
    use ifpdf_cos::{Bytes, Limits};

    /// The answer for a print `Link` without `/AP` with the keys `body`; object 5 is a stream.
    fn view(body: &str) -> LinkView {
        let (doc, annotation) = annotation(body);
        annotation.link_view(&mut &doc).expect("no error")
    }

    /// The own reading with `styles` of the `Link` of [`view`] and the shape of its border.
    fn styled(body: &str, styles: Styles) -> (LinkView, Shape) {
        let (doc, annotation) = annotation(body);
        let (view, _, shape) = (annotation.link_styled(&mut &doc, true, styles)).expect("no error");
        (view, shape)
    }

    /// The document and the `Link` of [`view`].
    fn annotation(body: &str) -> (Document, crate::Annotation) {
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
            format!("<< /Type /Annot /Subtype /Link {body} /F 4 >>").into_bytes(),
            b"<< /Length 0 >>\nstream\n\nendstream".to_vec(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the file opens");
        let page = doc.page(1).expect("page 1").expect("the page reads");
        let mut annotations = page.annotations().expect("the annotations read").value;
        (doc, annotations.remove(0))
    }

    /// The twin border of `width` with `color` and `dash` on the `/Rect` `[l b r t]`.
    fn twin(rect: [f64; 4], color: &[f64], width: f64, dash: &[f64]) -> LinkBorder {
        let [l, b, r, t] = rect;
        LinkBorder {
            color: color.to_vec(),
            width,
            dash: dash.to_vec(),
            rect: [
                l + width / 2.0,
                b + width / 2.0,
                r - l - width,
                t - b - width,
            ],
        }
    }

    fn note(code: &'static str, text: &'static str) -> Option<BorderNote> {
        Some(BorderNote { code, text })
    }

    /// Brief S1-280 P3, M5 (coordinator ruling 2): in the gs reading a `/BS /S` of `/U`, `/B` or
    /// `/I` and `/Border` corner radii draw the content of the solid frame of the same width,
    /// colour and dash (`/S /S`, corners 0), as gs 10.08 draws them (`docs/FACTS.md`, measure
    /// `s1109_link`); `/U` and the radii with the frame's note, `/B` and `/I` with
    /// [`LINK_SHADES`]. Catches a standard shape (the bottom line, the rounded frame) drawn in
    /// the gs reading.
    #[test]
    fn gs_reading_draws_the_styles_as_the_solid_frame() {
        const R: &str = "/Rect [40 40 160 160]";
        for (keys, frame, note) in [
            (
                "/BS << /S /U /W 2 >> /C [1 0 0]",
                "/BS << /W 2 >> /C [1 0 0]",
                None,
            ),
            ("/BS << /S /B /W 2 >>", "/BS << /W 2 >>", Some(LINK_SHADES)),
            ("/BS << /S /I >>", "/BS << >>", Some(LINK_SHADES)),
            ("/Border [10 6 2 [3]]", "/Border [0 0 2 [3]]", None),
        ] {
            let (LinkView::Border(border, given), shape) =
                styled(&format!("{keys} {R}"), Styles::Gs)
            else {
                panic!("{keys}: not drawn");
            };
            let LinkView::Border(twin, twin_note) = view(&format!("{frame} {R}")) else {
                panic!("{frame}: not drawn");
            };
            assert_eq!(shape.content(&border), twin.content(), "{keys}");
            let expected = note.map(|text| BorderNote {
                code: "pdf.gs_reading",
                text,
            });
            assert_eq!(given, expected.or(twin_note), "{keys}");
        }
    }

    /// T2 of S1-109 P2 and T1 of S1-156 P1: the border value for the cases of measures
    /// `s1109_link` and `s1156_bs`, `s1156_b0`; the expectation is the twin content of the
    /// generators (`q <colour> <w> w <dash> d x y a b re S Q`), which gs draws byte-equal to the
    /// annotation, for any width > 0 (D2). A null key is an absent one with the D3 note
    /// (ISO 32000-2 §7.3.9), only for a key the builder reads; the D4 shapes stop before a width
    /// ≤ 0; a `/BS` `/Type` other than `/Border` is read with the D5 note. Not drawn here: the
    /// shapes the standard defines otherwise than gs draws, a gs message and `/RD`. Catches a
    /// wrong width source, dash, colour operator or rectangle, the width bound kept, null read
    /// as a wrong type, a self reference read as a plain dictionary, the width read before the
    /// `/BS` type, a note lost or given for a key not read.
    ///
    /// T1 of S1-162 P1 (measures `s1162_link`, `s1162_link_rev`, `s1162_lb`; D5): an unknown
    /// `/BS /S` name is the solid twin (Table 168), a null one the solid twin with the D3 note; the
    /// stop shapes of `/BS /S`, the `/Border` width and `/C` stop, the `/C` ones also at a width 0;
    /// a short `/Border` is empty with the never-stopping note; five items are read by the first
    /// four; the unmeasured shapes stay not drawn here. Catches a shape put in the wrong class: an
    /// unmeasured `Other` shape turned into a stop by a `/C` check moved ahead of the `Other`
    /// returns (`bs_u_c2`), a bad `/C` read as empty or after a width-0 return, a short
    /// `/Border` as a stop, a null `/S` as a stop.
    #[test]
    fn link_border_value_is_the_twin_content() {
        const RECT: [f64; 4] = [40.0, 40.0, 160.0, 160.0];
        const R: &str = "/Rect [40 40 160 160]";
        // `(case, keys, colour, width, dash)`.
        type Row = (
            &'static str,
            &'static str,
            &'static [f64],
            f64,
            &'static [f64],
        );
        let drawn: [Row; 15] = [
            ("ln_plain", "", &[0.0], 1.0, &[]),
            ("ln_b15", "/Border [0 0 1.5]", &[0.0], 1.5, &[]),
            (
                "ln_bs3_b1",
                "/BS << /W 3 >> /Border [0 0 1]",
                &[0.0],
                3.0,
                &[],
            ),
            (
                "ln_bs_empty_b3",
                "/BS << >> /Border [0 0 3]",
                &[0.0],
                1.0,
                &[],
            ),
            ("ln_c", "/C [1 0 0]", &[1.0, 0.0, 0.0], 1.0, &[]),
            ("ln_c_gray", "/C [0.5]", &[0.5], 1.0, &[]),
            ("ln_c_cmyk", "/C [0 1 1 0]", &[0.0, 1.0, 1.0, 0.0], 1.0, &[]),
            ("ln_dash", "/Border [0 0 2 [6 3]]", &[0.0], 2.0, &[6.0, 3.0]),
            ("ln_dash_empty", "/Border [0 0 2 []]", &[0.0], 2.0, &[]),
            (
                "ln_bs_dash",
                "/BS << /W 2 /S /D /D [6 3] >>",
                &[0.0],
                2.0,
                &[6.0, 3.0],
            ),
            (
                "ln_bs_dash_def",
                "/BS << /W 2 /S /D >>",
                &[0.0],
                2.0,
                &[3.0],
            ),
            ("ln_bs_d_solid", "/BS << /W 2 /D [6 3] >>", &[0.0], 2.0, &[]),
            ("w_120", "/Border [0 0 120]", &[0.0], 120.0, &[]),
            ("w_121", "/Border [0 0 121]", &[0.0], 121.0, &[]),
            ("w_100000", "/Border [0 0 100000]", &[0.0], 100000.0, &[]),
        ];
        for (case, keys, color, width, dash) in drawn {
            assert_eq!(
                view(&format!("{keys} {R}")),
                LinkView::Border(twin(RECT, color, width, dash), None),
                "{case}"
            );
        }
        assert_eq!(
            view("/Rect [160 160 40 40]"),
            LinkView::Border(twin(RECT, &[0.0], 1.0, &[]), None),
            "ln_rect_rev"
        );
        assert_eq!(
            view("/Border [0 0 30] /Rect [40 40 160 60]"),
            LinkView::Border(twin([40.0, 40.0, 160.0, 60.0], &[0.0], 30.0, &[]), None),
            "w_flat_30"
        );
        // D3: a null key read is absent, with the note naming the first one.
        let by_standard = |text| note("pdf.by_standard", text);
        for (case, keys, width, text) in [
            ("bs_null", "/BS null /Border [0 0 3]", 3.0, BS_NULL),
            ("bs_undef", "/BS 99 0 R /Border [0 0 3]", 3.0, BS_NULL),
            ("border_null", "/Border null", 1.0, BORDER_NULL),
            ("c_null", "/C null", 1.0, C_NULL),
        ] {
            assert_eq!(
                view(&format!("{keys} {R}")),
                LinkView::Border(twin(RECT, &[0.0], width, &[]), by_standard(text)),
                "{case}"
            );
        }
        assert_eq!(
            view(&format!("/BS null /Border [0 0 0] {R}")),
            LinkView::Empty(by_standard(BS_NULL)),
            "b0_bs_null"
        );
        assert_eq!(
            view(&format!("/C null /Border [0 0 0] {R}")),
            LinkView::Empty(None),
            "null /C at width 0: empty, no note"
        );
        // D4: stop, before a width ≤ 0.
        for (case, keys) in [
            ("bs_num", "/BS 5"),
            ("bs_name", "/BS /S"),
            ("bs_array", "/BS [/S 2]"),
            ("bs_stream", "/BS 5 0 R"),
            ("bs_self", "/BS 4 0 R"),
            ("border_num", "/Border 5"),
            ("b0_bs_num", "/BS 5 /Border [0 0 0]"),
            ("b0_bs_self", "/BS 4 0 R /Border [0 0 0]"),
        ] {
            assert_eq!(view(&format!("{keys} {R}")), LinkView::Stop, "{case}");
        }
        // D5: read, with the note.
        assert_eq!(
            view(&format!("/BS << /Type /Annot >> {R}")),
            LinkView::Border(
                twin(RECT, &[0.0], 1.0, &[]),
                note("pdf.gs_reading", BS_TYPE)
            ),
            "bs_type_annot"
        );
        // S1-162 D5 (a): an unknown `/S` name is `S`; a null `/S` is the absent one, with D3.
        for (case, keys, builder) in [
            ("bs_x", "/BS << /S /X /W 3 >>", None),
            ("bs_x_d", "/BS << /S /X /W 3 /D [6 3] >>", None),
            ("bs_s_null", "/BS << /S null /W 3 >>", by_standard(S_NULL)),
        ] {
            assert_eq!(
                view(&format!("{keys} {R}")),
                LinkView::Border(twin(RECT, &[0.0], 3.0, &[]), builder),
                "{case}"
            );
        }
        // S1-162 D5 (b): stop, the `/C` shapes also at a width 0.
        for (case, keys) in [
            ("bs_s_num", "/BS << /S 5 /W 3 >>"),
            ("b_w_name", "/Border [0 0 /X]"),
            ("c_num", "/C 5"),
            ("c_str", "/C (abc)"),
            ("c_name", "/C /Red"),
            ("c_dict", "/C << >>"),
            ("c_item", "/C [1 /X 0]"),
            ("c_2", "/C [1 0]"),
            ("c_5", "/C [1 0 0 0 0]"),
            ("w0_c2", "/Border [0 0 0] /C [1 0]"),
            ("bs_w0_c2", "/BS << /W 0 >> /C [1 0]"),
        ] {
            assert_eq!(view(&format!("{keys} {R}")), LinkView::Stop, "{case}");
        }
        // S1-162 D5 (c): a short `/Border` is empty, with the note that never stops.
        for (case, keys) in [
            ("b_0", "/Border []"),
            ("b_1", "/Border [3]"),
            ("b_2", "/Border [0 0]"),
            ("b_2_c_3", "/Border [0 0] /C [1 0 0]"),
        ] {
            assert_eq!(
                view(&format!("{keys} {R}")),
                LinkView::Empty(note("pdf.gs_repair", LINK_BORDER_SHORT)),
                "{case}"
            );
        }
        // S1-162 D5 (d): five items, the border of the first four.
        assert_eq!(
            view(&format!("/Border [0 0 3 [2] 9] {R}")),
            LinkView::Border(
                twin(RECT, &[0.0], 3.0, &[2.0]),
                note("pdf.gs_reading", BORDER_FIVE)
            ),
            "b_5"
        );
        for (case, keys) in [
            ("ln_round", "/Border [10 10 2]"),
            ("ln_bs_under", "/BS << /W 2 /S /U >>"),
            ("ln_dash_bad", "/Border [0 0 2 5]"),
            ("/RD", "/RD [1 1 1 1]"),
            ("b_6", "/Border [0 0 3 [2] 9 9]"),
            ("c_bool", "/C true"),
            ("b_2_c_2", "/Border [0 0] /C [1 0]"),
            ("b_2_c_bool", "/Border [0 0] /C true"),
            ("bs_u_c2", "/BS << /S /U /W 2 >> /C [1 0]"),
        ] {
            assert_eq!(view(&format!("{keys} {R}")), LinkView::Other, "{case}");
        }
    }

    /// T2 of brief S1-171 P1 (D4; measure `s1171_twins`): through the own appearance builder a
    /// negative or all-zero dash stops, a fourth `/Border` item that is a number or a name is the
    /// solid twin with its `pdf.gs_repair` note, `/RD` reduces `/Rect` read as `[left bottom right
    /// top]` with its `pdf.gs_reading` note, also with a negative value (brief S1-179 P2, D4,
    /// measure `s1179_p2b`, `lk_rd_neg_t`), `/Border` radii of which one is 0 the solid twin with no
    /// note (S1-280 P3 M5: nothing is rounded); and `link_view`, which the page as a form reads,
    /// still answers `Other` for each.
    #[test]
    fn link_own_shapes_are_the_twin_content() {
        use super::{LINK_DASH_SCALAR, LINK_NO_STYLE, LINK_RD};
        use crate::annots::{OwnAppearance, OwnDrawing, OwnKind, OwnPiece};
        let drawn = |rect: [f64; 4], note: Option<BorderNote>| {
            OwnAppearance::Drawn(OwnDrawing {
                pieces: vec![OwnPiece {
                    text: twin(rect, &[0.0], 2.0, &[]).content(),
                    opacity: None,
                    kind: OwnKind::Plain,
                }],
                note,
                font: None,
            })
        };
        let full = [40.0, 40.0, 160.0, 160.0];
        for (case, keys, expected) in [
            (
                "lk_dash_neg",
                "/Border [0 0 2 [3 -1]]",
                OwnAppearance::Stop(LINK_NO_STYLE),
            ),
            (
                "lk_dash_zero",
                "/Border [0 0 2 [0 0]]",
                OwnAppearance::Stop(LINK_NO_STYLE),
            ),
            (
                "lk_bs_neg",
                "/BS << /W 2 /S /D /D [3 -1] >>",
                OwnAppearance::Stop(LINK_NO_STYLE),
            ),
            (
                "lk_dash_num",
                "/Border [0 0 2 5]",
                drawn(full, note("pdf.gs_repair", LINK_DASH_SCALAR)),
            ),
            (
                "lk_dash_name",
                "/Border [0 0 2 /D]",
                drawn(full, note("pdf.gs_repair", LINK_DASH_SCALAR)),
            ),
            (
                "lk_rd",
                "/Border [0 0 2] /RD [10 10 10 10]",
                drawn([50.0, 50.0, 150.0, 150.0], note("pdf.gs_reading", LINK_RD)),
            ),
            (
                "lk_rd_asym",
                "/Border [0 0 2] /RD [10 20 10 5]",
                drawn([50.0, 60.0, 150.0, 155.0], note("pdf.gs_reading", LINK_RD)),
            ),
            (
                "rd_neg",
                "/Border [0 0 2] /RD [10 -1 10 5]",
                drawn([50.0, 39.0, 150.0, 155.0], note("pdf.gs_reading", LINK_RD)),
            ),
            ("radius_0", "/Border [10 0 2]", drawn(full, None)),
        ] {
            let body = format!("{keys} /Rect [40 40 160 160]");
            assert_eq!(view(&body), LinkView::Other, "{case}: link_view");
            assert_eq!(
                crate::annots::own::tests::own(&format!(
                    "<< /Type /Annot /Subtype /Link {body} /F 4 >>"
                )),
                expected,
                "{case}"
            );
        }
    }
}
