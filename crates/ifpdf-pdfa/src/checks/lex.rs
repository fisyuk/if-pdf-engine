//! The lexical pass over an object body as it lies in the file: the facts of the byte rules
//! (hexadecimal strings, 6.1.6) and of the object limits (6.1.13; part 1 — 6.1.12), the keys and
//! the `/Length` of a stream dictionary. The stream data are not read: the pass ends at `stream`
//! or `endobj`. A reference `N G R` is one value, not two integers.
//!
//! The same lexer reads a decompressed content stream too ([`content`], T27): there are no
//! object-level stop words there (`stream`, `endobj`, `R` are words like any other), the `ID…EI`
//! tails of inline images are skipped.
use std::ops::Range;

use ifpdf_cos::ObjId;
use ifpdf_host::Cancel;

/// The value of a top dictionary key of a body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Top {
    Int(i64),
    Ref(ObjId),
    Other,
}

/// The result of the pass; the offsets are from the start of the body.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// A hexadecimal string with an odd number of digits.
    pub hex_odd: Vec<usize>,
    /// A hexadecimal string with a character outside 0–9, A–F, a–f.
    pub hex_bad: Vec<usize>,
    /// An integer outside [-2³¹, 2³¹ − 1].
    pub int_bad: Vec<usize>,
    /// Reals with |x| > 32,767 or 0 < |x| < 1.175·10⁻³⁸ (candidates of both parts).
    pub reals: Vec<(usize, f64)>,
    /// Strings longer than 32,767 bytes (after the escapes are expanded).
    pub strings: Vec<(usize, usize)>,
    /// Names longer than 127 bytes (after `#xx`).
    pub names: Vec<(usize, usize)>,
    /// Arrays of more than 8,191 elements.
    pub arrays: Vec<(usize, usize)>,
    /// Dictionaries of more than 4,095 pairs.
    pub dicts: Vec<(usize, usize)>,
    /// The keys of the top dictionary and the number and reference values.
    pub top: Vec<(Vec<u8>, Top)>,
    /// The end of the keyword `stream` (the offset of the byte after it).
    pub stream: Option<usize>,
    /// A content stream: the offset of a container beyond the nesting limit; the pass ended there.
    pub deep: Option<usize>,
    /// Bytes passed.
    pub bytes: usize,
}

fn white(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

fn delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn regular(byte: u8) -> bool {
    !white(byte) && !delimiter(byte)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// A token of the top dictionary (for the keys and `/Length`).
#[derive(Clone, Debug)]
enum Token {
    Name(Vec<u8>),
    Int(i64),
    R,
    Other,
}

/// The number of a token: `Some(Ok(integer))`, `Some(Err(real))`; not a number — `None`. An integer
/// wider than `i64` — `Ok(i64::MAX)` (outside the limits of all parts).
fn number(lexeme: &[u8]) -> Option<Result<i64, f64>> {
    let text = std::str::from_utf8(lexeme).ok()?;
    let digits = text.trim_start_matches(['+', '-']);
    if digits.is_empty() || text.len() - digits.len() > 1 {
        return None;
    }
    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(Ok(text.parse::<i64>().unwrap_or(i64::MAX)));
    }
    let dots = digits.bytes().filter(|byte| *byte == b'.').count();
    if dots == 1
        && digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        if digits == "." {
            return None;
        }
        let body = if digits.ends_with('.') {
            format!("{text}0")
        } else if digits.starts_with('.') {
            text.replacen('.', "0.", 1)
        } else {
            text.to_owned()
        };
        return body.parse::<f64>().ok().map(Err);
    }
    None
}

