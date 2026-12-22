//! Type 1 (PFB, PFA, a `FontFile` stream): bounds before FreeType and an identity FontMatrix in the
//! clear-text part (brief S1-18, R5; research/25 §4.4).
//!
//! The `/FontMatrix` of the clear-text part (an array or a procedure) is replaced by `[1 0 0 1 0
//! 0]`; with no key, the line `/FontMatrix [1 0 0 1 0 0] readonly def` is inserted at the start of
//! the line with `eexec`. For PFB the first segment's length is adjusted. A `/FontMatrix` in the
//! encrypted part is read by the PostScript execution of the program ([`encrypted_matrices`],
//! S1-280-P3f F2, S1-296). FreeType skips one after `/Private` and reads one before it
//! (`vendor/freetype-2.15.0/src/type1/t1load.c`, `parse_dict`): the latter is hidden from it
//! ([`hide_keys`]), so the identity of the clear text stays. Broken: no `eexec`, a PFB segment past
//! the end, an encrypted part shorter than 4 bytes, a matrix put where gs reports an error and
//! draws nothing.

use crate::bytes::{byte, find, le32, rfind, slice};
use crate::program::{Clauses, DEFAULT_MATRIX, Fault};

const IDENTITY: &[u8] = b"[1 0 0 1 0 0]";

/// The result of preparing a Type 1.
pub(crate) struct Normalized {
    pub bytes: Vec<u8>,
    pub matrix: [f64; 6],
    /// The matrix came from a definition of the encrypted part, as gs reads it
    /// ([`PRIVATE_MATRIX`]).
    pub repaired: Option<&'static str>,
    /// Where the standard's reading differs from gs's: the matrix ([`MATRIX_CLAUSE`]) and the
    /// fill ([`PAINT_CLAUSE`]).
    pub clauses: Clauses,
}

/// The repair of a Type 1 program whose clear text has no `/FontMatrix` and whose encrypted part
/// defines one: in `Private` (S1-280-P3f F2, measure `p3f`, `fm_only`), before it or after the
/// glyphs (S1-296 measures `s296`, `fm_before_c0`, and `s296b`, `fm_adef_c0`).
pub const PRIVATE_MATRIX: &str = "no FontMatrix in the clear text of the Type 1 program: the one \
     defined in its encrypted part taken";

/// The clause of a `/FontMatrix` put into the font dictionary after the glyphs, where gs takes the
/// clear-text one (S1-280-P3f F2, measure `p3f`, `fm_put`) and draws nothing without one
/// (`fm_putonly`, measure `p3f_f1`).
pub(crate) const MATRIX_CLAUSE: &str = "Type 1 FontMatrix: the last definition in the font \
     dictionary (ISO 32000-2 §9.9.1, Adobe Type 1 Font Format)";

/// The clause of a `/PaintType` other than 0: the glyphs are those of `PaintType` 0, painted by the
/// text rendering mode, where gs strokes them (S1-296 measure `s296`, `pt_col`, `pt_t1_1`,
/// `pt_t1_3`).
pub(crate) const PAINT_CLAUSE: &str =
    "Type 1 PaintType: ignored, the text rendering mode paints (ISO 32000-2 §9.9.1)";

/// PFB segments: (type, data). Type 3 is the end.
fn pfb_segments(data: &[u8]) -> Result<Vec<(u8, &[u8])>, Fault> {
    let bad = Fault::Broken("Type 1: PFB segment past the end of the program");
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        if byte(data, at) != Some(0x80) {
            return Err(Fault::Broken("Type 1: broken PFB segment header"));
        }
        let kind = byte(data, at + 1).ok_or(bad)?;
        if kind == 3 {
            break;
        }
        if !(1..=2).contains(&kind) {
            return Err(Fault::Broken("Type 1: broken PFB segment header"));
        }
        let len = le32(data, at + 2).ok_or(bad)?;
        let start = at + 6;
        let end = start.checked_add(len).ok_or(bad)?;
        out.push((kind, slice(data, start, end).ok_or(bad)?));
        at = end;
    }
    Ok(out)
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | 0)
}

