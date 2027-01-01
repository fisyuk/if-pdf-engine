//! The text of own appearances: the glyphs of the marked-box query.
//!
use crate::font::{Glyph, GlyphGs};

/// The resolution of the space in which the height h of "Hy" and the width W of a caption are
/// measured: 720 ppi with no page matrix.
pub const MARK_PPI: f64 = 720.0;

/// The largest size, in points, at which "Hy" is measured by a gauge (measure `s381_sizes`): to it
/// the gauges of the engine are at most 0.1 pt from those of gs in every font and at every `Tz`;
/// above it h is the one of this size times |size| / 97.
pub const MARK_SIZE: f64 = 97.0;

/// One code of a [`crate::Sink::marked`] query.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MarkCode {
    /// The glyph choice: a byte of a simple font, a CID of a Type 0 one.
    pub(crate) code: u32,
    pub(crate) raw: u64,
    pub(crate) len: usize,
    /// The horizontal width in thousandths of the text unit.
    pub(crate) width: f64,
    /// Under a vertical font its advance w1y in thousandths, downwards below 0.
    pub(crate) down: Option<f64>,
}

/// The glyphs of a [`crate::Sink::marked`] query: the one-byte codes `codes` of a simple font
/// shown at `size` with the horizontal scaling `tz` (percent) from the origin of the space of
/// [`MARK_PPI`], the y axis down; `widths` the width of each code in thousandths of the text
/// unit, as `/Widths`.
pub fn marking_glyphs(codes: &[u8], widths: &[f64], size: f64, tz: f64) -> Vec<Glyph> {
    let codes: Vec<MarkCode> = codes
        .iter()
        .zip(widths)
        .map(|(&code, &width)| MarkCode {
            code: u32::from(code),
            raw: u64::from(code),
            len: 1,
            width,
            down: None,
        })
        .collect();
    mark_codes(&codes, size, tz, &|_, _| None)
}

/// [`marking_glyphs`] of the codes of any font; `shift` the shift of a glyph origin under a
/// vertical font ([`crate::Font::vertical_shift`]). The gs chain as the interpreter keeps it:
/// the show matrix in `f32`, each origin `round½↑(v·256)` of the current point, each advance
/// truncated to 24.8.
pub(crate) fn mark_codes(
    codes: &[MarkCode],
    size: f64,
    tz: f64,
    shift: &dyn Fn(u32, [f32; 6]) -> Option<[i64; 2]>,
) -> Vec<Glyph> {
    let scale = MARK_PPI / 72.0;
    let matrix = [
        (size * tz / 100.0 * scale) as f32,
        0.0,
        0.0,
        (-size * scale) as f32,
        0.0,
        0.0,
    ];
    let step =
        |thousandths: f64, unit: f32| (thousandths / 1000.0 * f64::from(unit) * 256.0).trunc();
    let mut point = [0.0f64; 2];
    let mut glyphs = Vec::with_capacity(codes.len());
    for code in codes {
        let mut origin = point.map(|v| (v * 256.0 + 0.5).floor() as i64);
        if code.down.is_some()
            && let Some(by) = shift(code.code, matrix)
        {
            origin = [
                origin[0].saturating_add(by[0]),
                origin[1].saturating_add(by[1]),
            ];
        }
        glyphs.push(Glyph {
            code: code.code,
            raw: code.raw,
            len: u8::try_from(code.len).unwrap_or(u8::MAX),
            width: Some(code.width),
            matrix: None,
            gs: Some(GlyphGs { origin, matrix }),
        });
        match code.down {
            Some(down) => point[1] += step(down, matrix[3]) / 256.0,
            None => point[0] += step(code.width, matrix[0]) / 256.0,
        }
    }
    glyphs
}

