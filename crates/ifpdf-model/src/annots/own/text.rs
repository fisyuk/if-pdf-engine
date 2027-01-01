//! The own appearances with text: `FreeText` with its callout and `/Rotate` (E4–E6), the `Widget`
//! field text (E7), `Popup` (E8), `Stamp` (E9).
//!
use ifpdf_cos::{Error, Object};

use super::{
    BorderNote, Da, Fill, Key, OWN_FREETEXT_DA, OWN_FREETEXT_FONT, OWN_FREETEXT_IC,
    OWN_FREETEXT_LE, OWN_POPUP_PAGE, OWN_STAMP, OWN_WIDGET_FONT, Opacities, OwnDrawing, OwnFont,
    OwnKind, OwnLayout, OwnPiece, OwnText, OwnTextFont, Paint, Reader, Resolve, Text, da_scan,
    ending, ending_split, numbers_of,
};
use crate::value::Value;

/// Whether `bytes` begin with a UTF-16BE or UTF-8 byte order mark.
fn marked(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFE, 0xFF]) || bytes.starts_with(&[0xEF, 0xBB, 0xBF])
}

/// The `pdf.gs_repair` note of a `FreeText` without `/AP` whose `/Rotate` is a real of an integral
/// value (ISO 32000-2 Table 166: an integer): read as that integer, as gs 10.08 draws it, which
/// warns and never stops on it.
pub const OWN_FREETEXT_ROTATE: &str = "FreeText without /AP: /Rotate is a real, not an integer (ISO 32000-2 Table 166): read as its integral value";

/// The matrix a text turned by `degrees`, 0, 90, 180 or 270 counterclockwise, is laid out under,
/// written before it, and the box it then has in `rect`, whose sides change places at 90 and 270:
/// `/Rotate` of a `FreeText` (ISO 32000-2 Table 166), `/R` of a widget (Table 192). Another number
/// turns nothing.
fn turned([l, b, r, t]: [f64; 4], degrees: i64) -> (&'static str, [f64; 4]) {
    match degrees {
        90 => ("0 1 -1 0 0 0 cm ", [b, -r, t, -l]),
        180 => ("-1 0 0 -1 0 0 cm ", [-r, -t, -l, -b]),
        270 => ("0 -1 1 0 0 0 cm ", [-t, l, -b, r]),
        _ => ("", [l, b, r, t]),
    }
}

impl OwnText {
    /// Whether the bytes are the same characters in every encoding of a font of a name (P2 E2):
    /// 0x20–0x7E but 0x27 and 0x60, CR and LF in a formatted text, no byte order mark. The engine does
    /// not ask it: a text in such a font is its characters.
    pub fn plain_bytes(&self) -> bool {
        let lines = matches!(self.layout, OwnLayout::Formatted { .. });
        !marked(&self.bytes)
            && self.bytes.iter().all(|byte| {
                ((0x20..=0x7E).contains(byte) && !matches!(byte, 0x27 | 0x60))
                    || (lines && matches!(byte, b'\r' | b'\n'))
            })
    }
}

/// A text piece.
fn piece(text: OwnText, opacity: Option<f64>) -> OwnPiece {
    OwnPiece {
        text: String::new(),
        opacity,
        kind: OwnKind::Text(Box::new(text)),
    }
}

/// The field text of a `Widget` `/Tx` or `/Ch` with its own string `/V` (P2 E7): its own `/DA`,
/// `/Q`, `/Ff` where present; the run takes the absent ones from `/AcroForm` (absent there: `/Q`
/// and `/Ff` 0) and calls [`OwnField::text`].
#[derive(Clone, Debug, PartialEq)]
pub struct OwnField {
    pub value: Vec<u8>,
    pub da: Option<Vec<u8>>,
    pub q: Option<i64>,
    pub ff: Option<i64>,
    /// The normalised `/Rect` `[l b r t]`.
    pub rect: [f64; 4],
    /// The turn of the text by `/MK /R` (ISO 32000-2 Table 192): 0, 90, 180 or 270 degrees
    /// counterclockwise, 0 without the key. `None`: a value the table does not allow (an integer
    /// that is no multiple of 90, another type, a reference that loops), which [`OwnField::text`]
    /// reads as 0 and the run notes.
    pub turn: Option<i64>,
}

