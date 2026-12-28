//! Own reader of the CFF fact `ifpdf_font` does not export: whether a program is CID-keyed.
//!
//!
//! Layout by Adobe Technical Note #5176, "The Compact Font Format Specification"
//! (<https://adobe-type-tools.github.io/font-tech-notes/pdfs/5176.CFF.pdf>): header with
//! `hdrSize` at byte 2 (§6), INDEX (§5), DICT operands (§4, Tables 3 and 5), Top DICT operator
//! `ROS` 12 30 (§9, Table 10). Every read is bounds-checked; loops end with the bytes.

/// DICT operand stack limit (§4: "an operand stack of 48 entries").
const STACK: usize = 48;

/// Whether the Top DICT of the CFF program `data` holds `ROS`; `false` — not read as CFF too.
pub(crate) fn cid_keyed(data: &[u8]) -> bool {
    let read = || {
        let (_, after_names) = index(data, usize::from(*data.get(2)?))?;
        let (tops, _) = index(data, after_names)?;
        Some(operators(tops.first()?)?.contains(&0x0c1e))
    };
    read().unwrap_or(false)
}

/// Entries of the INDEX at `at` and the offset just past it.
fn index(data: &[u8], at: usize) -> Option<(Vec<&[u8]>, usize)> {
    let count = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    if count == 0 {
        return Some((Vec::new(), at + 2));
    }
    let size = usize::from(*data.get(at + 2)?);
    if !(1..=4).contains(&size) {
        return None;
    }
    let offsets_at = at + 3;
    let table = data.get(offsets_at..offsets_at + (count + 1) * size)?;
    let offset = |slot: usize| {
        table
            .iter()
            .skip(slot * size)
            .take(size)
            .fold(0usize, |value, byte| (value << 8) | usize::from(*byte))
    };
    // Offsets count from the byte before the data (§5).
    let base = offsets_at + (count + 1) * size - 1;
    let mut entries = Vec::with_capacity(count);
    for slot in 0..count {
        let (start, end) = (offset(slot), offset(slot + 1));
        if start == 0 || end < start {
            return None;
        }
        entries.push(data.get(base + start..base + end)?);
    }
    Some((entries, base + offset(count)))
}

/// Operators of a DICT; an escaped one is `0x0c00 | b1`. Operands (Table 3) are passed over.
fn operators(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut found = Vec::new();
    let mut operands = 0;
    let mut at = 0;
    while let Some(&b0) = bytes.get(at) {
        at += 1;
        let size = match b0 {
            0..=21 => {
                found.push(if b0 == 12 {
                    let b1 = *bytes.get(at)?;
                    at += 1;
                    0x0c00 | u16::from(b1)
                } else {
                    u16::from(b0)
                });
                operands = 0;
                continue;
            }
            28 => 2,
            29 => 4,
            // A real: nibbles up to `0xf` (Table 5).
            30 => {
                let last = |byte: &u8| byte >> 4 == 0xf || byte & 0x0f == 0xf;
                bytes.get(at..)?.iter().position(last)? + 1
            }
            32..=246 => 0,
            247..=254 => 1,
            _ => return None,
        };
        at += size;
        if at > bytes.len() || operands == STACK {
            return None;
        }
        operands += 1;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CIDCFF: &[u8] = include_bytes!("../../../../ifpdf-font/tests/fixtures/cid-fdarray.cff");

    /// Operands of every encoding of Table 3 and Table 5 of the CFF specification are passed over.
    #[test]
    fn operands_follow_the_specification() {
        let entries = operators(&[
            0x8b, 0xf7, 0x00, 0xfb, 0x00, 0x1c, 0x01, 0x00, 0x1d, 0xff, 0xff, 0xff, 0xfe, 0x1e,
            0x0a, 0x00, 0x09, 0x99, 0x99, 0x99, 0x3f, 0x0c, 0x07, 0x1e, 0xe2, 0xa2, 0x5f, 0x11,
        ]);
        assert_eq!(entries, Some(vec![0x0c07, 0x11]));
        assert_eq!(operators(&[0x1d, 0x00, 0x00]), None);
    }

    /// The fixture is CID-keyed; its truncations end without a panic.
    #[test]
    fn truncated_programs_end() {
        assert!(cid_keyed(CIDCFF));
        for end in 0..CIDCFF.len() {
            let _ = cid_keyed(&CIDCFF[..end]);
        }
    }
}