/// A number of a text piece as gs prints it, 6 significant digits (`%g`); a value whose `%g`
/// form has an exponent is written as its rounding in plain decimal (gs draws it at the
/// value).
pub fn own_number(value: f64) -> String {
    if value == 0.0 || !value.is_finite() {
        return "0".into();
    }
    let rounded = format!("{value:.5e}");
    let (mantissa, exponent) = rounded.rsplit_once('e').unwrap_or((&rounded, "0"));
    let exponent: i64 = exponent.parse().unwrap_or_default();
    if exponent > 5 {
        // Above 10^6 the 6 digits of the mantissa, then zeros up to the units.
        let mut text: String = mantissa.chars().filter(|c| *c != '.').collect();
        text.push_str(&"0".repeat(usize::try_from(exponent - 5).unwrap_or_default()));
        return text;
    }
    let decimals = usize::try_from(5 - exponent).unwrap_or_default();
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').into();
    }
    if text == "-0" { "0".into() } else { text }
}

/// The hexadecimal string of `bytes`.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len() + 2);
    text.push('<');
    for byte in bytes {
        text.push_str(&format!("{byte:02X}"));
    }
    text.push('>');
    text
}

/// The bytes one show of a text piece takes (measures `s308_t0`, `s308b_t0`): each show
/// is a string of its own for the CMap of the font.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OwnUnit {
    /// The whole string: a one-line text.
    Whole,
    /// One byte: a formatted text of codes.
    Byte,
    /// The code of one character, by the lengths listed, 0 a line break: a formatted text of
    /// characters. In a comb 0 is a character that no font has.
    Codes(Vec<u8>),
    /// A text of characters some of which are of stand-in fonts.
    Faced(Faced),
}

/// The codes of a text in several fonts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Faced {
    /// The length of the code of each character, 0 a line break, in a comb a character that no font
    /// has.
    pub(crate) lengths: Vec<u8>,
    /// The font of each: 0, that of the text, or one more than the place in `faces`.
    pub(crate) by: Vec<u8>,
    pub(crate) faces: Vec<crate::own_faces::Face>,
    /// The Liberation face for the font of the text, whose "Hy" is the height where that font marks
    /// nothing.
    pub(crate) name: &'static str,
}

/// The codes of `bytes` by their `lengths`.
pub(crate) fn coded<'b>(bytes: &'b [u8], lengths: &[u8]) -> impl Iterator<Item = &'b [u8]> {
    let mut rest = bytes;
    lengths.iter().map(move |length| {
        let (part, after) = rest.split_at(rest.len().min(usize::from(*length)));
        rest = after;
        part
    })
}

impl OwnUnit {
    /// The number of the characters of the comb text `bytes`, each one byte where the unit is the
    /// whole of it.
    pub(crate) fn characters(&self, bytes: &[u8]) -> usize {
        match self {
            OwnUnit::Whole | OwnUnit::Byte => bytes.len(),
            OwnUnit::Codes(lengths) | OwnUnit::Faced(Faced { lengths, .. }) => lengths.len(),
        }
    }

    /// The unit of the same text on one line: no characters without a code.
    pub(crate) fn on_a_line(self) -> OwnUnit {
        match self {
            OwnUnit::Faced(mut faced) => {
                let kept = (faced.lengths.iter().zip(&faced.by)).filter(|(length, _)| **length > 0);
                (faced.lengths, faced.by) = kept.unzip();
                OwnUnit::Faced(faced)
            }
            _ => OwnUnit::Whole,
        }
    }

    /// The shows of `bytes`.
    pub(crate) fn parts<'b>(&self, bytes: &'b [u8]) -> Vec<&'b [u8]> {
        match self {
            OwnUnit::Whole => bytes.chunks(bytes.len().max(1)).collect(),
            OwnUnit::Byte => bytes.chunks(1).collect(),
            OwnUnit::Codes(lengths) | OwnUnit::Faced(Faced { lengths, .. }) => {
                coded(bytes, lengths).collect()
            }
        }
    }

    /// Whether the unit `part` ends a line of a formatted text.
    fn breaks(&self, part: &[u8]) -> bool {
        part.is_empty() || (*self == OwnUnit::Byte && matches!(part, [b'\r' | b'\n']))
    }
}

