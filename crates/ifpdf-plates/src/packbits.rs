//! PackBits (TIFF 6.0, section 9): each row is packed separately. The encoder follows the note
//! of section 9: a run of 3 or more equal bytes is a replicate run; a run of 2 is a replicate
//! run except when a literal run precedes and a literal run follows it, then the three merge
//! into one literal run. A replicate run holds at most 128 bytes and a literal run at most 128
//! bytes; a longer repeat continues as further replicate runs. Where the note leaves a choice,
//! the bytes of gs 10.08.0 decide.

/// Runs of equal bytes of `row`: (byte, length).
fn runs(row: &[u8]) -> Vec<(u8, usize)> {
    let mut out: Vec<(u8, usize)> = Vec::new();
    for &b in row {
        match out.last_mut() {
            Some((v, n)) if *v == b => *n += 1,
            _ => out.push((b, 1)),
        }
    }
    out
}

/// A literal run of `bytes` (1…128 bytes per header).
fn literal(out: &mut Vec<u8>, bytes: &[u8]) {
    for part in bytes.chunks(128) {
        out.push((part.len() - 1) as u8);
        out.extend_from_slice(part);
    }
}

/// A replicate run of `n` (2…128) copies of `b`.
fn replicate(out: &mut Vec<u8>, b: u8, n: usize) {
    out.push((257 - n) as u8);
    out.push(b);
}

/// One row packed.
fn row(out: &mut Vec<u8>, data: &[u8]) {
    let runs = runs(data);
    let mut pending: Vec<u8> = Vec::new();
    for (i, &(b, n)) in runs.iter().enumerate() {
        let next_literal = runs.get(i + 1).is_some_and(|&(_, m)| m == 1);
        let merge = n == 2 && !pending.is_empty() && next_literal;
        if n == 1 || merge {
            pending.extend(std::iter::repeat_n(b, n));
            continue;
        }
        literal(out, &pending);
        pending.clear();
        let mut left = n;
        while left > 128 {
            replicate(out, b, 128);
            left -= 128;
        }
        if left == 1 {
            pending.push(b);
        } else {
            replicate(out, b, left);
        }
    }
    literal(out, &pending);
}

/// A strip of rows of `row_bytes` bytes, each row packed separately.
pub(crate) fn packbits_strip(rows: &[u8], row_bytes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for data in rows.chunks(row_bytes.max(1)) {
        row(&mut out, data);
    }
    out
}
