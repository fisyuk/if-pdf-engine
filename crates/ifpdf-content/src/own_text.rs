//! The text of own appearances (S1-171 P2, `docs/tasks/S1-171/design.md` "Text piece: model →
//! run"): the glyphs of the marked-box query.
use crate::font::{Glyph, GlyphGs};

/// The resolution of the space in which the height h of "Hy" and the width W of a caption are
/// measured: 720 ppi with no page matrix (`docs/research/29` §1.6.17).
pub const MARK_PPI: f64 = 720.0;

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
/// vertical font ([`crate::Font::vertical_shift`]). The gs chain as the interpreter keeps it
/// (`research/25` §3, §10, §10.4): the show matrix in `f32`, each origin `round½↑(v·256)` of the
/// current point, each advance truncated to 24.8.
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
/// form has an exponent is written as its rounding in plain decimal (brief S1-171 P2 step 0,
/// outcome (a): gs draws it at the value).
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

/// The bytes one show of a text piece takes (brief S1-308 P1, D1–D3; measures `s308_t0`,
/// `s308b_t0`): each show is a string of its own for the CMap of the font.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OwnUnit {
    /// The whole string: a one-line text.
    Whole,
    /// One byte: a formatted text.
    Byte,
    /// Two bytes: the formatted value of a field that begins with FE FF.
    Pair,
}

impl OwnUnit {
    /// The shows of `bytes`.
    pub(crate) fn parts(self, bytes: &[u8]) -> std::slice::Chunks<'_, u8> {
        bytes.chunks(match self {
            OwnUnit::Whole => bytes.len().max(1),
            OwnUnit::Byte => 1,
            OwnUnit::Pair => 2,
        })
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

/// The value of a `Widget` as its text shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OwnValue {
    pub(crate) bytes: Vec<u8>,
    pub(crate) unit: OwnUnit,
    /// Whether [`WIDGET_MARK`] is due: gs takes the mark for text.
    pub(crate) note: bool,
}

/// The `pdf.by_standard` note of [`OwnValue::note`].
pub(crate) const WIDGET_MARK: &str =
    "Widget /V begins with FE FF, the UTF-16BE byte order mark (ISO 32000-2 7.9.2.2.1): not shown";

/// The bytes to show of a widget's `/V`, `lines` a multi-line field (brief S1-308 P1, D3). FE FF
/// at the start is the UTF-16BE mark (`/V` is a text string, ISO 32000-2 7.9.2.2.1), never shown;
/// after it a one-line field shows the rest as one string, a multi-line one the rest by pairs, an
/// incomplete last pair filled with 00. gs 10.08 does the same where the string ends after the
/// mark or its next byte is 00, else it shows the mark too: the note.
pub(crate) fn own_value(value: &[u8], lines: bool) -> OwnValue {
    let Some(rest) = value.strip_prefix(&[0xFE, 0xFF]) else {
        return OwnValue {
            bytes: value.to_vec(),
            unit: if lines { OwnUnit::Byte } else { OwnUnit::Whole },
            note: false,
        };
    };
    let mut bytes = rest.to_vec();
    if lines && bytes.len() % 2 == 1 {
        bytes.push(0);
    }
    OwnValue {
        bytes,
        unit: if lines { OwnUnit::Pair } else { OwnUnit::Whole },
        note: rest.first().is_some_and(|byte| *byte != 0),
    }
}

/// The lines of a formatted text (`design.md`, "Text piece: model → run"): unit by unit; CR or LF
/// on an empty line writes a break with no character at once, else ends the line, but is no break
/// in pairs (`wm_id_bom_cr`); a unit whose advance takes x beyond `width` starts a new line unless
/// it is the first of its line.
pub(crate) fn formatted_lines(
    bytes: &[u8],
    unit: OwnUnit,
    width: f64,
    advance: &dyn Fn(&[u8]) -> f64,
) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut x = 0.0;
    for part in unit.parts(bytes) {
        if unit == OwnUnit::Byte && matches!(part, [b'\r' | b'\n']) {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
            continue;
        }
        let step = advance(part);
        if x + step > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            x = 0.0;
        }
        line.extend_from_slice(part);
        x += step;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The content text of a text piece (`design.md`, "Text piece: model → run", step 5): `h` the