/// What a show of one unit does to the position, in text space, its size and `Tz` applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OwnShow {
    /// The advance with `Tc` and `Tw`; 0 under a vertical font (D4).
    pub advance: f64,
    /// The `Tw` of a byte 20 that is an incomplete code: gs adds it, the show operator does not
    /// (ISO 32000-2 9.3.3: a single-byte code 32), so the content does (D1); else 0.
    pub word: f64,
}

/// The lines of a formatted text: unit by unit; CR or LF on an empty line writes a break with no
/// character at once, else ends the line; a unit whose advance takes x beyond `width` starts a new
/// line unless it is the first of its line.
pub(crate) fn formatted_lines<'b>(
    bytes: &'b [u8],
    unit: &OwnUnit,
    width: f64,
    advance: &dyn Fn(&[u8]) -> f64,
) -> Vec<Vec<&'b [u8]>> {
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut x = 0.0;
    for part in unit.parts(bytes) {
        if unit.breaks(part) {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
            continue;
        }
        let step = advance(part);
        if x + step > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
        }
        line.push(part);
        x += step;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The longest number of [`own_number`]: the smallest `f64` has 329 decimals.
const NUMBER_MAX: usize = 340;

/// What [`opening`] writes at most.
fn opening_bound(text: &ifpdf_model::OwnText) -> usize {
    let numbers = (text.color.iter().flatten().copied())
        .chain(text.state.iter().map(|(value, _)| *value))
        .map(|value| own_number(value).len() + 4);
    text.prefix.len() + numbers.sum::<usize>()
}

/// The colour operator of the text.
fn colored(out: &mut String, color: &[f64]) {
    for part in color {
        out.push_str(&own_number(*part));
        out.push(' ');
    }
    out.push_str(match color.len() {
        1 => "g ",
        3 => "rg ",
        _ => "k ",
    });
}

/// The content of a text piece of one, two or three positions up to its first `Td`.
fn opening(text: &ifpdf_model::OwnText) -> String {
    let mut out = format!("q {}", text.prefix);
    if let Some(fill) = &text.color {
        colored(&mut out, fill);
    }
    for (value, op) in &text.state {
        out.push_str(&format!("{} {op} ", own_number(*value)));
    }
    out.push_str("BT ");
    out
}

/// Where the first line of a text that is no caption starts: `h` the height of "Hy", `along` the
/// advance of a text of one line.
pub(crate) fn first_line(layout: &ifpdf_model::OwnLayout, h: f64, along: f64) -> [f64; 2] {
    use ifpdf_model::OwnLayout;
    let middle = |y0: f64, y1: f64| y0 + (y1 - y0 - h) / 2.0 + (h + 6.0) / 10.0;
    match *layout {
        OwnLayout::Line { field, centred } => {
            let [x0, y0, x1, y1] = field;
            let x = if centred {
                x0 + (x1 - x0 - along) / 2.0
            } else {
                x0 + 2.0
            };
            [x, middle(y0, y1)]
        }
        OwnLayout::Right { field } => {
            let [_, y0, x1, y1] = field;
            [x1 - 2.0 - along, middle(y0, y1)]
        }
        OwnLayout::Comb { field, .. } => {
            let [x0, y0, _, y1] = field;
            [x0, middle(y0, y1)]
        }
        OwnLayout::Title { x0, width, y } => [x0 + (width - along) / 2.0, y],
        OwnLayout::Formatted { field } => {
            let [x0, _, _, y1] = field;
            [x0, y1 - h]
        }
        OwnLayout::Caption { y } => [0.0, y],
    }
}

/// A comb of `n` characters ([`ifpdf_model::OwnLayout::Comb`]): the places of its cells.
struct Comb {
    /// The middle of the cell of the first character.
    middle: f64,
    /// The width of a cell.
    step: f64,
}