/// The clear-text part and the encrypted one (after `eexec` and the white space).
pub(crate) fn split(data: &[u8]) -> Result<(usize, usize), Fault> {
    let eexec = find(data, b"eexec", 0).ok_or(Fault::Broken("Type 1: no eexec"))?;
    let mut start = eexec + 5;
    while byte(data, start).is_some_and(is_space) {
        start += 1;
    }
    Ok((eexec, start))
}

/// Whether the encrypted part is hexadecimal: by its first 4 bytes, as in FreeType's
/// `src/type1/t1parse.c`.
fn is_hex(cipher: &[u8]) -> bool {
    cipher.len() >= 4 && cipher.iter().take(4).all(u8::is_ascii_hexdigit)
}

/// The next eexec key after the cipher byte `c`.
fn next_key(r: u16, c: u8) -> u16 {
    (u16::from(c).wrapping_add(r))
        .wrapping_mul(52845)
        .wrapping_add(22719)
}

/// eexec decryption (r = 55665) with the 4 lead bytes.
fn decrypt_all(cipher: &[u8]) -> Vec<u8> {
    let bytes: Vec<u8> = if is_hex(cipher) {
        let digits: Vec<u8> = cipher
            .iter()
            .filter_map(|&b| char::from(b).to_digit(16).map(|d| d as u8))
            .collect();
        let (pairs, _) = digits.as_chunks::<2>();
        pairs.iter().map(|&[hi, lo]| (hi << 4) | lo).collect()
    } else {
        cipher.to_vec()
    };
    let mut r: u16 = 55665;
    bytes
        .iter()
        .map(|&c| {
            let p = c ^ (r >> 8) as u8;
            r = next_key(r, c);
            p
        })
        .collect()
}

/// eexec decryption without the 4 lead bytes.
pub(crate) fn decrypt(cipher: &[u8]) -> Vec<u8> {
    let mut plain = decrypt_all(cipher);
    // A hexadecimal part is at most half as long once decrypted.
    plain.split_off(4.min(plain.len()))
}

/// The encrypted part `cipher` whose names at the offsets `keys` of the decrypted one are unknown
/// to FreeType: `/FontMatrix` becomes `/XontMatrix`. The length, the lead bytes and the form stay:
/// of a hexadecimal part each digit is replaced in its place.
fn hide_keys(cipher: &[u8], keys: &[usize]) -> Vec<u8> {
    let mut plain = decrypt_all(cipher);
    for at in keys {
        if let Some(letter) = plain.get_mut(4 + at + 1) {
            *letter = b'X';
        }
    }
    let mut r: u16 = 55665;
    let bytes: Vec<u8> = plain
        .iter()
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = next_key(r, c);
            c
        })
        .collect();
    if !is_hex(cipher) {
        return bytes;
    }
    let mut digits = bytes
        .iter()
        .flat_map(|b| [b >> 4, b & 0xF])
        .filter_map(|d| char::from_digit(u32::from(d), 16));
    cipher
        .iter()
        .map(|&b| match b.is_ascii_hexdigit() {
            true => digits.next().map_or(b, |d| d as u8),
            false => b,
        })
        .collect()
}

/// The key `/name` as a separate name (not followed by a name letter).
pub(crate) fn find_key(data: &[u8], key: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        let hit = find(data, key, at)?;
        let next = byte(data, hit + key.len());
        if next.is_none_or(|b| is_space(b) || b"[{(/<".contains(&b)) {
            return Some(hit);
        }
        at = hit + 1;
    }
}

/// The FontMatrix value after the key: the `[...]`/`{...}` range and the numbers.
fn matrix_value(data: &[u8], key_end: usize) -> Result<((usize, usize), [f64; 6]), Fault> {
    let bad = Fault::Broken("Type 1: broken FontMatrix");
    let mut start = key_end;
    while byte(data, start).is_some_and(is_space) {
        start += 1;
    }
    let close = match byte(data, start) {
        Some(b'[') => b']',
        Some(b'{') => b'}',
        _ => return Err(bad),
    };
    let end = find(data, &[close], start).ok_or(bad)? + 1;
    let body = slice(data, start + 1, end - 1).ok_or(bad)?;
    let text = std::str::from_utf8(body).map_err(|_| bad)?;
    let numbers: Vec<f64> = text
        .split_ascii_whitespace()
        .map(str::parse::<f64>)
        .collect::<Result<_, _>>()
        .map_err(|_| bad)?;
    let matrix = <[f64; 6]>::try_from(numbers).map_err(|_| bad)?;
    Ok(((start, end), matrix))
}