struct Lexer<'a> {
    body: &'a [u8],
    at: usize,
    scan: Scan,
    /// The open containers: whether a dictionary, the number of values, the start.
    stack: Vec<(bool, usize, usize)>,
    /// The last integers: the two before `R` are a reference.
    pending: Vec<(usize, i64)>,
    /// The tokens of the top dictionary.
    top: Vec<Token>,
    /// A content stream: without object-level stop words and without top dictionary keys.
    content: bool,
    /// The spans to skip (the `ID…EI` tails) in ascending order, and the number of the next one.
    skips: &'a [Range<usize>],
    skip: usize,
    /// From this offset the first word `BI` ends the pass.
    bi_after: Option<usize>,
    /// The limit of open containers: beyond it the pass ends (`Scan::deep`).
    depth: usize,
    /// The cancel flag of the check: read each [`POLL`]th turn, the first included.
    cancel: &'a Cancel,
}

/// Turns of [`Lexer::run`] between two polls of the cancel flag.
const POLL: u32 = 65_536;

impl Lexer<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.body.get(at).copied()
    }

    fn range(&mut self, at: usize, value: i64) {
        if !(i64::from(i32::MIN)..=i64::from(i32::MAX)).contains(&value) {
            self.scan.int_bad.push(at);
        }
    }

    fn flush(&mut self) {
        for (at, value) in std::mem::take(&mut self.pending) {
            self.range(at, value);
        }
    }

    /// A value in the current container.
    fn value(&mut self) {
        if let Some(top) = self.stack.last_mut() {
            top.1 += 1;
        }
    }

    fn in_top(&self) -> bool {
        self.stack.len() == 1 && self.stack.first().is_some_and(|top| top.0)
    }

    fn token(&mut self, token: Token) {
        if !self.content && self.in_top() {
            self.top.push(token);
        }
    }

    fn literal(&mut self) {
        let start = self.at;
        self.at += 1;
        let mut depth = 1usize;
        let mut length = 0usize;
        while let Some(byte) = self.byte(self.at) {
            self.at += 1;
            match byte {
                b'\\' => match self.byte(self.at) {
                    Some(b'\r') => {
                        self.at += 1;
                        if self.byte(self.at) == Some(b'\n') {
                            self.at += 1;
                        }
                    }
                    Some(b'\n') => self.at += 1,
                    Some(b'0'..=b'7') => {
                        let mut digits = 0;
                        while digits < 3 && matches!(self.byte(self.at), Some(b'0'..=b'7')) {
                            self.at += 1;
                            digits += 1;
                        }
                        length += 1;
                    }
                    Some(_) => {
                        self.at += 1;
                        length += 1;
                    }
                    None => {}
                },
                b'(' => {
                    depth += 1;
                    length += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    length += 1;
                }
                b'\r' => {
                    if self.byte(self.at) == Some(b'\n') {
                        self.at += 1;
                    }
                    length += 1;
                }
                _ => length += 1,
            }
        }
        if length > 32_767 {
            self.scan.strings.push((start, length));
        }
    }

    fn hex(&mut self) {
        let start = self.at;
        self.at += 1;
        let mut digits = 0usize;
        let mut bad = false;
        while let Some(byte) = self.byte(self.at) {
            self.at += 1;
            if byte == b'>' {
                break;
            }
            if white(byte) {
                continue;
            }
            digits += 1;
            if hex_value(byte).is_none() {
                bad = true;
            }
        }
        if digits % 2 == 1 {
            self.scan.hex_odd.push(start);
        }
        if bad {
            self.scan.hex_bad.push(start);
        }
        if digits.div_ceil(2) > 32_767 {
            self.scan.strings.push((start, digits.div_ceil(2)));
        }
    }

    fn name(&mut self) -> Vec<u8> {
        let start = self.at;
        self.at += 1;
        let mut decoded = Vec::new();
        while let Some(byte) = self.byte(self.at) {
            if !regular(byte) {
                break;
            }
            self.at += 1;
            if byte == b'#' {
                let high = self.byte(self.at).and_then(hex_value);
                let low = self.byte(self.at + 1).and_then(hex_value);
                if let (Some(high), Some(low)) = (high, low) {
                    decoded.push(high * 16 + low);
                    self.at += 2;
                    continue;
                }
            }
            decoded.push(byte);
        }
        if decoded.len() > 127 {
            self.scan.names.push((start, decoded.len()));
        }
        decoded
    }

    fn open(&mut self, dict: bool) {
        self.flush();
        self.token(Token::Other);
        self.value();
        let start = self.at;
        if self.stack.len() >= self.depth {
            self.scan.deep = Some(start);
            return;
        }
        self.at += if dict { 2 } else { 1 };
        self.stack.push((dict, 0, start));
    }

    fn close(&mut self, dict: bool) {
        self.flush();
        self.at += if dict { 2 } else { 1 };
        if self.stack.last().is_some_and(|top| top.0 == dict)
            && let Some((_, count, start)) = self.stack.pop()
        {
            if dict && count / 2 > 4_095 {
                self.scan.dicts.push((start, count / 2));
            }
            if !dict && count > 8_191 {
                self.scan.arrays.push((start, count));
            }
        }
    }

    /// A keyword or a number; `true` — the end of the pass (`stream`, `endobj`).
    fn word(&mut self) -> bool {
        let start = self.at;
        while self.byte(self.at).is_some_and(regular) {
            self.at += 1;
        }
        let lexeme = self.body.get(start..self.at).unwrap_or_default();
        match number(lexeme) {
            Some(Ok(value)) => {
                self.pending.push((start, value));
                if self.pending.len() > 2 {
                    let (at, value) = self.pending.remove(0);
                    self.range(at, value);
                }
                self.token(Token::Int(value));
                self.value();
            }
            Some(Err(real)) => {
                self.flush();
                let magnitude = real.abs();
                if magnitude > 32_767.0 || (magnitude != 0.0 && magnitude < 1.175e-38) {
                    self.scan.reals.push((start, real));
                }
                self.token(Token::Other);
                self.value();
            }
            None => match lexeme {
                b"BI" if self.bi_after.is_some_and(|after| start >= after) => {
                    self.flush();
                    self.at = start;
                    return true;
                }
                _ if self.content => {
                    self.flush();
                    self.value();
                }
                b"R" => {
                    self.pending.clear();
                    self.token(Token::R);
                    if let Some(top) = self.stack.last_mut() {
                        top.1 = top.1.saturating_sub(1);
                    }
                }
                b"stream" if self.stack.is_empty() => {
                    self.flush();
                    self.scan.stream = Some(self.at);
                    return true;
                }
                b"endobj" if self.stack.is_empty() => {
                    self.flush();
                    return true;
                }
                _ => {
                    self.flush();
                    self.token(Token::Other);
                    self.value();
                }
            },
        }
        false
    }

    /// Step over a span to skip, if the pass has reached it.
    fn skip(&mut self) {
        while let Some(range) = self.skips.get(self.skip) {
            if self.at < range.start {
                break;
            }
            self.at = self.at.max(range.end);
            self.skip += 1;
        }
    }

    fn run(mut self) -> Scan {
        let mut turns = 0u32;
        loop {
            if turns.is_multiple_of(POLL) && self.cancel.is_cancelled() {
                break;
            }
            turns = turns.wrapping_add(1);
            self.skip();
            let Some(byte) = self.byte(self.at) else {
                break;
            };
            if self.scan.deep.is_some() {
                break;
            }
            match byte {
                _ if white(byte) => self.at += 1,
                b'%' => {
                    while self.byte(self.at).is_some_and(|b| b != b'\r' && b != b'\n') {
                        self.at += 1;
                    }
                }
                b'(' => {
                    self.flush();
                    self.token(Token::Other);
                    self.value();
                    self.literal();
                }
                b'<' if self.byte(self.at + 1) == Some(b'<') => self.open(true),
                b'<' => {
                    self.flush();
                    self.token(Token::Other);
                    self.value();
                    self.hex();
                }
                b'>' if self.byte(self.at + 1) == Some(b'>') => self.close(true),
                b'[' => self.open(false),
                b']' => self.close(false),
                b'/' => {
                    self.flush();
                    let name = self.name();
                    self.token(Token::Name(name));
                    self.value();
                }
                _ if delimiter(byte) => {
                    self.flush();
                    self.at += 1;
                }
                _ => {
                    if self.word() {
                        break;
                    }
                }
            }
        }
        self.flush();
        self.scan.bytes = self.at;
        self.scan.top = pairs(&self.top);
        self.scan
    }
}