impl Comb {
    /// `None`: another layout.
    fn of(layout: &ifpdf_model::OwnLayout, n: usize) -> Option<Comb> {
        let ifpdf_model::OwnLayout::Comb { field, cells, q } = *layout else {
            return None;
        };
        let [x0, _, x1, _] = field;
        let free = cells.saturating_sub(i64::try_from(n).unwrap_or(i64::MAX));
        let first = match q {
            1 => free.div_euclid(2),
            2 => free,
            _ => 0,
        };
        let step = (x1 - x0) / cells as f64;
        Some(Comb {
            middle: x0 + (first as f64 + 0.5) * step,
            step,
        })
    }

    /// Where the character `index` of the advance `advance` begins.
    fn start(&self, index: usize, advance: f64) -> f64 {
        self.middle + index as f64 * self.step - advance / 2.0
    }
}

/// A run of codes of one font in a text of several fonts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Segment {
    /// The font, as in [`Faced::by`].
    pub(crate) by: u8,
    pub(crate) at: [f64; 2],
    pub(crate) bytes: Vec<u8>,
}

impl Segment {
    /// A bound of the length of [`Segment::content`].
    pub(crate) fn bound(&self, text: &ifpdf_model::OwnText) -> usize {
        opening_bound(text) + 2 * NUMBER_MAX + 40 + 2 * self.bytes.len()
    }

    /// The content of the text piece of the segment of `text`.
    pub(crate) fn content(&self, text: &ifpdf_model::OwnText) -> String {
        let [x, y] = self.at.map(own_number);
        format!("{}{x} {y} Td {} Tj ET Q", opening(text), hex(&self.bytes))
    }
}

/// The segments of a text in several fonts, given to `take` in reading order: lines end as in
/// [`formatted_lines`] and a line goes on by the `advance` of each code in its own font. In a comb
/// each character is a segment of its own.
pub(crate) fn segments<E>(
    text: &ifpdf_model::OwnText,
    faced: &Faced,
    h: f64,
    advance: &dyn Fn(u8, &[u8]) -> f64,
    take: &mut dyn FnMut(Segment) -> Result<(), E>,
) -> Result<(), E> {
    let units = || (faced.by.iter().copied()).zip(coded(&text.bytes, &faced.lengths));
    if let Some(comb) = Comb::of(&text.layout, faced.lengths.len()) {
        let [_, y] = first_line(&text.layout, h, 0.0);
        for (index, (by, part)) in units().enumerate() {
            if !part.is_empty() {
                take(Segment {
                    by,
                    at: [comb.start(index, advance(by, part)), y],
                    bytes: part.to_vec(),
                })?;
            }
        }
        return Ok(());
    }
    let width = match text.layout {
        ifpdf_model::OwnLayout::Formatted { field } => field[2] - field[0],
        _ => f64::INFINITY,
    };
    let along = match width.is_finite() {
        true => 0.0,
        false => units().map(|(by, part)| advance(by, part)).sum(),
    };
    let [left, top] = first_line(&text.layout, h, along);
    let mut line = 0.0;
    let mut x = 0.0;
    let mut empty = true;
    let mut segment: Option<Segment> = None;
    for (by, part) in units() {
        let step = advance(by, part);
        if part.is_empty() || (x + step > width && !empty) {
            if let Some(done) = segment.take() {
                take(done)?;
            }
            line += 1.0;
            x = 0.0;
            empty = true;
        }
        if part.is_empty() {
            continue;
        }
        if segment.as_ref().is_some_and(|open| open.by != by)
            && let Some(done) = segment.take()
        {
            take(done)?;
        }
        (segment.get_or_insert_with(|| Segment {
            by,
            at: [left + x, top - line * h],
            bytes: Vec::new(),
        }))
        .bytes
        .extend_from_slice(part);
        x += step;
        empty = false;
    }
    segment.map_or(Ok(()), take)
}

