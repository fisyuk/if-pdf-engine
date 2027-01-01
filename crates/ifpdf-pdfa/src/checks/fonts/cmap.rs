//! Own reader of CMap programs (T101): `/WMode`, `usecmap`, the `CIDSystemInfo` of the
//! program and the largest CID of `cidrange` and `cidchar` (ISO 32000-1, 9.7.5.4; Adobe
//! Technical Note #5014). `ifpdf_content::cmap` does not export these facts. The reader
//! is a PostScript tokenizer, linear in the bytes; it never fails: what it cannot read
//! stays absent.
use std::collections::BTreeSet;

/// Facts of one CMap program.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Facts {
    /// `/WMode` of the program (absent — 0 by ISO 32000-1, Table 120).
    pub wmode: Option<i64>,
    /// Names given to `usecmap`, without repeats.
    pub usecmap: Vec<Vec<u8>>,
    pub registry: Option<Vec<u8>>,
    pub ordering: Option<Vec<u8>>,
    pub supplement: Option<i64>,
    /// Largest CID of `cidrange` and `cidchar`.
    pub max_cid: Option<u64>,
    /// `cidrange` and `cidchar` entries (one step each).
    pub entries: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Token<'a> {
    Name(&'a [u8]),
    Int(i64),
    Hex(Vec<u8>),
    Str(Vec<u8>),
    Op(&'a [u8]),
    /// `[` and `]` (the arrays of `bfrange`).
    Open,
    Close,
    Other,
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

/// Next token from `at`; `None` at the end.
pub(crate) fn next<'a>(data: &'a [u8], at: &mut usize) -> Option<Token<'a>> {
    loop {
        let byte = *data.get(*at)?;
        if white(byte) {
            *at += 1;
        } else if byte == b'%' {
            while data.get(*at).is_some_and(|&b| b != b'\n' && b != b'\r') {
                *at += 1;
            }
        } else {
            break;
        }
    }
    let byte = *data.get(*at)?;
    *at += 1;
    match byte {
        b'/' => {
            let start = *at;
            while data.get(*at).is_some_and(|&b| !white(b) && !delimiter(b)) {
                *at += 1;
            }
            Some(Token::Name(data.get(start..*at).unwrap_or_default()))
        }
        b'(' => Some(Token::Str(string(data, at))),
        b'<' if data.get(*at) == Some(&b'<') => {
            *at += 1;
            Some(Token::Other)
        }
        b'<' => {
            let mut digits = Vec::new();
            while let Some(&b) = data.get(*at) {
                *at += 1;
                if b == b'>' {
                    break;
                }
                if let Some(digit) = char::from(b).to_digit(16) {
                    digits.push(u8::try_from(digit).unwrap_or(0));
                }
            }
            if digits.len() % 2 == 1 {
                digits.push(0);
            }
            Some(Token::Hex(
                digits
                    .chunks(2)
                    .map(|pair| pair.iter().fold(0u8, |byte, digit| byte << 4 | digit))
                    .collect(),
            ))
        }
        b'>' => {
            if data.get(*at) == Some(&b'>') {
                *at += 1;
            }
            Some(Token::Other)
        }
        b'[' => Some(Token::Open),
        b']' => Some(Token::Close),
        b')' | b'{' | b'}' => Some(Token::Other),
        _ => {
            let start = *at - 1;
            while data.get(*at).is_some_and(|&b| !white(b) && !delimiter(b)) {
                *at += 1;
            }
            let word = data.get(start..*at).unwrap_or_default();
            Some(
                std::str::from_utf8(word)
                    .ok()
                    .and_then(|text| text.parse().ok())
                    .map_or(Token::Op(word), Token::Int),
            )
        }
    }
}