/// The PostScript token that starts at or after `at` (white space skipped).
fn token(data: &[u8], at: usize) -> (&[u8], usize) {
    let mut start = at;
    while byte(data, start).is_some_and(is_space) {
        start += 1;
    }
    let mut end = start;
    while byte(data, end).is_some_and(|b| !is_space(b) && !b"()<>[]{}/%".contains(&b)) {
        end += 1;
    }
    (slice(data, start, end).unwrap_or_default(), end)
}

/// Whether the token before `at` is `dup`.
fn after_dup(data: &[u8], at: usize) -> bool {
    let mut end = at;
    while end > 0 && byte(data, end - 1).is_some_and(is_space) {
        end -= 1;
    }
    let start = end.saturating_sub(3);
    slice(data, start, end) == Some(b"dup")
        && byte(data, start.wrapping_sub(1)).is_none_or(|b| is_space(b) || b == b'}')
}

/// A `/FontMatrix` definition of the encrypted part.
#[derive(Clone, Copy)]
enum Definition {
    /// `/FontMatrix […] def`: in the dictionary on top of the dictionary stack.
    Def([f64; 6]),
    /// `dup /FontMatrix […] put`: in the dictionary on the operand stack.
    Put([f64; 6]),
}

/// The `/FontMatrix` definitions of the encrypted part: the last one of each place.
#[derive(Default)]
struct Encrypted {
    /// Before `/Private`.
    before: Option<Definition>,
    /// From `/Private` to `/CharStrings`.
    private: Option<Definition>,
    /// After the glyphs.
    after: Option<Definition>,
    /// The offsets of the keys before `/Private`, which FreeType reads.
    early: Vec<usize>,
}

/// The `/FontMatrix` definitions of the decrypted part `plain`, by the layout of a Type 1 program
/// (Adobe Type 1 Font Format): the clear text leaves the font dictionary on the operand stack,
/// `/Private` begins a dictionary of its own that ends after the glyphs. A `def` and a `dup … put`
/// are read in each of the three places (measures `p3f` of S1-280-P3f, `s296` and `s296b` of
/// S1-296); another form, or a program without `/Private`, is not measured (`Later`).
fn encrypted_matrices(plain: &[u8]) -> Result<Encrypted, Fault> {
    const LATER: Fault = Fault::Later("FontMatrix in the encrypted part of Type 1");
    let mut found = Encrypted::default();
    let mut from = 0;
    let private = find_key(plain, b"/Private", 0);
    let glyphs = private.and_then(|p| find_key(plain, b"/CharStrings", p));
    while let Some(at) = find_key(plain, b"/FontMatrix", from) {
        let private = private.ok_or(LATER)?;
        let ((_, end), matrix) = matrix_value(plain, at + 11).map_err(|_| LATER)?;
        let (mut op, mut next) = token(plain, end);
        while matches!(op, b"readonly" | b"executeonly" | b"noaccess") {
            (op, next) = token(plain, next);
        }
        let definition = match (op, after_dup(plain, at)) {
            (b"def" | b"ND" | b"|-", false) => Definition::Def(matrix),
            (b"put", true) => Definition::Put(matrix),
            _ => return Err(LATER),
        };
        let place = if at < private {
            found.early.push(at);
            &mut found.before
        } else if glyphs.is_none_or(|g| at < g) {
            &mut found.private
        } else {
            &mut found.after
        };
        *place = Some(definition);
        from = next;
    }
    Ok(found)
}

/// Whether the clear-text part gives a `/PaintType` other than 0.
fn paints_otherwise(clear: &[u8]) -> bool {
    find_key(clear, b"/PaintType", 0).is_some_and(|at| {
        let rest = slice(clear, at + 10, (at + 24).min(clear.len())).unwrap_or_default();
        rest.split(|&b| is_space(b)).find(|t| !t.is_empty()) != Some(b"0")
    })
}