/// A bound of the length of [`own_text_content`] of the same arguments: every unit of a formatted
/// text on a line of its own, each character of a comb at its own position.
pub(crate) fn own_text_bound(
    text: &ifpdf_model::OwnText,
    unit: &OwnUnit,
    h: f64,
    show: &dyn Fn(&[u8]) -> OwnShow,
) -> usize {
    use ifpdf_model::OwnLayout;
    let number = |value: f64| own_number(value).len() + 1;
    let position = 2 * NUMBER_MAX + 40;
    let shown = 2 * text.bytes.len();
    let shows = match &text.layout {
        OwnLayout::Caption { .. } => 2 * (position + shown),
        OwnLayout::Formatted { .. } => {
            let line = number(-h) + 16;
            let words = unit.parts(&text.bytes).into_iter().map(|part| {
                let word = show(part).word;
                line + if word == 0.0 {
                    0
                } else {
                    number(-1000.0 * word / text.size)
                }
            });
            position + shown + words.sum::<usize>()
        }
        OwnLayout::Comb { .. } => unit.parts(&text.bytes).len() * position + shown,
        _ => position + shown,
    };
    opening_bound(text) + shows
}

/// The content text of a text piece: `h` the height of "Hy" and `marked` the width W of the line's
/// marked box (a caption), both from [`crate::Sink::marked`]; `show` what the show of a string does
/// to the position. A formatted text has one show per `unit`; of a `simple` font one per line: the
/// same picture, and flattened files do not grow. The text has no `Tf`: the run sets the piece's
/// font and size in its initial state, so that no resource name of the page is involved.
///
pub(crate) fn own_text_content(
    text: &ifpdf_model::OwnText,
    unit: &OwnUnit,
    simple: bool,
    h: f64,
    marked: f64,
    show: &dyn Fn(&[u8]) -> OwnShow,
) -> String {
    use ifpdf_model::OwnLayout;
    let n = own_number;
    let width = |bytes: &[u8]| show(bytes).advance;
    if let OwnLayout::Caption { y } = text.layout {
        let mut out = format!("q {}", text.prefix);
        let x = 95.0 - marked / 2.0;
        out.push_str("0.75 g ");
        out.push_str(&format!(
            "BT {} {} Td {} Tj ET ",
            n(x + 1.0),
            n(y - 1.0),
            hex(&text.bytes)
        ));
        if let Some(fill) = &text.color {
            colored(&mut out, fill);
        }
        out.push_str(&format!(
            "BT {} {} Td {} Tj ET Q",
            n(x),
            n(y),
            hex(&text.bytes)
        ));
        return out;
    }
    let mut out = opening(text);
    let parts = unit.parts(&text.bytes);
    if let Some(comb) = Comb::of(&text.layout, parts.len()) {
        let [_, y] = first_line(&text.layout, h, 0.0);
        for (index, part) in parts.into_iter().enumerate() {
            if !part.is_empty() {
                let x = n(comb.start(index, width(part)));
                out.push_str(&format!("1 0 0 1 {x} {} Tm {} Tj ", n(y), hex(part)));
            }
        }
        out.push_str("ET Q");
        return out;
    }
    let along = match text.layout {
        OwnLayout::Formatted { .. } => 0.0,
        _ => width(&text.bytes),
    };
    let [x, y] = first_line(&text.layout, h, along).map(n);
    out.push_str(&format!("{x} {y} Td "));
    match &text.layout {
        OwnLayout::Formatted { field } => {
            let [x0, _, x1, _] = *field;
            let lines = formatted_lines(&text.bytes, unit, x1 - x0, &width);
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    out.push_str(&format!("0 {} Td ", n(-h)));
                }
                if simple {
                    out.push_str(&hex(&line.concat()));
                    out.push_str(" Tj ");
                    continue;
                }
                for part in line {
                    let word = show(part).word;
                    out.push_str(&if word == 0.0 {
                        format!("{} Tj ", hex(part))
                    } else {
                        format!("[{} {}] TJ ", hex(part), n(-1000.0 * word / text.size))
                    });
                }
            }
        }
        _ => out.push_str(&format!("{} Tj ", hex(&text.bytes))),
    }
    out.push_str("ET Q");
    out
}