/// A literal string after its `(`: balanced parentheses, escapes of ISO 32000-1, 7.3.4.2.
fn string(data: &[u8], at: &mut usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    while let Some(&byte) = data.get(*at) {
        *at += 1;
        match byte {
            b'(' => {
                depth += 1;
                out.push(byte);
            }
            b')' if depth == 0 => break,
            b')' => {
                depth -= 1;
                out.push(byte);
            }
            b'\\' => {
                let Some(&escaped) = data.get(*at) else {
                    break;
                };
                *at += 1;
                match escaped {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(8),
                    b'f' => out.push(0x0C),
                    b'0'..=b'7' => {
                        let mut value = u32::from(escaped - b'0');
                        for _ in 0..2 {
                            match data.get(*at) {
                                Some(&digit @ b'0'..=b'7') => {
                                    value = value * 8 + u32::from(digit - b'0');
                                    *at += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(u8::try_from(value & 0xFF).unwrap_or(0));
                    }
                    b'\r' | b'\n' => {}
                    other => out.push(other),
                }
            }
            _ => out.push(byte),
        }
    }
    out
}

/// Big-endian value of a code of up to 8 bytes (longer codes keep their last 8).
fn value(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0u64, |value, &byte| value << 8 | u64::from(byte))
}

#[derive(Clone, Copy, PartialEq)]
enum Block {
    None,
    Range,
    Char,
}

/// Facts of the CMap program `data`.
pub(crate) fn read(data: &[u8]) -> Facts {
    let mut facts = Facts::default();
    let mut at = 0;
    let mut previous: Option<Token<'_>> = None;
    let mut block = Block::None;
    let mut operands: Vec<Token<'_>> = Vec::new();
    let mut used: BTreeSet<&[u8]> = BTreeSet::new();
    while let Some(token) = next(data, &mut at) {
        match (&token, block) {
            (Token::Op(b"begincidrange"), _) => {
                block = Block::Range;
                operands.clear();
            }
            (Token::Op(b"begincidchar"), _) => {
                block = Block::Char;
                operands.clear();
            }
            (Token::Op(b"endcidrange" | b"endcidchar"), _) => block = Block::None,
            (Token::Op(b"usecmap"), _) => {
                crate::tally::add("usecmap", 1);
                if let Some(Token::Name(name)) = &previous
                    && used.insert(*name)
                {
                    facts.usecmap.push(name.to_vec());
                }
            }
            (_, Block::Range | Block::Char) => {
                operands.push(token.clone());
                let need = if block == Block::Range { 3 } else { 2 };
                if operands.len() == need {
                    let cid = match operands.as_slice() {
                        [Token::Hex(lo), Token::Hex(hi), Token::Int(cid)] => u64::try_from(*cid)
                            .ok()
                            .map(|cid| cid.saturating_add(value(hi).saturating_sub(value(lo)))),
                        [Token::Hex(_), Token::Int(cid)] => u64::try_from(*cid).ok(),
                        _ => None,
                    };
                    if let Some(cid) = cid {
                        facts.max_cid = Some(facts.max_cid.map_or(cid, |max| max.max(cid)));
                    }
                    facts.entries = facts.entries.saturating_add(1);
                    operands.clear();
                }
            }
            (Token::Int(number), Block::None) => match previous {
                Some(Token::Name(b"WMode")) if facts.wmode.is_none() => {
                    facts.wmode = Some(*number);
                }
                Some(Token::Name(b"Supplement")) if facts.supplement.is_none() => {
                    facts.supplement = Some(*number);
                }
                _ => {}
            },
            (Token::Str(text), Block::None) => match previous {
                Some(Token::Name(b"Registry")) if facts.registry.is_none() => {
                    facts.registry = Some(text.clone());
                }
                Some(Token::Name(b"Ordering")) if facts.ordering.is_none() => {
                    facts.ordering = Some(text.clone());
                }
                _ => {}
            },
            _ => {}
        }
        previous = Some(token);
    }
    facts
}

/// Facts of a predefined CMap of ISO 32000-1, Table 118 from the resources of
/// `ifpdf_content::cmap`; a name it does not carry — `None`.
pub(crate) fn predefined(name: &[u8]) -> Option<Facts> {
    let (_, at, len, _) =
        ifpdf_content::cmap::index().find(|(known, ..)| known.as_bytes() == name)?;
    let blob = ifpdf_content::cmap::blob().ok()?;
    crate::tally::add("cmaps", 1);
    blob.get(at..at.checked_add(len)?).map(read)
}

/// Predefined CMaps of ISO 32000-1, 9.7.5.2, Table 118, besides `Identity-H` and
/// `Identity-V` ([`identity`]).
pub(crate) const TABLE_118: [&[u8]; 59] = [
    b"GB-EUC-H",
    b"GB-EUC-V",
    b"GBpc-EUC-H",
    b"GBpc-EUC-V",
    b"GBK-EUC-H",
    b"GBK-EUC-V",
    b"GBKp-EUC-H",
    b"GBKp-EUC-V",
    b"GBK2K-H",
    b"GBK2K-V",
    b"UniGB-UCS2-H",
    b"UniGB-UCS2-V",
    b"UniGB-UTF16-H",
    b"UniGB-UTF16-V",
    b"B5pc-H",
    b"B5pc-V",
    b"HKscs-B5-H",
    b"HKscs-B5-V",
    b"ETen-B5-H",
    b"ETen-B5-V",
    b"ETenms-B5-H",
    b"ETenms-B5-V",
    b"CNS-EUC-H",
    b"CNS-EUC-V",
    b"UniCNS-UCS2-H",
    b"UniCNS-UCS2-V",
    b"UniCNS-UTF16-H",
    b"UniCNS-UTF16-V",
    b"83pv-RKSJ-H",
    b"90ms-RKSJ-H",
    b"90ms-RKSJ-V",
    b"90msp-RKSJ-H",
    b"90msp-RKSJ-V",
    b"90pv-RKSJ-H",
    b"Add-RKSJ-H",
    b"Add-RKSJ-V",
    b"EUC-H",
    b"EUC-V",
    b"Ext-RKSJ-H",
    b"Ext-RKSJ-V",
    b"H",
    b"V",
    b"UniJIS-UCS2-H",
    b"UniJIS-UCS2-V",
    b"UniJIS-UCS2-HW-H",
    b"UniJIS-UCS2-HW-V",
    b"UniJIS-UTF16-H",
    b"UniJIS-UTF16-V",
    b"KSC-EUC-H",
    b"KSC-EUC-V",
    b"KSCms-UHC-H",
    b"KSCms-UHC-V",
    b"KSCms-UHC-HW-H",
    b"KSCms-UHC-HW-V",
    b"KSCpc-EUC-H",
    b"UniKS-UCS2-H",
    b"UniKS-UCS2-V",
    b"UniKS-UTF16-H",
    b"UniKS-UTF16-V",
];

/// `Identity-H` and `Identity-V` (ISO 32000-1, Table 118, "Generic").
pub(crate) fn identity(name: &[u8]) -> bool {
    name == b"Identity-H" || name == b"Identity-V"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_facts_the_rules_need() {
        let program = b"%!PS\n/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
            /CIDSystemInfo 3 dict dup begin /Registry (Adobe) def /Ordering (Ja\\160an1) def \
            /Supplement 2 def end def\n/CMapName /PdfeTest-H def /WMode 1 def\n\
            /Base-H usecmap /Base-H usecmap\n\
            2 begincidrange <0000> <00FF> 10 <0100> <0101> 70000 endcidrange\n\
            1 begincidchar <0200> 5 endcidchar\nendcmap\n";
        let facts = read(program);
        assert_eq!(facts.wmode, Some(1));
        assert_eq!(facts.usecmap, vec![b"Base-H".to_vec()]);
        assert_eq!(facts.registry.as_deref(), Some(b"Adobe".as_slice()));
        assert_eq!(facts.ordering.as_deref(), Some(b"Japan1".as_slice()));
        assert_eq!(facts.supplement, Some(2));
        // <0100>…<0101> from 70000: the last code gets 70000 + 1.
        assert_eq!(facts.max_cid, Some(70_001));
        assert_eq!(facts.entries, 3);
    }

    #[test]
    fn broken_programs_give_what_they_hold() {
        for program in [
            b"".as_slice(),
            b"1 begincidrange <00",
            b"(unterminated \\",
            b"/WMode",
            b"<< /Registry >> 3 begincidrange <00> 5",
        ] {
            let facts = read(program);
            assert_eq!(facts.max_cid, None, "{program:?}");
        }
    }

    #[test]
    fn table_118_names_have_resources() {
        // Every name of Table 118 has a resource with its character collection, and the
        // collection is the one Table 118 names by the name's group (Chinese S, Chinese T,
        // Japanese, Korean).
        for (index, name) in TABLE_118.iter().enumerate() {
            let facts = predefined(name).unwrap_or_else(|| panic!("{name:?}"));
            assert_eq!(
                facts.registry.as_deref(),
                Some(b"Adobe".as_slice()),
                "{name:?}"
            );
            let ordering: &[u8] = match index {
                0..14 => b"GB1",
                14..28 => b"CNS1",
                28..48 => b"Japan1",
                _ => b"Korea1",
            };
            assert_eq!(facts.ordering.as_deref(), Some(ordering), "{name:?}");
            assert!(facts.supplement.is_some(), "{name:?}");
        }
    }
}
