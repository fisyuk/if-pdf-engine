//! Writing content operators and numbers (§7.8.2).
//!
//! The lexical form is the same as for values ([`super`]): operands separated by spaces, then the
//! operator name, the line ends with LF. A line that would reach 256 characters is wrapped between
//! tokens (§7.5.1, note); tokens are not cut. The exception is text codes [`Operand::Codes`]: a hex
//! string of constant width with LF after every 60 codes (white-space inside a hex string is
//! ignored, §7.3.4.3).
//!
//! A number `f64` ([`number`]): NaN and ∞ are an error; an integral value in the `i32` range (ISO
//! 32000-1, Annex C, Table C.1) is an integer without a point, `-0.0` is `0`; otherwise the token
//! of [`Real::new`]: the shortest with an exact round trip, without an exponent. No rounding.
use super::{LINE, Line, Start};
use crate::error::{Error, malformed};
use crate::object::{Object, Real};

/// Text codes per line of the hex string [`Operand::Codes`]: `<` and 60 × 4 digits — 241
/// characters, the last line with `> Tj` — not more than 244 (§7.5.1, note).
pub const CODES_PER_LINE: usize = 60;

/// Write the number `value` to the end of `out` without a separator (R3).
pub fn number(out: &mut Vec<u8>, value: f64) -> Result<(), Error> {
    if !value.is_finite() {
        return Err(malformed("content number is not finite"));
    }
    if value.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) {
        // An integer in the i32 range: the conversion is exact, `-0.0` gives 0.
        out.extend_from_slice((value as i64).to_string().as_bytes());
        return Ok(());
    }
    out.extend_from_slice(Real::new(value)?.lexeme());
    Ok(())
}