/// The layout with given h and advances, no font.
#[cfg(test)]
mod tests {
    use super::{OwnShow, OwnUnit, formatted_lines, own_number, own_text_bound, own_text_content};
    use ifpdf_model::{OwnLayout, OwnText, OwnTextFont};

    fn piece(layout: OwnLayout, bytes: &[u8]) -> OwnText {
        OwnText {
            font: OwnTextFont::Named("Helvetica"),
            size: 12.0,
            color: None,
            space: None,
            state: Vec::new(),
            prefix: String::new(),
            layout,
            bytes: bytes.to_vec(),
            auto_size: false,
            last_gray: false,
            short_color: false,
        }
    }

    /// A53: CR or LF ends a line, on an empty line it is a break of its own (CR LF counted
    /// twice), a leading CR starts one line lower; the wrap keeps the first byte of a line
    /// whatever its advance.
    #[test]
    fn lines_break_as_gs_breaks_them() {
        let six = |_: &[u8]| 6.0;
        let lines = |bytes: &[u8], width: f64| -> Vec<Vec<u8>> {
            let lines = formatted_lines(bytes, &OwnUnit::Byte, width, &six);
            lines.iter().map(|line| line.concat()).collect()
        };
        assert_eq!(lines(b"A\rB", 100.0), [b"A".to_vec(), b"B".to_vec()]);
        assert_eq!(
            lines(b"AB\r\nC", 100.0),
            [b"AB".to_vec(), vec![], b"C".to_vec()]
        );
        assert_eq!(
            lines(b"\rAB\r\nC", 100.0),
            [vec![], b"AB".to_vec(), vec![], b"C".to_vec()]
        );
        // Five bytes of 6 fit in 30, the sixth starts a line; a byte wider than the field is
        // still placed.
        assert_eq!(
            lines(b"Hello world\rX", 30.0),
            [
                b"Hello".to_vec(),
                b" worl".to_vec(),
                b"d".to_vec(),
                b"X".to_vec()
            ]
        );
        assert_eq!(lines(b"AB", 1.0), [b"A".to_vec(), b"B".to_vec()]);
    }

    /// The widget y and the `/Q 1` x of `t_wd12_q1` (96.28, 77.3271 with h 10.8 and the advance
    /// 45.345703125 = 7,739/2,048 · 12), the `Popup` title x (93.7488 = 40 + (120 −
    /// 2,845/2,048 · 9)/2), the formatted first baseline y₁ − h and line step h.
    #[test]
    fn positions_are_the_gauge_positions() {
        let line = piece(
            OwnLayout::Line {
                field: [40.0, 40.0, 160.0, 160.0],
                centred: true,
            },
            b"Hello Hy",
        );
        let each = |per: f64| {
            move |bytes: &[u8]| OwnShow {
                advance: per * bytes.len() as f64,
                word: 0.0,
            }
        };
        let text = own_text_content(
            &line,
            &OwnUnit::Whole,
            true,
            10.8,
            0.0,
            &each(45.345_703_125 / 8.0),
        );
        assert!(text.contains(" 77.3271 96.28 Td "), "{text}");
        let title = piece(
            OwnLayout::Title {
                x0: 40.0,
                width: 120.0,
                y: 149.0,
            },
            b"Me",
        );
        let text = own_text_content(
            &title,
            &OwnUnit::Whole,
            true,
            8.1,
            0.0,
            &each(2845.0 / 2048.0 * 9.0 / 2.0),
        );
        assert!(text.contains(" 93.7488 149 Td <4D65> Tj "), "{text}");
        let formatted = piece(
            OwnLayout::Formatted {
                field: [42.0, 42.0, 158.0, 158.0],
            },
            b"Hy\rAB",
        );
        let text = own_text_content(&formatted, &OwnUnit::Byte, true, 10.8, 0.0, &each(6.0));
        assert_eq!(text, "q BT 42 147.2 Td <4879> Tj 0 -10.8 Td <4142> Tj ET Q");
    }

