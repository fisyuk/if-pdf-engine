//! Own reader of the CFF facts `ifpdf_font` does not export: the `FontMatrix` of the
//! Top DICT and of each Font DICT of a CID-keyed program.
//!
//! Layout by Adobe Technical Note #5176, "The Compact Font Format Specification"
//! (<https://adobe-type-tools.github.io/font-tech-notes/pdfs/5176.CFF.pdf>): header with
//! `hdrSize` at byte 2 (§6), INDEX (§5), DICT operands (§4, Tables 3 and 5), Top DICT
//! operators `ROS` 12 30, `FontMatrix` 12 7 (default `[0.001 0 0 0.001 0 0]`), `FDArray`
//! 12 36 (§9, Table 9; §19). Every read is bounds-checked; loops end with the bytes.

/// DICT operand stack limit (§4: "an operand stack of 48 entries").
const STACK: usize = 48;

/// Facts of one CFF program.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Facts {
    /// The Top DICT holds `ROS` (a CID-keyed program).
    pub cid: bool,
    /// The Top DICT holds `FontMatrix`.
    pub top_matrix: bool,
    /// `FontMatrix` of each Font DICT of `FDArray` that holds one.
    pub fd_matrices: Vec<Vec<f64>>,
    /// Font DICTs read (step count).
    pub fds: u64,
}

impl Facts {
    /// The case `ifpdf_font` scales wrongly: a CID-keyed program without a Top DICT
    /// `FontMatrix` whose Font DICT `FontMatrix` differs from the default `[0.001 0 0
    /// 0.001 0 0]`.
    pub fn fd_matrix_alone(&self) -> bool {
        self.cid
            && !self.top_matrix
            && self
                .fd_matrices
                .iter()
                .any(|matrix| matrix.as_slice() != [0.001, 0.0, 0.0, 0.001, 0.0, 0.0])
    }
}

/// Facts of the CFF program `data`; `None` — not read as CFF.
pub(crate) fn read(data: &[u8]) -> Option<Facts> {
    let header = usize::from(*data.get(2)?);
    let (_, after_names) = index(data, header)?;
    let (tops, _) = index(data, after_names)?;
    let top = dict(tops.first()?)?;
    let mut facts = Facts {
        cid: top.iter().any(|(op, _)| *op == 0x0c1e),
        top_matrix: top.iter().any(|(op, _)| *op == 0x0c07),
        ..Facts::default()
    };
    if !facts.cid {
        return Some(facts);
    }
    let at = top
        .iter()
        .find(|(op, _)| *op == 0x0c24)
        .and_then(|(_, operands)| operands.first())
        .and_then(|offset| integer(*offset))?;
    let (fds, _) = index(data, at)?;
    for fd in fds {
        facts.fds += 1;
        if let Some((_, matrix)) = dict(fd)?.into_iter().find(|(op, _)| *op == 0x0c07) {
            facts.fd_matrices.push(matrix);
        }
    }
    Some(facts)
}

/// Offset as an index into the data: a non-negative whole number.
fn integer(value: f64) -> Option<usize> {
    (value >= 0.0 && value.fract() == 0.0 && value <= f64::from(u32::MAX)).then_some(value as usize)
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

/// Operators of a DICT with their operands; an escaped operator is `0x0c00 | b1`.
fn dict(bytes: &[u8]) -> Option<Vec<(u16, Vec<f64>)>> {
    let mut entries = Vec::new();
    let mut operands = Vec::new();
    let mut at = 0;
    while let Some(&b0) = bytes.get(at) {
        at += 1;
        let value = match b0 {
            0..=21 => {
                let op = if b0 == 12 {
                    let b1 = *bytes.get(at)?;
                    at += 1;
                    0x0c00 | u16::from(b1)
                } else {
                    u16::from(b0)
                };
                entries.push((op, std::mem::take(&mut operands)));
                continue;
            }
            28 => {
                let value = i16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]);
                at += 2;
                f64::from(value)
            }
            29 => {
                let value = i32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
                at += 4;
                f64::from(value)
            }
            30 => {
                let (value, used) = real(bytes.get(at..)?)?;
                at += used;
                value
            }
            32..=246 => f64::from(i32::from(b0) - 139),
            247..=250 => {
                let b1 = i32::from(*bytes.get(at)?);
                at += 1;
                f64::from((i32::from(b0) - 247) * 256 + b1 + 108)
            }
            251..=254 => {
                let b1 = i32::from(*bytes.get(at)?);
                at += 1;
                f64::from(-(i32::from(b0) - 251) * 256 - b1 - 108)
            }
            _ => return None,
        };
        if operands.len() == STACK {
            return None;
        }
        operands.push(value);
    }
    Some(entries)
}

/// A real operand (§4, Table 5): nibbles up to `0xf`; the value and the bytes used.
fn real(bytes: &[u8]) -> Option<(f64, usize)> {
    let mut text = String::new();
    for (used, byte) in bytes.iter().enumerate() {
        for nibble in [byte >> 4, byte & 0x0f] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble)),
                0xa => text.push('.'),
                0xb => text.push('E'),
                0xc => text.push_str("E-"),
                0xe => text.push('-'),
                0xf => return Some((text.parse().ok()?, used + 1)),
                _ => return None,
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const CIDCFF: &[u8] = include_bytes!("../../../../ifpdf-font/tests/fixtures/cid-fdarray.cff");

    /// Operands by the encodings of Table 3 and Table 5 of the CFF specification.
    #[test]
    fn operands_follow_the_specification() {
        let entries = dict(&[
            0x8b, 0xf7, 0x00, 0xfb, 0x00, 0x1c, 0x01, 0x00, 0x1d, 0xff, 0xff, 0xff, 0xfe, 0x1e,
            0x0a, 0x00, 0x09, 0x99, 0x99, 0x99, 0x3f, 0x0c, 0x07,
        ])
        .unwrap();
        assert_eq!(
            entries,
            vec![(
                0x0c07,
                vec![0.0, 108.0, -108.0, 256.0, -2.0, 0.000_999_999_93]
            )]
        );
        assert_eq!(real(&[0xe2, 0xa2, 0x5f]), Some((-2.25, 3)));
        assert_eq!(real(&[0x1c, 0x3f]), Some((1e-3, 2)));
    }

    /// The fixture is CID-keyed without a Top DICT `FontMatrix`, two Font DICTs without
    /// one: not the T125 case.
    #[test]
    fn fixture_has_no_fd_matrix() {
        let facts = read(CIDCFF).unwrap();
        assert!(facts.cid && !facts.top_matrix);
        assert_eq!(facts.fds, 2);
        assert!(facts.fd_matrices.is_empty());
        assert!(!facts.fd_matrix_alone());
    }

    /// Truncations of the fixture end without a panic.
    #[test]
    fn truncated_programs_end() {
        for end in 0..CIDCFF.len() {
            let _ = read(&CIDCFF[..end]);
        }
    }
}
