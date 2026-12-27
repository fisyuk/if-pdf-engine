//! The PDF lexer (§7.2, §7.3): one for xref, bodies and, later, page content.
//!
//! The token boundary and its value are different steps. [`Lexer::next`] finds the boundary and
//! fails only where there is no boundary: an unclosed literal or hexadecimal string. The value of a
//! token — numbers, name bytes and strings — is computed by the functions below; their errors come
//! from value parsing, that is from [`crate::File::get`].
use std::ops::Range;

use crate::error::{Error, malformed};

/// White-space characters §7.2.2, Table 1: NUL, HT, LF, FF, CR, SP.
pub fn whitespace(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// Delimiters §7.2.2, Table 2.
pub fn delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// A white-space character or delimiter: the boundary of a regular token.
pub fn boundary(byte: u8) -> bool {
    whitespace(byte) || delimiter(byte)
}

/// Token kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenKind {
    /// An optional sign, digits, at most one point, at least one digit (§7.3.3).
    Number,
    /// `/` and the bytes up to a delimiter, `#xx` not expanded (§7.3.5).
    Name,
    /// `( … )` with balanced parentheses (§7.3.4.2).
    LiteralString,
    /// `< … >` (§7.3.4.3).
    HexString,
    DictOpen,
    DictClose,
    ArrayOpen,
    ArrayClose,
    BraceOpen,
    BraceClose,
    /// A keyword or another sequence of regular characters; single `)` and `>`.
    Word,
}

/// A token and its bytes in the source slice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

impl Token {
    pub fn bytes<'a>(&self, source: &'a [u8]) -> &'a [u8] {
        source.get(self.span.clone()).unwrap_or_default()
    }

    /// The word `word` (a keyword).
    pub fn is_word(&self, source: &[u8], word: &[u8]) -> bool {
        self.kind == TokenKind::Word && self.bytes(source) == word
    }

    /// A number without a point: a candidate for an integer.
    pub fn is_integer(&self, source: &[u8]) -> bool {
        self.kind == TokenKind::Number && !self.bytes(source).contains(&b'.')
    }

    /// An unsigned integer of digits only.
    pub fn is_unsigned(&self, source: &[u8]) -> bool {
        self.kind == TokenKind::Number && self.bytes(source).iter().all(u8::is_ascii_digit)
    }
}

/// A lexer over a slice: positions are absolute in this slice, parsing can continue from any
/// position.
#[derive(Clone, Debug)]
pub struct Lexer<'a> {
    source: &'a [u8],
    position: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a [u8], position: usize) -> Self {
        Self { source, position }
    }

    pub fn source(&self) -> &'a [u8] {
        self.source
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn set_position(&mut self, position: usize) {
        self.position = position;
    }

    fn peek_byte(&self) -> Option<u8> {
        self.source.get(self.position).copied()
    }

    /// Skip white-space and comments. A comment is from `%` to CR or LF, it equals a space
    /// (ISO 32000-2, 7.2.4).
    pub fn skip_trivia(&mut self) {
        while let Some(byte) = self.peek_byte() {
            if whitespace(byte) {
                self.position += 1;
            } else if byte == b'%' {
                while let Some(byte) = self.peek_byte() {
                    if byte == b'\r' || byte == b'\n' {
                        break;
                    }
                    self.position += 1;
                }
            } else {
                break;
            }
        }
    }

    /// The next token after white-space and comments; `None` — the end of the slice.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Token>, Error> {
        self.skip_trivia();
        let start = self.position;
        let Some(byte) = self.peek_byte() else {
            return Ok(None);
        };
        let rest = self.source.get(start..).unwrap_or_default();
        let (kind, length) = match byte {
            b'<' if rest.starts_with(b"<<") => (TokenKind::DictOpen, 2),
            b'>' if rest.starts_with(b">>") => (TokenKind::DictClose, 2),
            b'<' => (TokenKind::HexString, hex_length(rest, start)?),
            b'(' => (TokenKind::LiteralString, literal_length(rest, start)?),
            b'[' => (TokenKind::ArrayOpen, 1),
            b']' => (TokenKind::ArrayClose, 1),
            b'{' => (TokenKind::BraceOpen, 1),
            b'}' => (TokenKind::BraceClose, 1),
            b')' | b'>' => (TokenKind::Word, 1),
            b'/' => {
                let name = rest.get(1..).unwrap_or_default();
                (
                    TokenKind::Name,
                    1 + name.iter().position(|b| boundary(*b)).unwrap_or(name.len()),
                )
            }
            _ => {
                let length = rest.iter().position(|b| boundary(*b)).unwrap_or(rest.len());
                let word = rest.get(..length).unwrap_or_default();
                let kind = if number_syntax(word) {
                    TokenKind::Number
                } else {
                    TokenKind::Word
                };
                (kind, length)
            }
        };
        self.position = start + length;
        Ok(Some(Token {
            kind,
            span: start..start + length,
        }))
    }

    /// The next token without moving the position.
    pub fn peek(&self) -> Result<Option<Token>, Error> {
        self.clone().next()
    }
}