/// The clear-text part with an identity FontMatrix and its own matrix, if it has one. `/PaintType`
/// stays: FreeType reads it and draws no outline by it.
fn fix_clear(clear: &[u8], eexec: usize) -> Result<(Vec<u8>, Option<[f64; 6]>), Fault> {
    match find_key(clear, b"/FontMatrix", 0) {
        Some(at) if at < eexec => {
            let ((start, end), matrix) = matrix_value(clear, at + 11)?;
            let mut out = Vec::with_capacity(clear.len() + 16);
            out.extend_from_slice(slice(clear, 0, start).unwrap_or_default());
            out.extend_from_slice(IDENTITY);
            out.extend_from_slice(clear.get(end..).unwrap_or_default());
            Ok((out, Some(matrix)))
        }
        _ => {
            let line = rfind(slice(clear, 0, eexec).unwrap_or_default(), b"\n")
                .or_else(|| rfind(slice(clear, 0, eexec).unwrap_or_default(), b"\r"))
                .map_or(0, |p| p + 1);
            let mut out = Vec::with_capacity(clear.len() + 48);
            out.extend_from_slice(slice(clear, 0, line).unwrap_or_default());
            out.extend_from_slice(b"/FontMatrix [1 0 0 1 0 0] readonly def\n");
            out.extend_from_slice(clear.get(line..).unwrap_or_default());
            Ok((out, None))
        }
    }
}

/// The encrypted part's `/FontMatrix` definitions ([`encrypted_matrices`]).
fn check_private(cipher: &[u8]) -> Result<Encrypted, Fault> {
    if cipher.len() < 4 {
        return Err(Fault::Broken(
            "Type 1: encrypted part is shorter than 4 bytes",
        ));
    }
    encrypted_matrices(&decrypt(cipher))
}

/// The program with the matrix chosen. One put into the font dictionary after the glyphs is its
/// last definition ([`MATRIX_CLAUSE`]), whatever stands before it. Otherwise the clear-text one,
/// as gs (S1-296 measures `s296`, `fm_before_c1`, `fm_privput_c1`, and `s296b`, `fm_adef_c1`,
/// `fm_bput_c1`); without it the one defined in the encrypted part, as gs ([`PRIVATE_MATRIX`]);
/// without any the default. A matrix put before the glyphs with none in the clear text: gs reports
/// errors and draws nothing (`fm_bput_c0`, `fm_privput_c0`). Definitions in several places with
/// none in the clear text are not measured.
fn with_matrix(
    bytes: Vec<u8>,
    clear: Option<[f64; 6]>,
    inside: &Encrypted,
    paint: bool,
) -> Result<Normalized, Fault> {
    let (matrix, repaired, clause) = match (clear, inside.before, inside.private, inside.after) {
        (clear, _, _, Some(Definition::Put(put))) => {
            (put, None, (clear != Some(put)).then_some(MATRIX_CLAUSE))
        }
        (Some(clear), ..) => (clear, None, None),
        (None, None, None, None) => (DEFAULT_MATRIX, None, None),
        (None, Some(Definition::Def(one)), None, None)
        | (None, None, Some(Definition::Def(one)), None)
        | (None, None, None, Some(Definition::Def(one))) => (one, Some(PRIVATE_MATRIX), None),
        (None, Some(Definition::Put(_)), None, None)
        | (None, None, Some(Definition::Put(_)), None) => {
            return Err(Fault::Broken(
                "Type 1: FontMatrix only put before the glyphs of the encrypted part",
            ));
        }
        (None, ..) => {
            return Err(Fault::Later(
                "FontMatrix in several places of the encrypted part of Type 1",
            ));
        }
    };
    Ok(Normalized {
        bytes,
        matrix,
        repaired,
        clauses: [clause, paint.then_some(PAINT_CLAUSE)],
    })
}

