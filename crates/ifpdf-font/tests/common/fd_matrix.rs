//! `cid-fdarray.cff` with FontMatrix entries written in; `ifpdf-pdfx` includes the file too.
//!

/// `m FontMatrix` as DICT bytes, an operand other than 0 a real one (CFF specification, §4, Table 5).
fn entry(m: [f64; 6]) -> Vec<u8> {
    let operand = |k: f64| {
        if k == 0.0 {
            return vec![139];
        }
        let mut nibbles: Vec<u8> = format!("{k}")
            .bytes()
            .map(|c| match c {
                b'.' => 0xa,
                b'-' => 0xe,
                digit => digit - b'0',
            })
            .collect();
        nibbles.push(0xf);
        if nibbles.len() % 2 == 1 {
            nibbles.push(0xf);
        }
        let mut real = vec![30];
        real.extend(nibbles.chunks(2).map(|pair| pair[0] << 4 | pair[1]));
        real
    };
    let mut out: Vec<u8> = m.into_iter().flat_map(operand).collect();
    out.extend([12, 7]);
    out
}

/// [`with_fd_matrices`] with the scales `top` and `fds`.
pub fn with_matrices(source: &[u8], top: Option<f64>, fds: [f64; 2]) -> Vec<u8> {
    let scale = |k: f64| [k, 0.0, 0.0, k, 0.0, 0.0];
    with_fd_matrices(source, top.map(scale), fds.map(|k| Some(scale(k))))
}

/// The fixture `source` with a FontMatrix of `top` in the Top DICT and of `fds` in its two Font
/// DICTs. The offsets of the fixture (its dump): the Top DICT INDEX at 20 with one-byte offsets,
/// the DICT at 25…78, the five-byte `charset`, `CharStrings`, `FDArray` and `FDSelect` in it at
/// 53, 59, 65 and 72, the FDArray at 8945, only the two Private DICTs after it.
pub fn with_fd_matrices(
    source: &[u8],
    top: Option<[f64; 6]>,
    fds: [Option<[f64; 6]>; 2],
) -> Vec<u8> {
    let shifted = |at: usize, by: usize| {
        assert_eq!(source[at], 29);
        let offset = u32::from_be_bytes(source[at + 1..at + 5].try_into().unwrap());
        (offset + u32::try_from(by).unwrap()).to_be_bytes()
    };
    let extra = top.map(entry).unwrap_or_default();
    let mut out = source[..79].to_vec();
    out[24] += u8::try_from(extra.len()).unwrap();
    for at in [53, 59, 65, 72] {
        out[at + 1..at + 5].copy_from_slice(&shifted(at, extra.len()));
    }
    out.extend(&extra);
    out.extend(&source[79..8945]);
    let fds = fds.map(|m| m.map(entry).unwrap_or_default());
    let grow = extra.len() + fds[0].len() + fds[1].len();
    let dicts = [(8951, &fds[0]), (8966, &fds[1])].map(|(at, matrix)| {
        // `29 <size> 29 <offset> 18`: the Private DICT.
        let mut dict = source[at..at + 6].to_vec();
        dict.extend(shifted(at + 5, grow));
        dict.push(18);
        dict.extend(&source[at + 11..at + 15]);
        dict.extend(matrix);
        dict
    });
    let end = |len: usize| u8::try_from(1 + len).unwrap();
    out.extend([0, 2, 1, 1, end(dicts[0].len()), end(dicts.concat().len())]);
    out.extend(dicts.concat());
    out.extend(&source[8981..]);
    out
}