/// height of "Hy" and `marked` the width W of the line's marked box (a caption), both from
/// [`crate::Sink::marked`]; `show` what the show of a string does to the position. A formatted text
/// has one show per `unit`; in bytes of a `simple` font one per line: the same picture, and
/// flattened files do not grow (brief S1-308 P1, D1). The text has no `Tf`: the run sets the
/// piece's font and size in its initial state, so that no resource name of the page is involved.
pub(crate) fn own_text_content(
    text: &ifpdf_model::OwnText,
    unit: OwnUnit,
    simple: bool,
    h: f64,
    marked: f64,
    show: &dyn Fn(&[u8]) -> OwnShow,
) -> String {
    use ifpdf_model::OwnLayout;
    let n = own_number;
    let mut out = format!("q {}", text.prefix);
    let color = |out: &mut String, color: &[f64]| {
        for part in color {
            out.push_str(&n(*part));
            out.push(' ');
        }
        out.push_str(match color.len() {
            1 => "g ",
            3 => "rg ",
            _ => "k ",
        });
    };
    let font = "BT ";
    let width = |bytes: &[u8]| show(bytes).advance;
    if let OwnLayout::Caption { y } = text.layout {
        let x = 95.0 - marked / 2.0;
        out.push_str("0.75 g ");
        out.push_str(&format!(
            "{font}{} {} Td {} Tj ET ",
            n(x + 1.0),
            n(y - 1.0),
            hex(&text.bytes)
        ));
        if let Some(fill) = &text.color {
            color(&mut out, fill);
        }
        out.push_str(&format!(
            "{font}{} {} Td {} Tj ET Q",
            n(x),
            n(y),
            hex(&text.bytes)
        ));
        return out;
    }
    if let Some(fill) = &text.color {
        color(&mut out, fill);
    }
    for (value, op) in &text.state {
        out.push_str(&format!("{} {op} ", n(*value)));
    }
    out.push_str(font);
    match &text.layout {
        OwnLayout::Line { field, centred } => {
            let [x0, y0, x1, y1] = *field;
            let x = if *centred {
                x0 + (x1 - x0 - width(&text.bytes)) / 2.0
            } else {
                x0 + 2.0
            };
            let y = y0 + (y1 - y0 - h) / 2.0 + (h + 6.0) / 10.0;
            out.push_str(&format!("{} {} Td {} Tj ", n(x), n(y), hex(&text.bytes)));
        }
        OwnLayout::Right { field } => {
            let [_, y0, x1, y1] = *field;
            let x = x1 - 2.0 - width(&text.bytes);
            let y = y0 + (y1 - y0 - h) / 2.0 + (h + 6.0) / 10.0;
            out.push_str(&format!("{} {} Td {} Tj ", n(x), n(y), hex(&text.bytes)));
        }
        OwnLayout::Title { x0, width: full, y } => {
            let x = x0 + (full - width(&text.bytes)) / 2.0;
            out.push_str(&format!("{} {} Td {} Tj ", n(x), n(*y), hex(&text.bytes)));
        }
        OwnLayout::Formatted { field } => {
            let [x0, _, x1, y1] = *field;
            let lines = formatted_lines(&text.bytes, unit, x1 - x0, &width);
            let joined = simple && unit == OwnUnit::Byte;
            for (index, line) in lines.iter().enumerate() {
                if index == 0 {
                    out.push_str(&format!("{} {} Td ", n(x0), n(y1 - h)));
                } else {
                    out.push_str(&format!("0 {} Td ", n(-h)));
                }
                if joined {
                    out.push_str(&hex(line));
                    out.push_str(" Tj ");
                    continue;
                }
                for part in unit.parts(line) {
                    let word = show(part).word;
                    out.push_str(&if word == 0.0 {
                        format!("{} Tj ", hex(part))
                    } else {
                        format!("[{} {}] TJ ", hex(part), n(-1000.0 * word / text.size))
                    });
                }
            }
        }
        OwnLayout::Caption { .. } => {}
    }
    out.push_str("ET Q");
    out
}

/// T3 of brief S1-171 P2: the layout with given h and advances, no font.
#[cfg(test)]
mod tests {
    use super::{OwnShow, OwnUnit, formatted_lines, own_number, own_text_content, own_value};
    use ifpdf_model::{OwnLayout, OwnText, OwnTextFont};

