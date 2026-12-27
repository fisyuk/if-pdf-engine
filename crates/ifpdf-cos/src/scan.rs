//! A scan of the file by the tokens of §7.2 for the xref rebuild and the positions of the keywords
//! `endstream` and `endobj` for the stream boundary (R4, R8).
//!
//! One linear pass from `%PDF-` to the end: the body headers `N G obj`, `endobj`, the dictionaries
//! after `trailer` and the numbers after `startxref`. Strings, comments and stream data hide their
//! content. The cursor goes only forward; a jump over stream data is by binary search in the
//! `endstream` positions collected by one search over the bytes.

use crate::error::{Error, Limits, limit};
use crate::indirect;
use crate::ledger::{self, Ledger};
use crate::lexer::{Lexer, Token, TokenKind};
use crate::object::{Dict, ObjId};

const ENDSTREAM: &[u8] = b"endstream";
const ENDOBJ: &[u8] = b"endobj";

/// The positions of `endstream` and `endobj` by bytes (outside tokens: also inside strings and
/// data), in ascending order. At most `Limits::chain_entries` of each word (R8).
#[derive(Debug, Default)]
pub(crate) struct Keywords {
    endstream: Vec<usize>,
    endobj: Vec<usize>,
}

impl Keywords {
    /// One pass over the bytes from `from`.
    pub(crate) fn find(
        bytes: &[u8],
        from: usize,
        limits: &Limits,
        ledger: &Ledger,
    ) -> Result<Self, Error> {
        let mut keywords = Keywords::default();
        let mut at = from;
        while let Some(found) = bytes
            .get(at..)
            .and_then(|rest| rest.iter().position(|b| *b == b'e'))
        {
            let start = at + found;
            let rest = bytes.get(start..).unwrap_or_default();
            if rest.starts_with(ENDSTREAM) {
                ledger.charge(ledger::KEYWORD, 1, start)?;
                push(&mut keywords.endstream, start, limits, "endstream")?;
                at = start + ENDSTREAM.len();
            } else if rest.starts_with(ENDOBJ) {
                ledger.charge(ledger::KEYWORD, 1, start)?;
                push(&mut keywords.endobj, start, limits, "endobj")?;
                at = start + ENDOBJ.len();
            } else {
                at = start + 1;
            }
        }
        Ok(keywords)
    }

    /// The first `endstream` that starts not earlier than `at`.
    pub(crate) fn endstream_from(&self, at: usize) -> Option<usize> {
        first_from(&self.endstream, at)
    }

    /// The first word `word` that starts not earlier than `at`.
    pub(crate) fn from(&self, word: crate::indirect::Word, at: usize) -> Option<usize> {
        match word {
            crate::indirect::Word::Endstream => self.endstream_from(at),
            crate::indirect::Word::Endobj => self.endobj_from(at),
        }
    }

    /// The first `endobj` that starts not earlier than `at`.
    pub(crate) fn endobj_from(&self, at: usize) -> Option<usize> {
        first_from(&self.endobj, at)
    }
}

fn first_from(positions: &[usize], at: usize) -> Option<usize> {
    positions
        .get(positions.partition_point(|&position| position < at))
        .copied()
}

fn push(list: &mut Vec<usize>, at: usize, limits: &Limits, what: &str) -> Result<(), Error> {
    if list.len() >= limits.chain_entries {
        return Err(limit(format!("too many {what} during the scan")).offset(at));
    }
    grow(list);
    list.push(at);
    Ok(())
}

/// Room for one more item, a quarter of the list at a time: twice the list would be the peak of an
/// open that scans.
fn grow<T>(list: &mut Vec<T>) {
    if list.len() == list.capacity() {
        list.reserve_exact(list.len() / 4 + 16);
    }
}

/// The stream data by the scan: `stream` and the first `endstream` after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Data {
    /// `stream` at `keyword`, the first `endstream` after it at `endstream`.
    Ended { keyword: usize, endstream: usize },
    /// After `stream` at `keyword` there is no `endstream` to the end of the file: the rest is the
    /// data (item 4).
    Truncated { keyword: usize },
}