/// A number §7.3.3: an optional sign, digits, at most one point, at least one digit. `1e5`,
/// `1.2.3`, `--1`, `5-`, `+`, `-`, `.` are not numbers.
pub fn number_syntax(word: &[u8]) -> bool {
    let digits = match word.first() {
        Some(b'+' | b'-') => word.get(1..).unwrap_or_default(),
        _ => word,
    };
    let mut dots = 0;
    let mut count = 0;
    for byte in digits {
        match byte {
            b'0'..=b'9' => count += 1,
            b'.' => dots += 1,
            _ => return false,
        }
    }
    count > 0 && dots <= 1
}

/// A number in exponent form: an optional sign, a mantissa `digits`, `digits.`, `digits.digits`
/// or `.digits`, then `e` or `E`, an optional sign and at least one digit. §7.3.3 forbids it in a
/// PDF; gs reads it as its value. `5e`, `1e+`, `16#32` are not.
pub(crate) fn exponent_syntax(word: &[u8]) -> bool {
    let Some(split) = word.iter().position(|byte| matches!(byte, b'e' | b'E')) else {
        return false;
    };
    let (mantissa, rest) = word.split_at(split);
    let exponent = rest.get(1..).unwrap_or_default();
    let digits = match exponent.first() {
        Some(b'+' | b'-') => exponent.get(1..).unwrap_or_default(),
        _ => exponent,
    };
    number_syntax(mantissa) && !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}

/// The number gs 10.08 reads a content word of [`gs_word`] as.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GsNumber {
    /// An integer: the word has no point and no `e` or `E`, and the value is within `i64`.
    Int(i64),
    /// A real. Which of the two gs makes of a word is not measured (the drawing does not tell).
    Real(f64),
}

/// How gs 10.08 reads a content word that starts like a number and is not one ([`gs_word`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GsWord {
    /// The number the word is read as.
    pub number: GsNumber,
    /// The length of the number prefix; for row (a) the word read after the number starts there,
    /// for every other row it is the length of the word (nothing after the number).
    pub rest: usize,
    /// gs reads the word silently, also under `-dPDFSTOPONERROR` (rows (b), (c), `++` and `+-` of
    /// (f)); else it stops on it there.
    pub silent: bool,
}

/// Words gs reads after a number prefix that no content operator run dispatches: such a word stays
/// refused (not measured).
const NOT_AN_OPERATOR: [&[u8]; 8] = [
    b"true", b"false", b"null", b"BI", b"ID", b"EI", b"BX", b"EX",
];