impl OwnField {
    /// The text piece of the field with `da`, `q`, `ff` completed, its bytes the whole value: the
    /// run makes them the codes of the font where they are characters. `None`: not drawn here (`/Q`
    /// other than 0, 1 or 2, a `/DA` operator outside `Tf`, `g`, `rg`, `k`, `G`, `RG`, `K`, `Tz`, `Tc`,
    /// `Tw`, more than one `Tf`, a font operand that is not a name, or a size that is not finite). A
    /// size of zero is 0.75 · the height (ISO 32000-2 12.7.4.3), noted where it is not written `0`. The
    /// text is laid out in the box that [`OwnField::turn`] makes of `/Rect`; the height is that of this
    /// box. `cells`: the field is a comb of that many cells ([`OwnLayout::Comb`]), which the run finds
    /// by the type and the flags of the field and its `/MaxLen`; without them a field with the flag is
    /// one line, as gs draws it (`wd_comb`).
    ///
    pub fn text(&self, da: &[u8], q: i64, ff: i64, cells: Option<i64>) -> Option<OwnText> {
        // A multi-line field is the `FreeText` layout in `/Rect` minus 2 (`wd_ml`).
        //
        let lines = ff & (1 << 12) != 0;
        if !matches!(q, 0..=2) {
            return None;
        }
        let da = da_scan(da, &[b"w"], false)?;
        if da.unknown || da.other || da.line_other {
            return None;
        }
        // No font of `/DA`, Helvetica 12 in the `/DA` colour, black without one.
        //
        let (font, (size, zero)) = match da.font {
            Some(name) => (OwnTextFont::Da { name, widget: true }, da.size?),
            None => (OwnTextFont::Named("Helvetica"), (12.0, false)),
        };
        let (prefix, [l, b, r, t]) = turned(self.rect, self.turn.unwrap_or(0));
        let auto = size == 0.0;
        let size = if auto { 0.75 * (t - b) } else { size };
        if size == 0.0 || !size.is_finite() {
            return None;
        }
        Some(OwnText {
            font,
            size,
            color: da.fill,
            space: da.space,
            state: da.state,
            prefix: prefix.to_string(),
            layout: match cells {
                _ if lines => OwnLayout::Formatted {
                    field: [l + 2.0, b + 2.0, r - 2.0, t - 2.0],
                },
                Some(cells) => OwnLayout::Comb {
                    field: [l, b, r, t],
                    cells,
                    q,
                },
                None => OwnLayout::line([l, b, r, t], q),
            },
            bytes: self.value.clone(),
            auto_size: auto && !zero,
            last_gray: da.last_gray,
            short_color: da.short_color,
        })
    }
}

/// A stamp name, its caption lines, size and colour.
///
///
type Stamp = (
    &'static [u8],
    &'static [(&'static [u8], f64)],
    f64,
    [f64; 3],
);

const STAMPS: [Stamp; 14] = [
    (b"Approved", &[(b"APPROVED", 13.0)], 30.0, GREEN),
    (b"AsIs", &[(b"AS IS", 13.0)], 30.0, RED),
    (b"Confidential", &[(b"CONFIDENTIAL", 17.0)], 20.0, RED),
    (b"Departmental", &[(b"DEPARTMENTAL", 17.0)], 20.0, BLUE),
    (b"Draft", &[(b"DRAFT", 13.0)], 30.0, RED),
    (b"Experimental", &[(b"EXPERIMENTAL", 17.0)], 20.0, BLUE),
    (b"Expired", &[(b"EXPIRED", 13.0)], 30.0, RED),
    (b"Final", &[(b"FINAL", 13.0)], 30.0, RED),
    (b"ForComment", &[(b"FOR COMMENT", 17.0)], 20.0, GREEN),
    (
        b"ForPublicRelease",
        &[(b"FOR PUBLIC", 26.0), (b"RELEASE", 8.5)],
        18.0,
        GREEN,
    ),
    (b"NotApproved", &[(b"NOT APPROVED", 17.0)], 20.0, RED),
    (
        b"NotForPublicRelease",
        &[(b"NOT FOR", 26.0), (b"PUBLIC RELEASE", 8.5)],
        18.0,
        RED,
    ),
    (b"Sold", &[(b"SOLD", 13.0)], 30.0, BLUE),
    (b"TopSecret", &[(b"TOP SECRET", 14.0)], 26.0, RED),
];
const RED: [f64; 3] = [239.0, 64.0, 35.0];
const GREEN: [f64; 3] = [47.0, 174.0, 73.0];
const BLUE: [f64; 3] = [0.0, 114.0, 188.0];