/// A body header found by the scan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Header {
    pub(crate) id: ObjId,
    /// The start of `N`.
    pub(crate) start: usize,
    /// The end of the `endobj` of this body; `None` — there is none before the next header or the
    /// end of the file.
    pub(crate) end: Option<usize>,
    pub(crate) data: Option<Data>,
}

/// A dictionary after `trailer`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Trailer {
    /// The start of the word `trailer`.
    pub(crate) at: usize,
    pub(crate) dict: Dict,
}

/// The result of the scan; positions are in the slice that was scanned.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub(crate) headers: Vec<Header>,
    pub(crate) trailers: Vec<Trailer>,
    /// The start of the word `startxref` and the number after it.
    pub(crate) startxrefs: Vec<(usize, u64)>,
    pub(crate) keywords: Keywords,
}

impl Scan {
    /// The lists grow no more: of what they were charged, above `before`, only their items stay.
    pub(crate) fn settle(&mut self, ledger: &Ledger, before: usize) {
        self.headers.shrink_to_fit();
        self.keywords.endstream.shrink_to_fit();
        self.keywords.endobj.shrink_to_fit();
        let keywords = self.keywords.endstream.len() + self.keywords.endobj.len();
        let others = self.trailers.len() + self.startxrefs.len();
        ledger.back_to(
            before
                + self.headers.len() * size_of::<Header>()
                + keywords * size_of::<usize>()
                + others * ledger::POSITION,
        );
    }
}

/// A dictionary after `trailer` that is not yet closed.
struct Pending {
    at: usize,
    start: usize,
    depth: usize,
}