/// How gs 10.08 reads a content word (a maximal run of regular characters, §7.2.3) that is
/// neither a number (§7.3.3) nor a word in exponent form, `None` when it is none of these rows:
///
///
/// - (a) the number prefix P (an optional sign, digits with at most one point and at least one
///   digit, then optionally `e` or `E`, an optional sign and digits), then a rest that starts with
///   a letter or `#` and is no word of [`NOT_AN_OPERATOR`]: P, then the rest as a word (stops);
/// - (b) `.`, `+`, `-`, `+.`, `-.`: 0 (silent);
/// - (c) a mantissa with an optional sign, then `e` or `E`, an optional sign and nothing more: 0
///   (silent);
/// - (d) P without exponent, then `+` or `-`, then only signs and digits: P (stops);
/// - (e) digits or none, a point, digits, a point, digits: 0 (stops);
/// - (f) two signs, then digits: `++` the digits, `+-` and `-+` minus them (silent for `++`,
///   `+-`), `--` 0 (stops).
///
/// The value of P is that of a word in exponent form in content (0 beyond the 32-bit float
/// range), 0 when its exponent has no digit; without exponent that of the number P.
pub fn gs_word(word: &[u8]) -> Option<GsWord> {
    if number_syntax(word) || exponent_syntax(word) {
        return None;
    }
    let whole = word.len();
    let read = |number: GsNumber, rest: usize, silent: bool| {
        Some(GsWord {
            number,
            rest,
            silent,
        })
    };
    // (b)
    match word {
        b"+" | b"-" => return read(GsNumber::Int(0), whole, true),
        b"." | b"+." | b"-." => return read(GsNumber::Real(0.0), whole, true),
        _ => {}
    }
    // (f)
    if let [first @ (b'+' | b'-'), second @ (b'+' | b'-'), digits @ ..] = word
        && !digits.is_empty()
        && digits.iter().all(u8::is_ascii_digit)
    {
        let value = plain(digits)?;
        let negative = match value {
            GsNumber::Int(value) => GsNumber::Int(-value),
            GsNumber::Real(value) => GsNumber::Real(-value),
        };
        return match (first, second) {
            (b'+', b'+') => read(value, whole, true),
            (b'+', _) => read(negative, whole, true),
            (_, b'+') => read(negative, whole, false),
            _ => read(GsNumber::Int(0), whole, false),
        };
    }
    // (e)
    if two_points(word) {
        return read(GsNumber::Real(0.0), whole, false);
    }
    let (mantissa, exponent, digits) = prefix(word)?;
    let p = word.get(..mantissa + exponent).unwrap_or_default();
    let rest = word.get(mantissa + exponent..).unwrap_or_default();
    let value = if exponent == 0 {
        plain(p)?
    } else if digits == 0 {
        GsNumber::Real(0.0)
    } else {
        let value = std::str::from_utf8(p).ok()?.parse::<f64>().ok()?;
        GsNumber::Real(if (value as f32).is_infinite() {
            0.0
        } else {
            value
        })
    };
    match rest.first() {
        // (c)
        None if exponent > 0 && digits == 0 => read(GsNumber::Real(0.0), whole, true),
        // (a)
        Some(byte) if byte.is_ascii_alphabetic() || *byte == b'#' => {
            if NOT_AN_OPERATOR.contains(&rest) {
                return None;
            }
            read(value, p.len(), false)
        }
        // (d)
        Some(b'+' | b'-')
            if exponent == 0
                && rest
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-')) =>
        {
            read(value, whole, false)
        }
        _ => None,
    }
}

/// The number of a token of §7.3.3 (an optional sign, digits, at most one point): an integer
/// within `i64`, else the real of its decimal value; `None` when that is infinite.
fn plain(lexeme: &[u8]) -> Option<GsNumber> {
    if !lexeme.contains(&b'.')
        && let Ok(value) = integer(lexeme)
    {
        return Some(GsNumber::Int(value));
    }
    real(lexeme).ok().map(GsNumber::Real)
}

/// Row (e) of [`gs_word`]: digits or none, a point, digits, a point, digits.
fn two_points(word: &[u8]) -> bool {
    let mut parts = word.split(|byte| *byte == b'.');
    let (Some(head), Some(middle), Some(tail), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    digits(head) && !middle.is_empty() && digits(middle) && !tail.is_empty() && digits(tail)
}

/// The number prefix P of [`gs_word`]: the length of the sign and the mantissa, of the exponent
/// part (`e` or `E` with its sign and digits, 0 without one) and of the exponent digits; `None`
/// without a mantissa digit.
fn prefix(word: &[u8]) -> Option<(usize, usize, usize)> {
    let mut at = usize::from(matches!(word.first(), Some(b'+' | b'-')));
    let mut count = 0;
    let mut point = false;
    while let Some(byte) = word.get(at) {
        match byte {
            b'0'..=b'9' => count += 1,
            b'.' if !point => point = true,
            _ => break,
        }
        at += 1;
    }
    if count == 0 {
        return None;
    }
    let mantissa = at;
    if !matches!(word.get(at), Some(b'e' | b'E')) {
        return Some((mantissa, 0, 0));
    }
    at += 1;
    if matches!(word.get(at), Some(b'+' | b'-')) {
        at += 1;
    }
    let digits = word
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    Some((mantissa, at + digits - mantissa, digits))
}

/// The length of a literal string with parentheses; `\` escapes the next byte (§7.3.4.2).
fn literal_length(rest: &[u8], start: usize) -> Result<usize, Error> {
    let mut depth = 0usize;
    let mut escaped = false;
    for (index, byte) in rest.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' => escaped = true,
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Ok(index + 1);
                }
            }
            _ => {}
        }
    }
    Err(malformed("unclosed literal string").offset(start))
}