/// A Type 1 with an identity FontMatrix; bounds checked.
pub(crate) fn normalize(data: &[u8]) -> Result<Normalized, Fault> {
    if data.is_empty() {
        return Err(Fault::Broken("empty font program"));
    }
    if slice(data, 0, 2) == Some(&[0x80, 0x01]) {
        let segments = pfb_segments(data)?;
        let Some(&(1, clear)) = segments.first() else {
            return Err(Fault::Broken("Type 1: broken PFB segment header"));
        };
        let (eexec, _) = split(clear)?;
        let cipher: Vec<u8> = segments
            .iter()
            .skip(1)
            .take_while(|(kind, _)| *kind == 2)
            .flat_map(|(_, d)| d.iter().copied())
            .collect();
        let inside = check_private(&cipher)?;
        let (fixed, matrix) = fix_clear(clear, eexec)?;
        let len = u32::try_from(fixed.len()).map_err(|_| Fault::Broken("Type 1: segment"))?;
        let mut out = Vec::with_capacity(data.len() + 48);
        out.extend_from_slice(&[0x80, 0x01]);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&fixed);
        let rest = 6 + clear.len();
        let mut at = out.len();
        out.extend_from_slice(data.get(rest..).unwrap_or_default());
        if !inside.early.is_empty() {
            // The segments keep their headers: each takes as many bytes as it had.
            let mut hidden = hide_keys(&cipher, &inside.early).into_iter();
            for (_, segment) in segments.iter().skip(1).take_while(|(kind, _)| *kind == 2) {
                at += 6;
                let end = at + segment.len();
                for (to, from) in out.get_mut(at..end).into_iter().flatten().zip(&mut hidden) {
                    *to = from;
                }
                at = end;
            }
        }
        return with_matrix(out, matrix, &inside, paints_otherwise(clear));
    }
    let (eexec, start) = split(data)?;
    let cipher = data.get(start..).unwrap_or_default();
    let inside = check_private(cipher)?;
    let clear = slice(data, 0, start).unwrap_or_default();
    let (fixed, matrix) = fix_clear(clear, eexec)?;
    let mut out = fixed;
    if inside.early.is_empty() {
        out.extend_from_slice(cipher);
    } else {
        out.extend_from_slice(&hide_keys(cipher, &inside.early));
    }
    with_matrix(out, matrix, &inside, paints_otherwise(clear))
}

/// The program's own name (brief S1-129, D2): in the clear-text part (the first PFB segment, else
/// the bytes before `eexec`), the name literal after the first `/FontName` token, without its `/`,
/// up to PostScript white space or a delimiter `()<>[]{}/%`; `None` without a non-empty one.
pub(crate) fn font_name(data: &[u8]) -> Option<Vec<u8>> {
    let clear = if slice(data, 0, 2) == Some(&[0x80, 0x01]) {
        pfb_segments(data).ok()?.first()?.1
    } else {
        data.get(..split(data).ok()?.0)?
    };
    let key = b"/FontName";
    let rest = clear.get(find_key(clear, key, 0)? + key.len()..)?;
    let at = rest.iter().position(|&b| !is_space(b))?;
    let name = rest.get(at..)?.strip_prefix(b"/")?;
    let end = name
        .iter()
        .position(|&b| is_space(b) || b"()<>[]{}/%".contains(&b))
        .unwrap_or(name.len());
    name.get(..end)
        .filter(|n| !n.is_empty())
        .map(<[u8]>::to_vec)
}

/// The `/FontName` and `/FamilyName` of the clear-text part — for the Reserved Font Name test.
#[cfg(test)]
pub(crate) fn names(data: &[u8]) -> Vec<Vec<u8>> {
    let clear = if slice(data, 0, 2) == Some(&[0x80, 0x01]) {
        pfb_segments(data)
            .ok()
            .and_then(|s| s.first().map(|(_, d)| d.to_vec()))
            .unwrap_or_default()
    } else {
        data.to_vec()
    };
    let mut out = Vec::new();
    for key in [&b"/FontName"[..], b"/FamilyName", b"/FullName"] {
        if let Some(at) = find_key(&clear, key, 0) {
            let rest = clear.get(at + key.len()..).unwrap_or_default();
            let end = find(rest, b"def", 0).unwrap_or(rest.len()).min(rest.len());
            out.push(rest.get(..end).unwrap_or_default().trim_ascii().to_vec());
        }
    }
    out
}