/// An operand of a content operator.
#[derive(Clone, Copy, Debug)]
pub enum Operand<'a> {
    /// A number by the rule of [`number`].
    Num(f64),
    /// An integer in decimal notation.
    Int(i64),
    /// A name `/…` (`write::name`).
    Name(&'a [u8]),
    /// A string: literal or hex (`write::string`).
    Str(&'a [u8]),
    /// Text codes: a hex string, 4 digits per code (high byte first), LF after every
    /// [`CODES_PER_LINE`] codes, except the last. If this is the first operand of the operator, the
    /// place of the digits of code `i` is `Ops::len()` before the call `+ 1 + 4i + ⌊i/60⌋`.
    ///
    Codes(&'a [u16]),
    /// An array of operands.
    Array(&'a [Operand<'a>]),
    /// A PDF value, as `write::object` writes it.
    Object(&'a Object),
}

/// A stream of content operators.
pub struct Ops {
    out: Vec<u8>,
    line: Line,
}

impl Default for Ops {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Ops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ops").field("len", &self.out.len()).finish()
    }
}

impl Ops {
    pub fn new() -> Ops {
        Ops {
            out: Vec::new(),
            line: Line { column: 0 },
        }
    }

    /// The operator `operator` with operands `operands`; the line ends with LF. An error: a number
    /// is not finite, byte 0 in a name, the operator name is empty or not of regular characters
    /// (§7.2.2); then the stream is unchanged.
    pub fn op(&mut self, operands: &[Operand<'_>], operator: &str) -> Result<(), Error> {
        let operator = operator.as_bytes();
        if operator.is_empty() || !operator.iter().all(|byte| super::regular(*byte)) {
            return Err(malformed(format!(
                "content operator name is not made of regular characters: {}",
                crate::error::quote(operator)
            )));
        }
        let mark = (self.out.len(), self.line.column);
        let result = self.operands(operands, false);
        if let Err(error) = result {
            self.out.truncate(mark.0);
            self.line.column = mark.1;
            return Err(error);
        }
        self.line
            .emit(&mut self.out, operator, !operands.is_empty());
        self.out.push(b'\n');
        self.line.column = 0;
        Ok(())
    }

    /// Bytes written: the place of the next operator.
    pub fn len(&self) -> usize {
        self.out.len()
    }

    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    /// The bytes written.
    pub fn as_bytes(&self) -> &[u8] {
        &self.out
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.out
    }

    /// Operands in a row; `space` is the separator before the first.
    fn operands(&mut self, operands: &[Operand<'_>], mut space: bool) -> Result<(), Error> {
        for operand in operands {
            self.operand(operand, space)?;
            space = true;
        }
        Ok(())
    }

    fn operand(&mut self, operand: &Operand<'_>, space: bool) -> Result<(), Error> {
        let mut token = Vec::new();
        match operand {
            Operand::Num(value) => number(&mut token, *value)?,
            Operand::Int(value) => token.extend_from_slice(value.to_string().as_bytes()),
            Operand::Name(name) => super::name(&mut token, name)?,
            Operand::Str(bytes) => super::string(&mut token, bytes),
            Operand::Codes(codes) => {
                self.codes(codes, space);
                return Ok(());
            }
            Operand::Array(items) => {
                self.line.emit(&mut self.out, b"[", space);
                self.operands(items, false)?;
                self.line.emit(&mut self.out, b"]", false);
                return Ok(());
            }
            Operand::Object(value) => return self.object(value, space),
        }
        self.line.emit(&mut self.out, &token, space);
        Ok(())
    }

    /// A PDF value: a separator by the width of the first token, then `write::object`.
    fn object(&mut self, value: &Object, space: bool) -> Result<(), Error> {
        let mut first = Vec::new();
        match value {
            Object::Array(_) => first.push(b'['),
            Object::Dict(_) => first.extend_from_slice(b"<<"),
            scalar => super::scalar_token(&mut first, scalar)?,
        }
        let width = first.len() + usize::from(space);
        if self.line.column > 0 && self.line.column + width > LINE {
            self.out.push(b'\n');
            self.line.column = 0;
        } else if space {
            self.out.push(b' ');
            self.line.column += 1;
        }
        self.line.write(&mut self.out, Start::Object(value))
    }

    /// Text codes: a hex string of constant width (R17).
    fn codes(&mut self, codes: &[u16], space: bool) {
        let first = codes.len().min(CODES_PER_LINE);
        let closed = usize::from(codes.len() <= CODES_PER_LINE);
        let width = 1 + 4 * first + closed + usize::from(space);
        if self.line.column > 0 && self.line.column + width > LINE {
            self.out.push(b'\n');
            self.line.column = 0;
        } else if space {
            self.out.push(b' ');
            self.line.column += 1;
        }
        self.out.push(b'<');
        self.line.column += 1;
        for (index, code) in codes.iter().enumerate() {
            if index > 0 && index % CODES_PER_LINE == 0 {
                self.out.push(b'\n');
                self.line.column = 0;
            }
            let [high, low] = code.to_be_bytes();
            self.out.extend_from_slice(&[
                super::hex(high >> 4),
                super::hex(high & 15),
                super::hex(low >> 4),
                super::hex(low & 15),
            ]);
            self.line.column += 4;
        }
        self.out.push(b'>');
        self.line.column += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Limits;
    use crate::lexer::{Lexer, TokenKind};

    fn num(value: f64) -> String {
        let mut out = Vec::new();
        number(&mut out, value).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// Parsing the output with the `ifpdf-cos` lexer: operands as values, operators as words.
    #[derive(Debug, PartialEq)]
    enum Item {
        Operand(Object),
        Operator(Vec<u8>),
    }

    fn parse(bytes: &[u8]) -> Vec<Item> {
        let mut lexer = Lexer::new(bytes, 0);
        let mut items = Vec::new();
        while let Some(token) = lexer.next().unwrap() {
            if token.kind == TokenKind::Word {
                items.push(Item::Operator(token.bytes(bytes).to_vec()));
                continue;
            }
            let (object, warnings) =
                crate::object::operand(&mut lexer, token, &Limits::default()).unwrap();
            assert!(warnings.is_empty());
            items.push(Item::Operand(object));
        }
        items
    }

    /// An operand as the parse must read it.
    fn expected(operand: &Operand<'_>) -> Object {
        match operand {
            Operand::Num(value) => {
                let text = num(*value);
                if text.contains('.') {
                    Object::Real(Real::new(*value).unwrap())
                } else {
                    Object::Int(text.parse().unwrap())
                }
            }
            Operand::Int(value) => Object::Int(*value),
            Operand::Name(name) => Object::Name(crate::object::Name::new(name.to_vec())),
            Operand::Str(bytes) => Object::Str(bytes.to_vec()),
            Operand::Codes(codes) => {
                Object::Str(codes.iter().flat_map(|code| code.to_be_bytes()).collect())
            }
            Operand::Array(items) => Object::Array(items.iter().map(expected).collect()),
            Operand::Object(value) => (*value).clone(),
        }
    }

    fn lines_fit(bytes: &[u8]) {
        for line in bytes.split(|byte| *byte == b'\n') {
            assert!(line.len() <= LINE, "string of {} characters", line.len());
        }
    }

    #[test]
    fn numbers_by_rule() {
        assert_eq!(num(0.0), "0");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(1.0), "1");
        assert_eq!(num(-12.0), "-12");
        assert_eq!(num(612.0), "612");
        assert_eq!(num(2_147_483_647.0), "2147483647");
        assert_eq!(num(-2_147_483_648.0), "-2147483648");
        assert_eq!(num(2_147_483_648.0), "2147483648.0");
        assert_eq!(num(-2_147_483_649.0), "-2147483649.0");
        assert_eq!(num(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(num(0.5), "0.5");
        let small = num(1e-7);
        assert!(!small.contains(['e', 'E']), "{small}");
        assert_eq!(crate::lexer::real(small.as_bytes()).unwrap(), 1e-7);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(number(&mut Vec::new(), bad).is_err());
        }
    }

    #[test]
    fn operator_with_operands() {
        let mut ops = Ops::new();
        let dash = [Operand::Num(3.0), Operand::Num(1.5)];
        ops.op(&[Operand::Array(&dash), Operand::Int(0)], "d")
            .unwrap();
        ops.op(&[Operand::Name(b"Cs 1"), Operand::Str(b"a(b)")], "x")
            .unwrap();
        ops.op(&[], "Q").unwrap();
        assert_eq!(ops.as_bytes(), b"[3 1.5] 0 d\n/Cs#201 (a\\(b\\)) x\nQ\n");
        assert!(ops.op(&[Operand::Num(f64::NAN)], "w").is_err());
        assert!(ops.op(&[Operand::Name(b"a\0")], "cs").is_err());
        assert!(ops.op(&[], "").is_err());
        assert!(ops.op(&[], "a b").is_err());
        // The refusal left no bytes.
        assert_eq!(ops.len(), 33);
    }

    #[test]
    fn parsed_back_equal() {
        let object = Object::Dict(
            crate::object::Dict::from_pairs(vec![(
                crate::object::Name::new(b"MCID".to_vec()),
                Object::Int(3),
            )])
            .unwrap(),
        );
        let nested = [Operand::Name(b"a"), Operand::Num(-0.25)];
        let operands = [
            Operand::Num(0.1 + 0.2),
            Operand::Num(-2_147_483_648.0),
            Operand::Num(2_147_483_648.0),
            Operand::Int(-7),
            Operand::Name(b"F1"),
            Operand::Str(&[0, 1, 0xFF, b'(']),
            Operand::Str(b"plain"),
            Operand::Array(&nested),
            Operand::Object(&object),
        ];
        let mut ops = Ops::new();
        ops.op(&operands, "op").unwrap();
        let codes: Vec<u16> = (0..130u16).map(|i| i.wrapping_mul(509)).collect();
        ops.op(&[Operand::Codes(&codes)], "Tj").unwrap();
        let bytes = ops.into_bytes();
        let mut want: Vec<Item> = operands
            .iter()
            .map(|operand| Item::Operand(expected(operand)))
            .collect();
        want.push(Item::Operator(b"op".to_vec()));
        want.push(Item::Operand(expected(&Operand::Codes(&codes))));
        want.push(Item::Operator(b"Tj".to_vec()));
        assert_eq!(parse(&bytes), want);
    }

    #[test]
    fn wraps_between_tokens() {
        // 51 operands '1234' (5 characters each with a space) and an operator: a break before the
        // token that would bring the line to 256 characters.
        let operands = vec![Operand::Int(1234); 60];
        let mut ops = Ops::new();
        ops.op(&operands, "op").unwrap();
        let bytes = ops.into_bytes();
        lines_fit(&bytes);
        let lines: Vec<&[u8]> = bytes.split(|byte| *byte == b'\n').collect();
        // '1234' × 51 separated by spaces — 51·4 + 50 = 254 characters; the 52nd would give 259.
        assert_eq!(lines[0].len(), 254);
        assert!(!lines[0].ends_with(b" ") && !lines[1].starts_with(b" "));
        assert_eq!(parse(&bytes).len(), 61);
        // A long array and a value: the same rules.
        let items = vec![Operand::Num(0.123_456_789); 40];
        let object = Object::Array(vec![Object::Int(123_456_789); 40]);
        let mut ops = Ops::new();
        ops.op(&[Operand::Array(&items), Operand::Object(&object)], "x")
            .unwrap();
        let bytes = ops.into_bytes();
        lines_fit(&bytes);
        assert_eq!(
            parse(&bytes),
            vec![
                Item::Operand(expected(&Operand::Array(&items))),
                Item::Operand(object.clone()),
                Item::Operator(b"x".to_vec())
            ]
        );
    }

    #[test]
    fn codes_fixed_width() {
        for count in [0usize, 1, 60, 61, 120, 121, 16_383] {
            let codes: Vec<u16> = (0..count)
                .map(|i| (i as u16).wrapping_mul(40_503))
                .collect();
            let mut ops = Ops::new();
            ops.op(&[Operand::Name(b"F1"), Operand::Int(12)], "Tf")
                .unwrap();
            let start = ops.len();
            ops.op(&[Operand::Codes(&codes)], "Tj").unwrap();
            let bytes = ops.into_bytes();
            lines_fit(&bytes);
            assert_eq!(bytes[start], b'<');
            for (i, code) in codes.iter().enumerate() {
                let at = start + 1 + 4 * i + i / CODES_PER_LINE;
                assert_eq!(&bytes[at..at + 4], format!("{code:04X}").as_bytes());
            }
            // An LF inside a hex string — only after every 60 codes, except the last.
            let tail = &bytes[start..];
            let breaks = tail.iter().filter(|byte| **byte == b'\n').count();
            assert_eq!(breaks, count.saturating_sub(1) / CODES_PER_LINE + 1);
            assert!(tail.ends_with(b"> Tj\n"));
            assert_eq!(
                parse(&bytes[start..]),
                vec![
                    Item::Operand(expected(&Operand::Codes(&codes))),
                    Item::Operator(b"Tj".to_vec())
                ]
            );
        }
    }

    #[test]
    fn codes_after_other_operand() {
        // As a non-first operand the codes are also broken only by the line rule.
        let codes = vec![0x1234u16; 60];
        let mut ops = Ops::new();
        ops.op(&[Operand::Name(&[b'a'; 30]), Operand::Codes(&codes)], "x")
            .unwrap();
        let bytes = ops.into_bytes();
        lines_fit(&bytes);
        assert_eq!(parse(&bytes).len(), 3);
    }
}