/// The length of a hexadecimal string up to `>` (§7.3.4.3).
fn hex_length(rest: &[u8], start: usize) -> Result<usize, Error> {
    rest.iter()
        .position(|byte| *byte == b'>')
        .map(|end| end + 1)
        .ok_or_else(|| malformed("unclosed hexadecimal string").offset(start))
}

/// The integer of a number token without a point. Greater than `i64` is an error; a content operand
/// read by [`crate::Object::operand_gs`] reads such a token as a real instead
/// ([`INTEGER_AS_REAL`]).
pub fn integer(lexeme: &[u8]) -> Result<i64, Error> {
    std::str::from_utf8(lexeme)
        .ok()
        .and_then(|text| text.parse::<i64>().ok())
        .ok_or_else(|| malformed("integer out of i64 range"))
}

/// The real of a number token; an infinite one is an error. Short decimals by the fast path
/// (`exact_real`), the rest by `str::parse`.
pub fn real(lexeme: &[u8]) -> Result<f64, Error> {
    if let Some(value) = exact_real(lexeme) {
        return Ok(value);
    }
    std::str::from_utf8(lexeme)
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .ok_or_else(|| malformed("real number out of range"))
}

/// Clinger's fast path: a token `[+-]?digits[.digits]`, `[+-]?.digits` or `[+-]?digits.` with a
/// mantissa (all digits in a row) less than 2⁵³ and at most 22 digits after the point. The
/// mantissa and 10^k (k ≤ 22) are exact in `f64`, and the quotient of two exact numbers is rounded
/// once — this is the same `f64` that `str::parse` gives (the correctly rounded decimal).
/// Otherwise `None`.
pub(crate) fn exact_real(lexeme: &[u8]) -> Option<f64> {
    /// Powers of 10 up to 10²², exact in `f64`.
    const POWERS: [f64; 23] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
        1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
    ];
    let (negative, digits) = match lexeme.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, lexeme),
    };
    let mut mantissa: u64 = 0;
    let mut count = 0usize;
    let mut fraction: Option<usize> = None;
    for &byte in digits {
        match byte {
            b'0'..=b'9' => {
                mantissa = mantissa * 10 + u64::from(byte - b'0');
                if mantissa >= 1 << 53 {
                    return None;
                }
                count += 1;
                if let Some(after) = fraction.as_mut() {
                    *after += 1;
                }
            }
            b'.' if fraction.is_none() => fraction = Some(0),
            _ => return None,
        }
    }
    if count == 0 {
        return None;
    }
    let power = POWERS.get(fraction.unwrap_or(0))?;
    let value = mantissa as f64 / power;
    Some(if negative { -value } else { value })
}

/// Name bytes after `#xx` (§7.3.5); `raw` is without the leading `/`. `#` without two hexadecimal
/// digits is an error; `#00` is an error (content operands and outside callers keep it; the object
/// parser reads it by `name_nul`).
pub fn name(raw: &[u8]) -> Result<Vec<u8>, Error> {
    name_bytes(raw, false).map(|(out, _)| out)
}

/// Name bytes after `#xx` with `#00` read as the byte 0x00 (gs reads such a dictionary
/// whole, case 2); the flag — the name held `#00`.
pub(crate) fn name_nul(raw: &[u8]) -> Result<(Vec<u8>, bool), Error> {
    name_bytes(raw, true)
}