/// One rounded rectangle of the `Stamp` frame (§1.6.14): a move, per corner a segment and one
/// curve with arms 0.55228475·r, closed.
fn rounded(text: &mut Text, [x0, y0, x1, y1]: [f64; 4], r: f64) {
    let k = 0.552_284_75 * r;
    text.nums(&[x0 + r, y0]).op("m").nums(&[x1 - r, y0]).op("l");
    text.nums(&[x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r])
        .op("c");
    text.nums(&[x1, y1 - r]).op("l");
    text.nums(&[x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1])
        .op("c");
    text.nums(&[x0 + r, y1]).op("l");
    text.nums(&[x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r])
        .op("c");
    text.nums(&[x0, y0 + r]).op("l");
    text.nums(&[x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0])
        .op("c h");
}

impl Reader<'_> {
    /// A string key of `value`: absent or a loop `Some(None)`; another type `None`.
    fn string(
        &self,
        reads: &mut dyn Resolve,
        value: &Value,
        key: &'static [u8],
    ) -> Result<Option<Option<Vec<u8>>>, Error> {
        Ok(match self.at(reads, value, key)? {
            Key::Absent | Key::Loop => Some(None),
            Key::Found(found) => match found.object() {
                Some(Object::Str(bytes)) if found.stream().is_none() => {
                    reads.charge(bytes.len())?;
                    Some(Some(bytes.clone()))
                }
                _ => None,
            },
        })
    }

    /// An integer key: absent or a loop `Some(None)`; another type `None`.
    fn integer(
        &self,
        reads: &mut dyn Resolve,
        key: &'static [u8],
    ) -> Result<Option<Option<i64>>, Error> {
        Ok(match self.key(reads, key)? {
            Key::Absent | Key::Loop => Some(None),
            Key::Found(found) => match found.object() {
                Some(Object::Int(value)) if found.stream().is_none() => Some(Some(*value)),
                _ => None,
            },
        })
    }

    /// `FreeText` (P2 E4–E6): at `/CA` (else `/ca`) the `/C` background, the border and the
    /// callout in the colour T, then the `/Contents` text in T.
    pub(super) fn free_text(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        // `/RD` in ISO 32000-2 Table 177 order (left, top, right, bottom) for the background, the
        // border and the text field; gs reads left, bottom, right, top (`rd_ft_gs`), a departure
        // by the standard with a note where top and bottom differ.
        let (rect, rd_note) = match self.key(reads, b"RD")? {
            Key::Absent => (self.rect, false),
            Key::Loop => return Ok(None),
            Key::Found(found) => match numbers_of(reads, &found)? {
                Some(rd)
                    if let &[left, top, right, bottom] = rd.as_slice()
                        && rd.iter().all(|v| v.is_finite() && *v >= 0.0) =>
                {
                    let [l, b, r, t] = self.rect;
                    let inner = [l + left, b + bottom, r - right, t - top];
                    if inner[0] >= inner[2] || inner[1] >= inner[3] {
                        return Ok(None);
                    }
                    (inner, top != bottom)
                }
                _ => return Ok(None),
            },
        };
        let background = self.paint(reads, b"C")?;
        // `/BS` that loops, the background alone.
        let style = match self.style(reads)? {
            None if self.loops(b"BS") => Some((0.0, Vec::new())),
            style => style,
        };
        let Some((w, dash)) = style else {
            return Ok(None);
        };
        let opacities = self.opacities(reads)?;
        // gs: `/CA`, else `/ca`, on every part (measure `s358_own`).
        let differs = |on: bool| {
            if on {
                self.marks.differs.set(true);
            }
        };
        self.marks.fills.set(true);
        // A `/Contents` not a string (`ft_ct_num`), a `/CL` not 4 or 6 numbers (`ft_cl5`), a
        // `/Rotate` not a number (`ft_rot_name`) stop gs; what came before stays. The index of
        // the text in `OWN_STOP`.
        let mut stops = Vec::new();
        let contents = match self.string(reads, self.value, b"Contents")? {
            Some(contents) => contents,
            None => {
                stops.push(0);
                None
            }
        };
        if let Key::Found(found) = self.key(reads, b"CL")?
            && numbers_of(reads, &found)?.is_some_and(|points| !matches!(points.len(), 4 | 6))
        {
            stops.push(1);
        }
        let (da, has_da) = match self.key(reads, b"DA")? {
            Key::Absent | Key::Loop => (Da::default(), false),
            Key::Found(found) => match found.object() {
                Some(Object::Str(bytes)) => {
                    reads.charge(bytes.len())?;
                    match da_scan(bytes, &[b"w", b"d", b"J", b"j"], true) {
                        Some(da) => (da, true),
                        None => return Ok(None),
                    }
                }
                _ => return Ok(None),
            },
        };
        // The other operators change gs's border: not measured;
        // with text the text state operators are not measured either.
        // The text state operators are kept for the text.
        if da.other || (contents.is_some() && da.line_other) {
            return Ok(None);
        }
        self.marks.last_gray.set(da.last_gray);
        self.marks.short_color.set(da.short_color);
        //
        //
        let mut rotate_real = false;
        let rotate = match self.integer(reads, b"Rotate")? {
            Some(rotate) => rotate,
            None => match self.key(reads, b"Rotate")? {
                Key::Found(found)
                    if found.stream().is_none()
                        && matches!(found.object(), Some(Object::Real(value))
                            if value.value().is_finite()
                                && value.value().fract() == 0.0
                                && value.value().abs() < 1e9) =>
                {
                    rotate_real = true;
                    found
                        .object()
                        .and_then(super::number)
                        .map(|value| value as i64)
                }
                // A real with a fraction as no number.
                Key::Found(found)
                    if contents.is_some()
                        && (found.stream().is_some()
                            || found
                                .object()
                                .and_then(super::number)
                                .is_none_or(|value| value.fract() != 0.0)) =>
                {
                    stops.push(2);
                    None
                }
                _ => return Ok(None),
            },
        };
        if stops.len() > 1 {
            return Ok(None);
        }
        let callout = if stops.first() == Some(&1) || self.loops(b"CL") {
            Some(None)
        } else {
            self.callout(reads)?
        };
        let Some(callout) = callout else {
            return Ok(None);
        };
        let tailed = (callout.as_ref()).is_some_and(|callout| callout.name != b"None");
        if tailed && self.looped(reads)?.is_some() {
            return Ok(None);
        }
        // By Table 166; with an ending always in pieces.
        let split = opacities.split() || (tailed && opacities.faded());
        // E11: a wrong `/C` is read first, nothing is drawn.
        let background = match background {
            Paint::Wrong => return Ok(self.halted(Vec::new(), b"C")),
            background => background,
        };
        // Ended before the border.
        let ended = self.loops(b"BS") || self.loops(b"DA");
        // The colour T (P2 E4, A60): the last fill colour of `/DA`; without one, the `/C`
        // colour; without `/C` or without `/DA`, the initial black.
        let color = match (&da.fill, &background) {
            (Some(fill), _) => Some(fill.clone()),
            (None, Paint::Set(color)) if has_da && da.space.is_none() => Some(color.clone()),
            _ => None,
        };
        let [l, b, r, t] = rect;
        let mut text = Text::default();
        if let Paint::Set(fill) = &background {
            differs(opacities.fill != opacities.gs);
            text.color(fill, false)
                .nums(&[l, b, r - l, t - b])
                .op("re f");
        }
        if ended {
            return Ok(Some(OwnDrawing {
                pieces: text.piece(opacities.fill).into_iter().collect(),
                note: None,
                font: None,
            }));
        }
        // gs styles the lines by them beside `/CL`.
        self.marks
            .da_line
            .set(da.line_style && self.has(reads, b"CL")?);
        differs((w > 0.0 || callout.is_some()) && opacities.stroke != opacities.gs);
        differs(tailed && opacities.faded());
        let mut pieces = Vec::new();
        if split {
            pieces.extend(std::mem::take(&mut text).piece(opacities.fill));
        }
        // A `cm` of `/DA` applies to all after it.
        let mut cm = String::new();
        if let Some(matrix) = &da.cm {
            let mut written = Text::default();
            written.nums(matrix).op("cm");
            cm = written.0;
            text.0.push_str(&cm);
        }
        if (w > 0.0 || callout.is_some())
            && let Some(color) = &color
        {
            text.color(color, true);
        }
        if w > 0.0 {
            text.dash(&dash)
                .nums(&[w])
                .op("w")
                .nums(&[l + w / 2.0, b + w / 2.0, r - l - w, t - b - w])
                .op("re S");
        }
        let mut note = None;
        if let Some(callout) = &callout {
            if !dash.is_empty() && w > 0.0 {
                text.op("[] 0 d");
            }
            text.op("1 w").path(&callout.points).op("S");
            let &[x1, y1, x2, y2, ..] = callout.points.as_slice() else {
                return Ok(None);
            };
            let alpha = libm::atan2(y2 - y1, x2 - x1).to_degrees() + 180.0;
            let mut at = Text::default();
            at.at(x1, y1, alpha).dash(&dash).nums(&[w]).op("w");
            let fill = match (&callout.fill, callout.fill_wrong) {
                (_, true) => Fill::Wrong,
                (Some(fill), _) => Fill::Set(fill),
                (None, _) => Fill::No,
            };
            if split {
                pieces.extend(std::mem::take(&mut text).piece(opacities.stroke));
                let mut prefix = Text(cm.clone());
                if let Some(color) = &color {
                    prefix.color(color, true);
                }
                prefix.0.push_str(&at.0);
                ending_split(
                    &mut pieces,
                    &prefix,
                    &callout.name,
                    callout.size,
                    fill,
                    None,
                    opacities,
                );
            } else {
                text.op("q").0.push_str(&at.0);
                ending(&mut text, &callout.name, callout.size, fill, None);
                text.op("Q");
            }
            note = callout.note;
        }
        pieces.extend(text.piece(opacities.stroke));
        // T in a named space: nothing before set the colour of strokes, no piece fills without
        // its own.
        if let Some(space) = &da.space {
            for piece in &mut pieces {
                piece.kind = OwnKind::Stroked(space.clone());
            }
        }
        // The text is not drawn.
        let cut = [b"Contents".as_slice(), b"Rotate", b"CL", b"LE"]
            .iter()
            .any(|key| self.loops(key));
        if cut || !stops.is_empty() {
            if note.is_some() || rotate_real || da.unknown || rd_note {
                return Ok(None);
            }
            return Ok(match stops.first() {
                Some(&index) => self.stopped(pieces, index),
                None => Some(OwnDrawing {
                    pieces,
                    note: None,
                    font: None,
                }),
            });
        }
        if let Some(bytes) = contents {
            let (font, size) = match (&da.font, da.size) {
                (Some(name), Some((size, _))) => (
                    OwnTextFont::Da {
                        name: name.clone(),
                        widget: false,
                    },
                    size,
                ),
                (Some(_), None) => return Ok(None),
                (None, _) => (OwnTextFont::Named("Helvetica"), 12.0),
            };
            if !size.is_finite() {
                return Ok(None);
            }
            // A turned text takes no margin; any other angle is upright (`/Rotate` of -90 or 450).
            let (prefix, field) = match turned([l, b, r, t], rotate.unwrap_or(0)) {
                ("", _) => ("", [l + 2.0, b + 2.0, r - 2.0, t - 2.0]),
                turned => turned,
            };
            // ISO 32000-2 12.7.4.3, to which Table 177 sends the `/DA`: a size of zero is the
            // reader's; gs shows no text (A53).
            let auto = size == 0.0;
            let size = if auto {
                let [_, bottom, _, top] = self.rect;
                f64::min(12.0, 0.75 * (top - bottom))
            } else {
                size
            };
            if size != 0.0 {
                let shown = OwnText {
                    font,
                    size,
                    color: color.clone(),
                    space: da.space.clone(),
                    state: da.state.clone(),
                    prefix: format!("{cm}{prefix}"),
                    layout: OwnLayout::Formatted { field },
                    bytes,
                    auto_size: auto,
                    last_gray: false,
                    short_color: false,
                };
                differs(opacities.fill != opacities.gs);
                pieces.push(piece(shown, opacities.fill));
            }
        }
        if rd_note {
            if note.is_some() {
                return Ok(None);
            }
            note = Some(BorderNote {
                code: "pdf.by_standard",
                text: super::OWN_FREETEXT_RD_ORDER,
            });
        }
        if rotate_real {
            if note.is_some() || da.unknown {
                return Ok(None);
            }
            note = Some(BorderNote {
                code: "pdf.gs_repair",
                text: OWN_FREETEXT_ROTATE,
            });
        }
        let font = if da.unknown {
            if note.is_some() {
                return Ok(None);
            }
            note = Some(BorderNote {
                code: "pdf.gs_repair",
                text: OWN_FREETEXT_DA,
            });
            None
        } else {
            da.font.map(|name| OwnFont {
                name: Some(name),
                missing: OWN_FREETEXT_FONT,
            })
        };
        Ok(Some(OwnDrawing { pieces, note, font }))
    }

    /// The callout of a `FreeText` (P2 E5): `/CL` absent, or `/IT` absent, `/FreeText`,
    /// `/FreeTextTypeWriter`: `Some(None)`; `/CL` of 4 or 6 numbers with `/IT /FreeTextCallout`:
    /// the polyline, its ending (`/LE` a name, or an array whose first item is a name, with its
    /// note), size (`/BS /W`, 1 without `/BS`) and `/IC`; any other shape `None`.
    fn callout(&self, reads: &mut dyn Resolve) -> Result<Option<Option<Callout>>, Error> {
        let Key::Found(found) = self.key(reads, b"CL")? else {
            return Ok(Some(None));
        };
        let points = match numbers_of(reads, &found)? {
            Some(points)
                if matches!(points.len(), 4 | 6) && points.iter().all(|p| p.is_finite()) =>
            {
                points
            }
            _ => return Ok(None),
        };
        // An `/IT` other than `/FreeTextCallout` is read as absent.
        //
        match self.key(reads, b"IT")? {
            Key::Found(it) if it.object().and_then(Object::as_name) == Some(b"FreeTextCallout") => {
            }
            _ => return Ok(Some(None)),
        }
        let mut notes = Vec::new();
        let name = match self.key(reads, b"LE")? {
            Key::Absent | Key::Loop => b"None".to_vec(),
            Key::Found(le) => match le.object() {
                Some(Object::Name(name)) => name.as_bytes().to_vec(),
                Some(Object::Array(items)) if !items.is_empty() => {
                    let first = match le.item(0) {
                        Some(item) => reads.resolve(item)?,
                        None => None,
                    };
                    match first.as_ref().and_then(Value::object) {
                        Some(Object::Name(name)) => {
                            notes.push(OWN_FREETEXT_LE);
                            name.as_bytes().to_vec()
                        }
                        _ => return Ok(None),
                    }
                }
                _ => return Ok(None),
            },
        };
        let (fill, fill_wrong) = match self.paint(reads, b"IC")? {
            Paint::Set(color) => (Some(color), false),
            Paint::Not if !self.has(reads, b"IC")? => (None, false),
            Paint::Not => return Ok(None),
            Paint::Wrong if self.loops(b"IC") => (None, false),
            Paint::Wrong => {
                notes.push(OWN_FREETEXT_IC);
                (None, true)
            }
        };
        // An `/IC` that loops, all but the ending.
        let name = if self.loops(b"IC") {
            notes.clear();
            b"None".to_vec()
        } else {
            name
        };
        let size = match self.key(reads, b"BS")? {
            Key::Absent | Key::Loop => 1.0,
            Key::Found(_) => match self.style(reads)? {
                Some((w, _)) => w,
                None => return Ok(None),
            },
        };
        if notes.len() > 1 {
            return Ok(None);
        }
        Ok(Some(Some(Callout {
            points,
            name,
            size,
            fill,
            fill_wrong,
            note: notes.first().map(|text| BorderNote {
                code: "pdf.gs_reading",
                text,
            }),
        })))
    }

    /// The `Widget` field text (P2 E7) after P1's `/MK` piece: a widget `/Tx` or `/Ch` with its
    /// own `/T` and string `/V`, without `/Parent`; `/MK` may be absent.
    pub(super) fn field(
        &self,
        reads: &mut dyn Resolve,
        mk: Option<Value>,
        value: Vec<u8>,
        opacities: Opacities,
    ) -> Result<Option<OwnDrawing>, Error> {
        let Some(da) = self.string(reads, self.value, b"DA")? else {
            return Ok(None);
        };
        // A `/Q` or `/Ff` not an integer stops gs after the `/MK` parts.
        //
        let mut stops = Vec::new();
        let mut integer = |reads: &mut dyn Resolve, key: &'static [u8], index| {
            self.integer(reads, key).map(|value| {
                value.unwrap_or_else(|| {
                    stops.push(index);
                    None
                })
            })
        };
        let (q, ff) = (integer(reads, b"Q", 3)?, integer(reads, b"Ff", 4)?);
        if stops.len() > 1 {
            return Ok(None);
        }
        let mut pieces = Vec::new();
        // No marks: a null is the absent key (7.3.9) and a loop takes no widget away.
        let turn = match &mk {
            Some(mk) => match Self::look(reads, mk, b"R")?.0 {
                Key::Absent => Some(0),
                Key::Found(found) => match found.object() {
                    Some(Object::Int(degrees)) if found.stream().is_none() => {
                        (degrees % 90 == 0).then_some(degrees.rem_euclid(360))
                    }
                    _ => None,
                },
                Key::Loop => None,
            },
            None => Some(0),
        };
        if let Some(mk) = mk {
            let Some(drawing) = self.on(&mk).mk(reads, opacities)? else {
                return Ok(None);
            };
            if self.marks.halt.get().is_some() || self.loops(b"BG") || self.loops(b"BC") {
                return Ok(Some(drawing));
            }
            pieces = drawing.pieces;
        }
        if let Some(&index) = stops.first() {
            return Ok(self.stopped(pieces, index));
        }
        // The `/MK` colours alone.
        if self.loops(b"DA") || self.loops(b"Q") || self.loops(b"Ff") {
            return Ok(Some(OwnDrawing {
                pieces,
                note: None,
                font: None,
            }));
        }
        let note = (q == Some(2)).then_some(BorderNote {
            code: "pdf.by_standard",
            text: super::OWN_WIDGET_Q2,
        });
        pieces.push(OwnPiece {
            text: String::new(),
            opacity: opacities.fill,
            kind: OwnKind::Field(Box::new(OwnField {
                value,
                da,
                q,
                ff,
                rect: self.rect,
                turn,
            })),
        });
        Ok(Some(OwnDrawing {
            pieces,
            note,
            font: Some(OwnFont {
                name: None,
                missing: OWN_WIDGET_FONT,
            }),
        }))
    }

    /// `Popup` with `/Open true` (P2 E8): the white window and its frame, the `/Contents` of D,
    /// the title bar in the colour of D, the `/T` of D; D the page: the window and its frame,
    /// then the stop (A65).
    pub(super) fn popup(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        match self.key(reads, b"Open")? {
            Key::Found(open) if matches!(open.object(), Some(Object::Bool(true))) => {}
            _ => return Ok(None),
        }
        let dict = |found: Key| match found {
            Key::Found(found) if found.stream().is_none() && found.dict().is_some() => Some(found),
            _ => None,
        };
        let parent = self.key(reads, b"Parent")?;
        if matches!(parent, Key::Loop) {
            return Ok(None);
        }
        let (source, page) = match dict(parent) {
            Some(parent) => (parent, false),
            None => match dict(self.key(reads, b"P")?) {
                Some(page) => (page, true),
                None => (self.value.clone(), false),
            },
        };
        let color = match self.on(&source).paint(reads, b"C")? {
            Paint::Wrong => return Ok(self.halted(Vec::new(), b"C")),
            Paint::Not => vec![1.0, 1.0, 0.0],
            Paint::Set(color) => color,
        };
        let [l, b, r, t] = self.rect;
        let mut window = Text::default();
        window
            .op("0.05 w 1 g")
            .nums(&[l, b, r - l, t - b])
            .op("re f 0 G")
            .nums(&[l, b, r - l, t - b])
            .op("re S");
        let window = window.piece(None).into_iter().collect();
        let contents = match self.at(reads, &source, b"Contents")? {
            Key::Found(found) if page && found.stream().is_some() => {
                self.marks.halt.set(Some(OWN_POPUP_PAGE));
                return Ok(Some(OwnDrawing {
                    pieces: window,
                    note: None,
                    font: None,
                }));
            }
            // The page `/Contents` an array, as a stream.
            Key::Found(found) if page && matches!(found.object(), Some(Object::Array(_))) => {
                self.marks.halt.set(Some(OWN_POPUP_PAGE));
                return Ok(Some(OwnDrawing {
                    pieces: window,
                    note: None,
                    font: None,
                }));
            }
            _ if page => return Ok(None),
            // D6 (`pp_ct_num`): a `/Contents` not a string, the window, then the stop.
            Key::Found(_) if self.string(reads, &source, b"Contents")?.is_none() => {
                return Ok(self.stopped(window, 5));
            }
            //
            Key::Loop => {
                return Ok(Some(OwnDrawing {
                    pieces: window,
                    note: None,
                    font: None,
                }));
            }
            _ => self.string(reads, &source, b"Contents")?,
        };
        // D6 (`pp_t_num`): a `/T` not a string, all but the title, then the stop.
        let (title, title_stop) = match self.string(reads, &source, b"T")? {
            Some(title) => (title, false),
            None => (None, true),
        };
        let Some(contents) = contents else {
            return Ok(None);
        };
        let mut pieces: Vec<OwnPiece> = window;
        let black = Some(vec![0.0]);
        let named = |bytes: Vec<u8>, layout: OwnLayout| OwnText {
            font: OwnTextFont::Named("Helvetica"),
            size: 9.0,
            color: black.clone(),
            space: None,
            state: Vec::new(),
            prefix: String::new(),
            layout,
            bytes,
            auto_size: false,
            last_gray: false,
            short_color: false,
        };
        if let Some(bytes) = contents {
            let shown = named(
                bytes,
                OwnLayout::Formatted {
                    field: [l + 3.0, b + 3.0, r - 3.0, t - 18.0],
                },
            );
            pieces.push(piece(shown, None));
        }
        let mut bar = Text::default();
        bar.op("0.05 w")
            .color(&color, false)
            .nums(&[l, t - 15.0, r - l, 15.0])
            .op("re f 0 G")
            .nums(&[l, t - 15.0, r - l, 15.0])
            .op("re S");
        pieces.extend(bar.piece(None));
        if title_stop {
            return Ok(self.stopped(pieces, 6));
        }
        if let Some(bytes) = title {
            let shown = named(
                bytes,
                OwnLayout::Title {
                    x0: l,
                    width: r - l,
                    y: t - 11.0,
                },
            );
            pieces.push(piece(shown, None));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note: None,
            font: None,
        }))
    }

    /// `Stamp` (P2 E9): one of the 14 names drawn under the stamp matrix, the frames and the
    /// captions; no `/Name`: nothing to draw.
    pub(super) fn stamp(&self, reads: &mut dyn Resolve) -> Result<Option<OwnDrawing>, Error> {
        let found = match self.key(reads, b"Name")? {
            Key::Absent => {
                self.marks.empty.set(true);
                return Ok(Some(OwnDrawing {
                    pieces: Vec::new(),
                    note: None,
                    font: None,
                }));
            }
            Key::Loop => return Ok(None),
            Key::Found(found) => found,
        };
        let Some(&(_, lines, size, rgb)) = found
            .object()
            .and_then(Object::as_name)
            .and_then(|name| STAMPS.iter().find(|stamp| stamp.0 == name))
        else {
            // A name outside the 14, nothing, a note. D6 (`st_name_str`): a string,
            // nothing, then the stop.
            if matches!(found.object(), Some(Object::Str(_))) && found.stream().is_none() {
                return Ok(self.stopped(Vec::new(), 8));
            }
            if found.object().and_then(Object::as_name).is_some() {
                self.marks.empty.set(true);
                return Ok(Some(OwnDrawing {
                    pieces: Vec::new(),
                    note: Some(BorderNote {
                        code: "pdf.gs_repair",
                        text: super::OWN_STAMP_UNKNOWN,
                    }),
                    font: None,
                }));
            }
            return Ok(None);
        };
        let fill = self.opacities(reads)?.fill;
        let [l, b, r, t] = self.rect;
        let s = ((t - b) / 50.0).min((r - l) / 190.0);
        let s = if s <= 0.0 || !s.is_finite() { 1.0 } else { s };
        let angle = libm::atan2(2.0, 190.0);
        let (sin, cos) = (libm::sin(angle), libm::cos(angle));
        let mut prefix = Text::default();
        prefix
            .nums(&[1.0, 0.0, 0.0, 1.0, (l + r) / 2.0, (b + t) / 2.0])
            .op("cm")
            .nums(&[s, 0.0, 0.0, s, 0.0, 0.0])
            .op("cm 1 0 0 1 -95 -25 cm")
            .nums(&[cos, sin, -sin, cos, 0.0, 0.0])
            .op("cm");
        let prefix = prefix.0;
        let color: Vec<f64> = rgb.iter().map(|part| part / 255.0).collect();
        let frame = |text: &mut Text| {
            rounded(text, [0.0, 0.0, 190.0, 47.0], 6.0);
            rounded(text, [5.0, 4.0, 185.0, 43.0], 5.0);
            text.op("f*");
        };
        let mut text = Text(prefix.clone());
        text.op("q 1 0 0 1 1 -1 cm 0.75 g");
        frame(&mut text);
        text.op("Q").color(&color, false);
        frame(&mut text);
        let mut pieces: Vec<OwnPiece> = text.piece(fill).into_iter().collect();
        for &(caption, y) in lines {
            pieces.push(piece(
                OwnText {
                    font: OwnTextFont::Named("Times-Bold"),
                    size,
                    color: Some(color.clone()),
                    space: None,
                    state: Vec::new(),
                    prefix: prefix.clone(),
                    layout: OwnLayout::Caption { y },
                    bytes: caption.to_vec(),
                    auto_size: false,
                    last_gray: false,
                    short_color: false,
                },
                fill,
            ));
        }
        Ok(Some(OwnDrawing {
            pieces,
            note: Some(BorderNote {
                code: "pdf.gs_repair",
                text: OWN_STAMP,
            }),
            font: None,
        }))
    }
}

/// The callout of a `FreeText` (P2 E5).
struct Callout {
    points: Vec<f64>,
    name: Vec<u8>,
    size: f64,
    fill: Option<Vec<f64>>,
    fill_wrong: bool,
    note: Option<BorderNote>,
}