    /// A formatted text under a two-byte CMap, whose one-byte strings are incomplete codes (width 5)
    /// and whose pairs are whole ones (width 10), has one show per unit and breaks by its advance
    /// (`ft_wrap`), a text of characters at a listed length 0; the `Tw` of a byte 20 is in the content
    /// (`ft_id_tw`: n = −1000 · 3 / 12); a simple font keeps one show per line.
    ///
    #[test]
    fn a_formatted_text_shows_unit_by_unit() {
        let text = |value: &[u8], unit: &OwnUnit, tw: f64, simple: bool| {
            let layout = OwnLayout::Formatted {
                field: [0.0, 0.0, 14.0, 100.0],
            };
            let show = |bytes: &[u8]| {
                let word = if bytes == b" " { tw } else { 0.0 };
                OwnShow {
                    advance: 5.0 * bytes.len() as f64 + word,
                    word: if simple { 0.0 } else { word },
                }
            };
            own_text_content(&piece(layout, value), unit, simple, 10.0, 0.0, &show)
        };
        assert_eq!(
            text(b"ABC\rD", &OwnUnit::Byte, 0.0, false),
            "q BT 0 90 Td <41> Tj <42> Tj 0 -10 Td <43> Tj 0 -10 Td <44> Tj ET Q"
        );
        assert_eq!(
            text(
                b"\x00A\x00\r\x00B",
                &OwnUnit::Codes(vec![2, 0, 2, 0, 0, 2]),
                0.0,
                false
            ),
            "q BT 0 90 Td <0041> Tj 0 -10 Td <000D> Tj 0 -10 Td 0 -10 Td <0042> Tj ET Q"
        );
        assert_eq!(
            text(b"A BC", &OwnUnit::Byte, 3.0, false),
            "q BT 0 90 Td <41> Tj [<20> -250] TJ 0 -10 Td <42> Tj <43> Tj ET Q"
        );
        assert_eq!(
            text(b"A BC", &OwnUnit::Byte, 3.0, true),
            "q BT 0 90 Td <4120> Tj 0 -10 Td <4243> Tj ET Q"
        );
    }

    /// The bound of a comb has the place of each character. Catches one place for the whole text: the
    /// numbers are as long as they get.
    #[test]
    fn a_comb_is_within_its_bound() {
        let comb = piece(
            OwnLayout::Comb {
                field: [1e-300, -1e300, 3e-300, -1e300],
                cells: 12,
                q: 0,
            },
            &[0xFF; 48],
        );
        let unit = OwnUnit::Codes(vec![4; 12]);
        let show = |_: &[u8]| OwnShow {
            advance: 1e-301,
            word: 0.0,
        };
        let content = own_text_content(&comb, &unit, false, 9.0, 0.0, &show);
        let bound = own_text_bound(&comb, &unit, 9.0, &show);
        assert!(content.len() > 12 * 600, "{}", content.len());
        assert!(bound >= content.len(), "{bound} < {}", content.len());
    }

    /// `%g` with 6 significant digits; a value whose `%g` form has an exponent in plain decimal
    /// (step 0, outcome (a)).
    #[test]
    fn numbers_are_the_g_form() {
        for (value, text) in [
            (77.327_148_437_5, "77.3271"),
            (96.28, "96.28"),
            (-10.8, "-10.8"),
            (3e-5, "0.00003"),
            (0.000_099_999_9, "0.0000999999"),
            (1_000_000.0, "1000000"),
            (999_999.5, "1000000"),
            (1_000_037.327_1, "1000040"),
            (0.0, "0"),
        ] {
            assert_eq!(own_number(value), text, "{value}");
        }
    }
}