fn name_bytes(raw: &[u8], nul: bool) -> Result<(Vec<u8>, bool), Error> {
    let mut out = Vec::with_capacity(raw.len());
    let mut held = false;
    let mut bytes = raw.iter();
    while let Some(&byte) = bytes.next() {
        if byte != b'#' {
            out.push(byte);
            continue;
        }
        let high = bytes.next().and_then(|byte| hex_digit(*byte));
        let low = bytes.next().and_then(|byte| hex_digit(*byte));
        match (high, low) {
            (Some(0), Some(0)) if !nul => return Err(malformed("#00 in a name")),
            (Some(high), Some(low)) => {
                held |= high | low == 0;
                out.push(high << 4 | low);
            }
            _ => return Err(malformed("invalid #xx sequence in a name")),
        }
    }
    Ok((out, held))
}

fn hex_digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

/// Bytes of a literal string (§7.3.4.2, Table 3); `raw` is without the outer parentheses. `\ddd` is
/// the low byte, `\` before another character is ignored, `\` and EOL is a line continuation, EOL
/// inside a string is byte 0A.
pub fn literal(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut index = 0;
    while let Some(&byte) = raw.get(index) {
        index += 1;
        match byte {
            b'\\' => {
                let Some(&next) = raw.get(index) else {
                    break;
                };
                index += 1;
                match next {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'(' | b')' | b'\\' => out.push(next),
                    b'\r' => {
                        if raw.get(index) == Some(&b'\n') {
                            index += 1;
                        }
                    }
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut value = u32::from(next - b'0');
                        for _ in 0..2 {
                            match raw.get(index) {
                                Some(digit @ b'0'..=b'7') => {
                                    value = value * 8 + u32::from(digit - b'0');
                                    index += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(value as u8);
                    }
                    other => out.push(other),
                }
            }
            b'\r' => {
                if raw.get(index) == Some(&b'\n') {
                    index += 1;
                }
                out.push(b'\n');
            }
            other => out.push(other),
        }
    }
    out
}

/// The message of [`hex`] for a byte that is neither white space nor a hexadecimal digit.
pub(crate) const HEX_CHARACTER: &str = "invalid character in a hexadecimal string";

/// The message of a content operand read with the gs reading of hexadecimal strings: inside an
/// array that is itself the operand, a hexadecimal string with an invalid character whose `>`
/// begins a `>>`. Ghostscript reports an error and skips the operator.
///
pub const HEX_CLOSED_BY_DICT_CLOSE: &str =
    "hexadecimal string with an invalid character closed by >> inside an array";

/// The message of a content operand read with the gs reading that is a dictionary whose items do
/// not pair: an odd number, or an item at a key position that is not a name, counted after the
/// items dropped. Ghostscript drops such a dictionary and reads on after its `>>`.
///
pub const DICT_UNPAIRED: &str = "dictionary whose items do not pair";

/// The warning `pdf.gs_repair` of a content operand read with the gs reading (`s1149_a`, `s_*`):
/// a `]` closed a dictionary as an array of the items read since its `<<`, as gs does. Once per
/// operand, at the first such `]`.
///
pub const DICT_CLOSED_BY_ARRAY_CLOSE: &str =
    "dictionary closed by ]: read as an array of its items";

/// The warning `pdf.gs_repair` of an inline image dictionary read with the gs reading: a `]` at
/// the dictionary's own level is no item and the reading goes on. Once per dictionary, at the
/// first such `]`.
pub const STRAY_ARRAY_CLOSE: &str =
    "closing delimiter ] in an inline image dictionary without an opening one: ignored";

/// The warning `pdf.gs_repair` of a content operand read by [`crate::Object::operand_gs`]: an
/// integer token beyond 64 bits at the operand's own level is the real of its decimal value, as gs
/// reads it (§7.3.3: "a signed decimal integer"; the range is an implementation limit, Annex C).
/// Once per operand.
pub const INTEGER_AS_REAL: &str = "integer out of i64 range: read as a real";

/// The length from which gs 10.08 drops the first characters of a content number token, by
/// blocks of this length (`s1165_more`, `pl_r2`, `pl_i357r5`, `pl_i512`, `pl_i600`).
///
pub const LONG_NUMBER_LEN: usize = 256;

/// The end of the warning `pdf.gs_limit` of a content operand: a valid number token of
/// [`LONG_NUMBER_LEN`] characters or more whose value is finite keeps that value (§7.3.3), where
/// gs reads what follows its first 256 characters. The warning starts with `number token of N
/// characters: `; once per operand.
pub const LONG_NUMBER: &str = "the whole token is read, its value taken by the standard (ISO 32000-2, \
                               7.3.3)";

/// The middle of the warning `pdf.gs_repair` of a content operand read by
/// [`crate::Object::operand_gs`]: an unsigned integer token of N characters beyond the `f64`
/// range, at the operand's own level, is read as gs reads it: its first 256·(N div 256)
/// characters dropped, the rest read as an integer token. The warning is `number token of N
/// characters beyond the f64 range: the first M characters dropped`, then `, the rest read as
/// V, as gs does` or [`NUMBER_DROPPED`].
pub const BEYOND_F64: &str = "characters beyond the f64 range: the first ";

/// The end of the warning of [`BEYOND_F64`] when nothing is left after the dropped characters:
/// the operand is null and the run pushes no operand.
pub const NUMBER_DROPPED: &str = " characters dropped: no operand";

/// The end of the warning `pdf.gs_repair` of a content operand read by
/// [`crate::Object::operand_gs`]: a reference `N G R` with N or G an unsigned integer above
/// 4294967299, bare or an item of an array operand, is null; the run drops the operand with the
/// operands before it. The warning starts with `reference N G R `; once per operand, at the first
/// such reference.
pub const REFERENCE_BEYOND: &str =
    "beyond 4294967299 in content: the operand dropped with the operands before it";

/// The warning `pdf.gs_repair` of a content operand read with the gs reading: a hexadecimal string
/// with an invalid character inside an array or a dictionary is no item and the reading goes on
/// after its bad pair. Once per operand.
pub const HEX_ITEM: &str = "hexadecimal string with an invalid character inside an array or a \
                            dictionary: no item, read on after its bad pair";

/// The error of a value that reaches the end of the lexer slice inside an array or a dictionary.
pub const UNCLOSED: &str = "unclosed array or dictionary";

/// The warning `pdf.gs_repair` of a content operand read with the gs reading that holds a
/// dictionary of [`DICT_UNPAIRED`] inside an array or a dictionary: that dictionary is no item.
/// Once per operand, at the first such `<<`.
pub const DICT_UNPAIRED_ITEM: &str =
    "dictionary whose items do not pair inside an array or a dictionary: no item";

/// Bytes of a hexadecimal string (§7.3.4.3); `raw` is without `<` and `>`. White-space is skipped,
/// an odd last digit is padded with 0, any other character is an error.
pub fn hex(raw: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(raw.len() / 2 + 1);
    let mut high = None;
    for &byte in raw {
        if whitespace(byte) {
            continue;
        }
        let digit = hex_digit(byte).ok_or_else(|| malformed(HEX_CHARACTER))?;
        match high.take() {
            Some(high) => out.push(high << 4 | digit),
            None => high = Some(digit),
        }
    }
    if let Some(high) = high {
        out.push(high << 4);
    }
    Ok(out)
}

/// Where gs goes on reading after a hexadecimal string with an invalid character. `raw` is the
/// bytes between `<` and the `>` that ends the token; white space is the six characters of ISO
/// 32000-2 Table 1. With `k` the first byte that is neither white space nor a hexadecimal digit
/// and `n` the count of bytes before it that are not white space, the go-on point is `k + 1`
/// when `n` is 0 or odd (the invalid byte is the first byte of the string or the second of its
/// pair), else right after the first byte after `k` that is not white space (the partner of the
/// pair), or the end. `None`: only white space lies between the go-on point and the end, the
/// string is closed and reading goes on after its `>` (also for a string without an invalid
/// byte); `Some(offset)`: reading goes on at `raw[offset]`, inside the string.
///
pub fn hex_go_on(raw: &[u8]) -> Option<usize> {
    let white = |byte: &u8| whitespace(*byte);
    let k = raw
        .iter()
        .position(|byte| !white(byte) && !byte.is_ascii_hexdigit())?;
    let n = raw.iter().take(k).filter(|byte| !white(byte)).count();
    let go_on = if n == 0 || n % 2 == 1 {
        k + 1
    } else {
        raw.iter()
            .enumerate()
            .skip(k + 1)
            .find(|(_, byte)| !white(byte))
            .map_or(raw.len(), |(index, _)| index + 1)
    };
    raw.iter()
        .skip(go_on)
        .any(|byte| !white(byte))
        .then_some(go_on)
}

#[cfg(test)]
mod tests;
