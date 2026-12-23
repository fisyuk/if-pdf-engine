//! T11: the substitution licence — by a test, without a code branch.

use super::sfnt;

/// `fsType` (OS/2) allows embedding a subset: none of the bits 0x0002 (Restricted), 0x0100 (no
/// subsetting), 0x0200 (bitmap only) is set; 'preview and print' and 'edit' allow it (decision
/// 2026-11-30).
fn embeddable(fs_type: u16) -> bool {
    fs_type & (0x0002 | 0x0100 | 0x0200) == 0
}

fn fs_type(data: &[u8]) -> u16 {
    let t = sfnt::tables(data).expect("tables");
    let os2 = t.get(b"OS/2").expect("OS/2");
    u16::from_be_bytes([os2[8], os2[9]])
}

#[test]
fn fs_type_rule() {
    for v in [0x0002, 0x0100, 0x0200, 0x0102] {
        assert!(!embeddable(v), "{v:#06x}");
    }
    for v in [0, 0x0004, 0x0008] {
        assert!(embeddable(v), "{v:#06x}");
    }
}

#[test]
fn substitutes_are_embeddable() {
    for (file, bytes) in crate::fontmap::FILES {
        assert!(embeddable(fs_type(bytes)), "{file}");
    }
    let cjk = crate::cjk::bytes().expect("PDFE CJK Sans");
    assert!(embeddable(fs_type(&cjk)), "{}", crate::cjk::FILE);
}

/// Code spaces of a predefined CMap by its text in `ifpdf-content` (with the `usecmap` base).
fn codespace(name: &str) -> Vec<(String, String)> {
    let blob = ifpdf_content::cmap::blob().expect("CMap blob");
    let (_, at, len, _) = ifpdf_content::cmap::index()
        .find(|e| e.0 == name)
        .expect("CMap in the index");
    let text = String::from_utf8_lossy(&blob[at..at + len]).into_owned();
    let mut out = Vec::new();
    if let Some(i) = text.find("usecmap")
        && let Some(slash) = text[..i].rfind('/')
    {
        out.extend(codespace(text[slash + 1..i].trim()));
    }
    let mut rest = text.as_str();
    while let Some(b) = rest.find("begincodespacerange") {
        let after = &rest[b + "begincodespacerange".len()..];
        let e = after.find("endcodespacerange").expect("end of the spaces");
        let tokens: Vec<String> = after[..e]
            .split_whitespace()
            .map(str::to_uppercase)
            .collect();
        for pair in tokens.chunks(2) {
            out.push((pair[0].clone(), pair.get(1).cloned().unwrap_or_default()));
        }
        rest = &after[e..];
    }
    out
}

/// The code spaces of predefined CMaps — two parsings of the text give one; `ToUnicode` is
/// written only for a CMap where all code spaces are two bytes (ISO 32000-2 §9.10.3).
///
#[test]
fn predefined_two_byte_spaces() {
    let mut two = 0;
    for (name, ..) in ifpdf_content::cmap::index() {
        let spaces = codespace(name);
        let expect = spaces
            .iter()
            .all(|(lo, hi)| lo.len() == 6 && hi.len() == 6)
            .then(|| {
                spaces
                    .iter()
                    .map(|(lo, hi)| {
                        let v = |t: &str| u64::from_str_radix(&t[1..5], 16).expect("hex");
                        (v(lo), v(hi))
                    })
                    .collect::<Vec<_>>()
            });
        assert_eq!(super::cid::predefined_two_byte(name), expect, "{name}");
        two += usize::from(expect.is_some());
    }
    assert!(two >= 10, "two-byte CMaps: {two}");
    for name in [
        "GBK-EUC-H",
        "KSCms-UHC-H",
        "UniJIS-UTF16-H",
        "UniGB-UTF16-V",
    ] {
        assert_eq!(super::cid::predefined_two_byte(name), None, "{name}");
    }
}