    fn piece(layout: OwnLayout, bytes: &[u8]) -> OwnText {
        OwnText {
            font: OwnTextFont::Named("Helvetica"),
            size: 12.0,
            color: None,
            state: Vec::new(),
            prefix: String::new(),
            layout,
            bytes: bytes.to_vec(),
        }
    }

    /// A53: CR or LF ends a line, on an empty line it is a break of its own (CR LF counted
    /// twice), a leading CR starts one line lower; the wrap keeps the first byte of a line
    /// whatever its advance.
    #[test]
    fn lines_break_as_gs_breaks_them() {
        let six = |_: &[u8]| 6.0;
        let lines = |bytes: &[u8], width: f64| formatted_lines(bytes, OwnUnit::Byte, width, &six);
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
            OwnUnit::Whole,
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
            OwnUnit::Whole,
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
        let text = own_text_content(&formatted, OwnUnit::Byte, true, 10.8, 0.0, &each(6.0));
        assert_eq!(text, "q BT 42 147.2 Td <4879> Tj 0 -10.8 Td <4142> Tj ET Q");
    }

    /// T1 of brief S1-308 P1 (D3): the strings a widget's `/V` shows, one-line and multi-line, and
    /// whether the mark not shown is noted (measures `s308_t0`, `s308b_t0`, `w?_*_bom*`).
    #[test]
    fn the_mark_of_a_widget_value_is_never_shown() {
        type Strings = &'static [&'static [u8]];
        let table: [(&[u8], Strings, Strings, bool); 6] = [
            (b"\xFE\xFF", &[], &[], false),
            (b"\xFE\xFF\x00A", &[b"\x00A"], &[b"\x00A"], false),
            (b"\xFE\xFF\x01B", &[b"\x01B"], &[b"\x01B"], true),
            (b"\xFE\xFF\x81A", &[b"\x81A"], &[b"\x81A"], true),
            (
                b"\xFE\xFF\x00AB",
                &[b"\x00AB"],
                &[b"\x00A", b"B\x00"],
                false,
            ),
            (b"\x00A", &[b"\x00A"], &[b"\x00", b"A"], false),
        ];
        for (value, one, multi, note) in table {
            for (lines, strings) in [(false, one), (true, multi)] {
                let shown = own_value(value, lines);
                let parts: Vec<&[u8]> = shown.unit.parts(&shown.bytes).collect();
                assert_eq!(
                    (parts.as_slice(), shown.note),
                    (strings, note),
                    "{value:02X?} {lines}"
                );
            }
        }
    }

    /// T2 of brief S1-308 P1 (D1, D3): a formatted text under a two-byte CMap, whose one-byte
    /// strings are incomplete codes (width 5) and whose pairs are whole ones (width 10), has one
    /// show per unit and breaks by its advance (`ft_wrap`, `wm_id_bom_cr`); the `Tw` of a byte 20
    /// is in the content (`ft_id_tw`: n = −1000 · 3 / 12); a simple font keeps one show per line.
    #[test]
    fn a_formatted_text_shows_unit_by_unit() {
        let text = |value: &[u8], tw: f64, simple: bool| {
            let shown = own_value(value, true);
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
            let piece = piece(layout, &shown.bytes);
            own_text_content(&piece, shown.unit, simple, 10.0, 0.0, &show)
        };
        assert_eq!(
            text(b"ABC\rD", 0.0, false),
            "q BT 0 90 Td <41> Tj <42> Tj 0 -10 Td <43> Tj 0 -10 Td <44> Tj ET Q"
        );
        assert_eq!(
            text(b"\xFE\xFF\x00A\x00\r\x00B", 0.0, false),
            "q BT 0 90 Td <0041> Tj 0 -10 Td <000D> Tj 0 -10 Td <0042> Tj ET Q"
        );
        assert_eq!(
            text(b"A BC", 3.0, false),
            "q BT 0 90 Td <41> Tj [<20> -250] TJ 0 -10 Td <42> Tj <43> Tj ET Q"
        );
        assert_eq!(
            text(b"A BC", 3.0, true),
            "q BT 0 90 Td <4120> Tj 0 -10 Td <4243> Tj ET Q"
        );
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