/// A scan from `from` (the start of `%PDF-`) to the end of `bytes` (R3, 'Scan', items 1–6).
pub(crate) fn scan(
    bytes: &[u8],
    from: usize,
    limits: &Limits,
    ledger: &Ledger,
) -> Result<Scan, Error> {
    let keywords = Keywords::find(bytes, from, limits, ledger)?;
    let mut scan = Scan::default();
    let mut lexer = Lexer::new(bytes, from);
    // The two tokens before the current one: a header is an integer, an integer, `obj` in a row.
    let mut previous: [Option<Token>; 2] = [None, None];
    // A body that has no `endobj` yet.
    let mut open = false;
    let mut after_trailer: Option<usize> = None;
    let mut after_startxref: Option<usize> = None;
    let mut pending: Option<Pending> = None;
    let mut items_left = limits.value_items;
    // After an unclosed `<…` there is no closing `>` further: a lone `<` is a token error.
    let mut angle_closes = true;
    loop {
        lexer.skip_trivia();
        let at = lexer.position();
        let Some(&byte) = bytes.get(at) else {
            break;
        };
        let lone_angle = byte == b'<' && bytes.get(at + 1) != Some(&b'<');
        let token = if lone_angle && !angle_closes {
            None
        } else {
            match lexer.next() {
                Ok(Some(token)) => Some(token),
                Ok(None) => break,
                // An unclosed string swallows the rest of the file (item 2).
                Err(_) if byte == b'(' => break,
                Err(_) => {
                    angle_closes &= !lone_angle;
                    None
                }
            }
        };
        // A token error outside strings and comments — the byte is skipped (item 5).
        let Some(token) = token else {
            lexer.set_position(at + 1);
            previous = [None, None];
            after_trailer = None;
            after_startxref = None;
            pending = None;
            continue;
        };
        if let Some(trailer) = after_trailer.take()
            && token.kind == TokenKind::DictOpen
        {
            pending = Some(Pending {
                at: trailer,
                start: token.span.start,
                depth: 0,
            });
        }
        if let Some(keyword) = after_startxref.take()
            && token.is_unsigned(bytes)
            && let Some(value) = std::str::from_utf8(token.bytes(bytes))
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
        {
            if scan.startxrefs.len() >= limits.chain_entries {
                return Err(limit("too many startxref during the scan").offset(keyword));
            }
            ledger.charge(ledger::POSITION, 1, keyword)?;
            scan.startxrefs.push((keyword, value));
        }
        let word = |text: &[u8]| token.kind == TokenKind::Word && token.bytes(bytes) == text;
        if let Some(dict) = pending.as_mut() {
            match token.kind {
                TokenKind::DictOpen => dict.depth += 1,
                TokenKind::DictClose => dict.depth = dict.depth.saturating_sub(1),
                _ => {}
            }
            if token.kind == TokenKind::DictClose && dict.depth == 0 {
                let range = dict.start..token.span.end;
                let trailer = dict.at;
                pending = None;
                if let Ok((parsed, _)) =
                    indirect::dictionary(bytes, range, None, limits, &mut items_left)
                {
                    if scan.trailers.len() >= limits.chain_entries {
                        return Err(limit("too many trailer during the scan").offset(trailer));
                    }
                    ledger.charge(ledger::POSITION, 1, trailer)?;
                    scan.trailers.push(Trailer {
                        at: trailer,
                        dict: parsed,
                    });
                }
            } else if token.kind == TokenKind::Word
                && [&b"obj"[..], b"endobj", b"stream", b"trailer", b"startxref"]
                    .contains(&token.bytes(bytes))
            {
                // A body or file keyword in a dictionary — the dictionary is not closed.
                pending = None;
            }
        }
        if word(b"obj")
            && let [Some(number), Some(generation)] = &previous
            && number.is_unsigned(bytes)
            && generation.is_unsigned(bytes)
            && let Some(id) = id_of(bytes, number, generation)
        {
            if scan.headers.len() >= limits.chain_entries {
                return Err(
                    limit("too many N G obj headers during the scan").offset(number.span.start)
                );
            }
            open = true;
            ledger.charge(ledger::POSITION, 1, at)?;
            grow(&mut scan.headers);
            scan.headers.push(Header {
                id,
                start: number.span.start,
                end: None,
                data: None,
            });
        } else if word(ENDOBJ) {
            if std::mem::take(&mut open)
                && let Some(header) = scan.headers.last_mut()
            {
                header.end = Some(token.span.end);
            }
        } else if word(b"trailer") {
            after_trailer = Some(token.span.start);
        } else if word(b"startxref") {
            after_startxref = Some(token.span.start);
        } else if word(b"stream") {
            // A jump to the first `endstream` by bytes; `/Length` is not used (item 3).
            let keyword = token.span.start;
            let Some(endstream) = keywords.endstream_from(token.span.end) else {
                if open && let Some(header) = scan.headers.last_mut() {
                    header.data = Some(Data::Truncated { keyword });
                }
                break;
            };
            if open && let Some(header) = scan.headers.last_mut() {
                header.data = Some(Data::Ended { keyword, endstream });
            }
            let after = endstream + ENDSTREAM.len();
            // The next token after `endstream` (item 3): white space and comments by the lexer, a
            // comment equals a space (ISO 32000-2, 7.2.4). The first `endobj` by bytes from its start — it
            // itself, if it is `endobj` (the body ends with it; an `endobj` without a boundary the
            // lexer would later read as another word); otherwise the next `endobj`; none — the end
            // of the scan. The token after the white space is not parsed: a long string or comment
            // after `endstream` would otherwise be read here, and after the return to an `endobj`
            // inside them — again, for every `stream` in them (n², R8). The cursor never goes back.
            let mut ahead = Lexer::new(bytes, after);
            ahead.skip_trivia();
            let Some(next) = keywords.endobj_from(ahead.position()) else {
                break;
            };
            lexer.set_position(next);
            previous = [None, None];
            continue;
        }
        previous = [previous[1].take(), Some(token)];
    }
    scan.keywords = keywords;
    Ok(scan)
}

fn id_of(bytes: &[u8], number: &Token, generation: &Token) -> Option<ObjId> {
    let parse = |token: &Token| std::str::from_utf8(token.bytes(bytes)).ok();
    let num = parse(number)?.parse::<u32>().ok()?;
    let r#gen = parse(generation)?.parse::<u16>().ok()?;
    Some(ObjId::new(num, r#gen))
}

#[cfg(test)]
mod tests;