/// The 'key — value' pairs of the top dictionary: a number, a reference or other.
fn pairs(tokens: &[Token]) -> Vec<(Vec<u8>, Top)> {
    let mut out = Vec::new();
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let Token::Name(key) = token else {
            index += 1;
            continue;
        };
        let value = match (
            tokens.get(index + 1),
            tokens.get(index + 2),
            tokens.get(index + 3),
        ) {
            (Some(Token::Int(num)), Some(Token::Int(r#gen)), Some(Token::R)) => {
                index += 4;
                match (u32::try_from(*num), u16::try_from(*r#gen)) {
                    (Ok(num), Ok(r#gen)) => Top::Ref(ObjId::new(num, r#gen)),
                    _ => Top::Other,
                }
            }
            (Some(Token::Int(value)), _, _) => {
                index += 2;
                Top::Int(*value)
            }
            _ => {
                index += 2;
                Top::Other
            }
        };
        out.push((key.clone(), value));
    }
    out
}

/// Pass body `body` from byte `start` (after `obj`; for a member of `/ObjStm` — 0).
pub(crate) fn scan(body: &[u8], start: usize, cancel: &Cancel) -> Scan {
    Lexer {
        body,
        at: start,
        scan: Scan::default(),
        stack: Vec::new(),
        pending: Vec::new(),
        top: Vec::new(),
        content: false,
        skips: &[],
        skip: 0,
        bi_after: None,
        depth: usize::MAX,
        cancel,
    }
    .run()
}

/// Pass the decompressed content stream `bytes` (T27; the `/Contents` parts are joined with an LF).
/// `skips` — the `ID…EI` tails of inline images in ascending order: their bytes are not tokens.
/// `bi_after` — a stream with a broken token: from this offset (the end of the last record) the
/// pass ends at the first word `BI`, a tail without a record cannot be found. `depth` — the limit
/// of open containers: the stack does not grow with the decompressed stream; beyond the limit —
/// `Scan::deep` and the end of the pass.
pub(crate) fn content(
    bytes: &[u8],
    skips: &[Range<usize>],
    bi_after: Option<usize>,
    depth: usize,
    cancel: &Cancel,
) -> Scan {
    Lexer {
        body: bytes,
        at: 0,
        scan: Scan::default(),
        stack: Vec::new(),
        pending: Vec::new(),
        top: Vec::new(),
        content: true,
        skips,
        skip: 0,
        bi_after,
        depth,
        cancel,
    }
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_one_value_and_not_integers() {
        let scan = scan(
            b"<< /A [1 0 R 2 0 R 3000000000] /Length 5 0 R >>",
            0,
            &Cancel::new(),
        );
        assert_eq!(scan.int_bad.len(), 1, "only 3000000000");
        assert_eq!(scan.top.len(), 2);
        assert_eq!(
            scan.top.get(1),
            Some(&(b"Length".to_vec(), Top::Ref(ObjId::new(5, 0))))
        );
    }

    #[test]
    fn hex_and_literal_lengths() {
        let scan = scan(b"[<0A1> <0G> (a\\\nb\\101)]", 0, &Cancel::new());
        assert_eq!(scan.hex_odd, vec![1]);
        assert_eq!(scan.hex_bad, vec![7]);
        let real = number(b"-.5").and_then(Result::err);
        assert_eq!(real, Some(-0.5));
        assert_eq!(number(b"4.").and_then(Result::err), Some(4.0));
    }
}
