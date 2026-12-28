//! Adobe Glyph List: `fonts/agl/glyphlist.txt` of the commit
//! `4036a9ca80a62f64f9de4f7321a9a045ad0ecfd6`. Lines with one code are taken; lines with several
//! codes are skipped. A name `uniXXXX` of exactly 7 characters — Unicode XXXX. The codes of a
//! field text ask it too, and `ifpdf-font` depends on this crate.
//!

use std::collections::HashMap;
use std::sync::OnceLock;

/// The text of the list.
pub const GLYPHLIST: &str = include_str!("../fonts/agl/glyphlist.txt");

struct Tables {
    by_name: HashMap<&'static str, u32>,
    /// Unicode → the names of the list with it (list order).
    by_code: HashMap<u32, Vec<&'static str>>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut by_name = HashMap::new();
        let mut by_code: HashMap<u32, Vec<&'static str>> = HashMap::new();
        for line in GLYPHLIST.lines() {
            if line.starts_with('#') {
                continue;
            }
            let Some((name, codes)) = line.split_once(';') else {
                continue;
            };
            let mut parts = codes.split_ascii_whitespace();
            let (Some(code), None) = (parts.next(), parts.next()) else {
                continue;
            };
            let Ok(code) = u32::from_str_radix(code, 16) else {
                continue;
            };
            by_name.insert(name, code);
            by_code.entry(code).or_default().push(name);
        }
        Tables { by_name, by_code }
    })
}

/// The character of a glyph name of ZapfDingbats: `fonts/agl/zapfdingbats.txt` of the same
/// commit, one code in each line; the AGL has none of these names.
pub fn dingbat(name: &[u8]) -> Option<char> {
    static ALL: OnceLock<HashMap<&'static str, char>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        include_str!("../fonts/agl/zapfdingbats.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let (name, code) = line.split_once(';')?;
                let code = u32::from_str_radix(code, 16).ok()?;
                Some((name, char::from_u32(code)?))
            })
            .collect()
    });
    all.get(std::str::from_utf8(name).ok()?).copied()
}

/// The Unicode of a name: an AGL line with one code or `uniXXXX` of exactly 7 characters.
pub fn unicode(name: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(name).ok()?;
    if let Some(&code) = tables().by_name.get(text) {
        return Some(code);
    }
    uni(name)
}

/// The Unicode of a name of the form `uniXXXX` of exactly 7 characters.
pub fn uni(name: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(name).ok()?;
    let hex = text.strip_prefix("uni").filter(|h| h.len() == 4)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// The names of the list with Unicode `code` (lines with one code).
pub fn names(code: u32) -> &'static [&'static str] {
    tables().by_code.get(&code).map_or(&[], Vec::as_slice)
}

/// The Unicode values of a glyph name for text extraction: `uni` and four upper-case hex digits,
/// 7 characters in all, gives that value; otherwise the exact name in the list, lines of two to
/// four values included; no suffix is stripped.
pub fn text(name: &[u8]) -> Option<Vec<char>> {
    static ALL: OnceLock<HashMap<&'static str, Vec<char>>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        GLYPHLIST
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let (name, codes) = line.split_once(';')?;
                let values: Option<Vec<char>> = codes
                    .split_ascii_whitespace()
                    .map(|c| u32::from_str_radix(c, 16).ok().and_then(char::from_u32))
                    .collect();
                Some((name, values?))
            })
            .collect()
    });
    let text = std::str::from_utf8(name).ok()?;
    if let Some(hex) = text.strip_prefix("uni").filter(|h| h.len() == 4)
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(|c| vec![c]);
    }
    all.get(text).cloned()
}
