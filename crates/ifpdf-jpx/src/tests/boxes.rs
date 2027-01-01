//! Own `jp2h` parsing: against the reference `jp2h.tsv` (Homebrew libopenjp2) and against hand-made
//! boxes by T.800, Annex I.

use std::fs;

use super::{decode_fixture, describe, fixture_files, fixtures};
use crate::jp2h::{self, Ihdr};
use crate::{ChannelDef, Colr, ErrorKind, Header, Limits, read_header, stands_alone};

/// The OpenJPEG `color_space` by its own parse (jp2.c reduces `colr` so: 16 → SRGB 1, 17 → GRAY 2,
/// 18 → SYCC 3, 24 → EYCC 4, 12 → CMYK 5, anything else → UNKNOWN −1; a raw J2K is UNSPECIFIED 0).
/// The comparison with the reference below checks this reduction.
fn color_space(header: &Header) -> (i32, Vec<u8>) {
    if header.codestream_only {
        return (0, Vec::new());
    }
    match header.boxes.colr.first() {
        Some(Colr::Enumerated(16)) => (1, Vec::new()),
        Some(Colr::Enumerated(17)) => (2, Vec::new()),
        Some(Colr::Enumerated(18)) => (3, Vec::new()),
        Some(Colr::Enumerated(24)) => (4, Vec::new()),
        Some(Colr::Enumerated(12)) => (5, Vec::new()),
        Some(Colr::Icc(icc)) => (-1, icc.clone()),
        _ => (-1, Vec::new()),
    }
}

/// A reference row without sample hashes: `golden.rs` compares those (Z1, Z2).
fn without_hashes(line: &str) -> String {
    line.split('\t')
        .map(|field| {
            if field.matches(':').count() == 5 {
                field.rsplit_once(':').unwrap().0.to_string()
            } else {
                field.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\t")
}

pub(crate) fn reference() -> Vec<(bool, String, String)> {
    let text = fs::read_to_string(fixtures().join("jp2h.tsv")).unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let (raw, rest) = l.split_once('\t').unwrap();
            let name = rest.split('\t').next().unwrap().to_string();
            (raw == "1", name, rest.to_string())
        })
        .collect()
}

#[test]
fn own_parse_matches_libopenjp2_reference() {
    let files = fixture_files();
    let reference = reference();
    assert_eq!(
        reference.len(),
        files.len() * 2,
        "jp2h.tsv does not cover all fixtures"
    );
    for (raw, name, expected) in reference {
        let data = &files.iter().find(|(n, _)| *n == name).unwrap().1;
        let header = read_header(data, &Limits::default()).unwrap();
        let decoded = decode_fixture(data, raw).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (cs, icc) = color_space(&header);
        let ours = describe(&name, &decoded, cs, &icc);
        assert_eq!(
            without_hashes(&ours),
            without_hashes(&expected),
            "{name}, raw {raw}"
        );
    }
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((8 + body.len()) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn ihdr(w: u32, h: u32, nc: u16, bpc: u8) -> Vec<u8> {
    let mut body = h.to_be_bytes().to_vec();
    body.extend_from_slice(&w.to_be_bytes());
    body.extend_from_slice(&nc.to_be_bytes());
    body.extend_from_slice(&[bpc, 7, 0, 0]);
    boxed(b"ihdr", &body)
}

fn file(header_boxes: &[Vec<u8>]) -> Vec<u8> {
    branded(b"jp2 \0\0\0\0jp2 ", header_boxes)
}

fn branded(ftyp: &[u8], header_boxes: &[Vec<u8>]) -> Vec<u8> {
    let mut out = jp2h::SIGNATURE.to_vec();
    out.extend(boxed(b"ftyp", ftyp));
    out.extend(boxed(b"jp2h", &header_boxes.concat()));
    out.extend(boxed(b"jp2c", &[0xFF, 0x4F, 0xFF, 0x51]));
    out
}

#[test]
fn t800_annex_i_boxes() {
    // I.5.3.3: METH 1 is enumerated; METH 2 is a restricted ICC; METH 3 is any ICC
    // (T.801); METH 4 is other.
    let enum12 = boxed(b"colr", &[1, 0, 0, 0, 0, 0, 12]);
    let icc = boxed(b"colr", &[2, 0, 0, b'a', b'b', b'c']);
    let any_icc = boxed(b"colr", &[3, 1, 0, 9, 9]);
    let other = boxed(b"colr", &[4, 1, 0, 9, 9]);
    // I.5.3.4: pclr: NE 3, NPC 2, B = 8 unsigned and 12 signed.
    let pclr = boxed(
        b"pclr",
        &[
            0, 3, 2, 7, 0x8B, 10, 0x0F, 0xFF, 20, 0x00, 0x01, 30, 0x08, 0x00,
        ],
    );
    // I.5.3.5: cmap: two rows (component 0, palette, columns 0 and 1).
    let cmap = boxed(b"cmap", &[0, 0, 1, 0, 0, 0, 1, 1]);
    // I.5.3.6: cdef: channel 0 colour 1, channel 1 alpha to the whole image.
    let cdef = boxed(b"cdef", &[0, 2, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0]);
    let data = file(&[
        ihdr(5, 3, 1, 7),
        enum12,
        icc,
        any_icc,
        other,
        pclr,
        cmap,
        cdef,
    ]);
    let parsed = jp2h::parse(&data).unwrap();
    assert_eq!(
        parsed.ihdr,
        Some(Ihdr {
            height: 3,
            width: 5,
            components: 1,
            bpc: 7,
            compression: 7
        })
    );
    assert_eq!(
        parsed.colr,
        vec![
            Colr::Enumerated(12),
            Colr::Icc(b"abc".to_vec()),
            Colr::Icc(vec![9, 9]),
            Colr::Other { method: 4 }
        ]
    );
    let palette = parsed.pclr.unwrap();
    assert_eq!(palette.entries, 3);
    assert_eq!(palette.columns, vec![(8, false), (12, true)]);
    assert_eq!(palette.values, vec![10, 0x0FFF, 20, 0x0001, 30, 0x0800]);
    assert_eq!(palette.cmap, vec![(0, 1, 0), (0, 1, 1)]);
    assert_eq!(
        parsed.cdef,
        vec![
            ChannelDef {
                index: 0,
                kind: 0,
                assoc: 1
            },
            ChannelDef {
                index: 1,
                kind: 1,
                assoc: 0
            }
        ]
    );
}

/// The order of several `colr` boxes (ISO 32000-2, 7.4.9; ITU-T T.801, M.11.7.2, Tables M.23 and
/// M.24): PREC, a signed byte, from the highest; APPROX 1 to 4, then 0; the file order at a tie; and
/// the file order in a plain JP2, whose fields are reserved. Each row: (PREC, APPROX) of the boxes
/// in the file, and their order.
#[test]
fn colr_boxes_by_precedence() {
    const JPX: &[u8] = b"jpx \0\0\0\0jp2 jpxb";
    const LISTED: &[u8] = b"jp2 \0\0\0\0jp2 jpxb";
    // The version number is no brand.
    const JP2: &[u8] = b"jp2 jpx jp2 ";
    type Row<'a> = (&'a [u8], &'a [(i8, u8)], &'a [usize]);
    let rows: [Row; 6] = [
        (JPX, &[(0, 1), (2, 1), (-1, 1)], &[1, 0, 2]),
        (JPX, &[(1, 0), (1, 4), (1, 1), (1, 2)], &[2, 3, 1, 0]),
        (JPX, &[(-3, 1), (0, 4)], &[1, 0]),
        (LISTED, &[(0, 2), (1, 2)], &[1, 0]),
        (JPX, &[(5, 3), (5, 3), (5, 3)], &[0, 1, 2]),
        (JP2, &[(0, 1), (2, 1), (-1, 1)], &[0, 1, 2]),
    ];
    for (ftyp, ranks, order) in rows {
        let mut boxes = vec![ihdr(1, 1, 1, 7)];
        for (at, &(prec, approx)) in ranks.iter().enumerate() {
            let body = [1, prec.cast_unsigned(), approx, 0, 0, 0, at as u8];
            boxes.push(boxed(b"colr", &body));
        }
        let parsed = jp2h::parse(&branded(ftyp, &boxes)).unwrap();
        let want: Vec<Colr> = (order.iter().map(|&at| Colr::Enumerated(at as u32))).collect();
        assert_eq!(parsed.colr, want, "{ranks:?}");
        assert_eq!(parsed.colr[parsed.colr_first], Colr::Enumerated(0));
    }
}

/// Rsiz is the two bytes after Lsiz (T.800, A.5.1); its highest bit says Part 2 (T.801, Table A.2).
/// Set here in a JP2 and in a bare codestream, it keeps a component from being decoded alone.
#[test]
fn rsiz_names_part_2() {
    for name in ["cmyk8_53.jp2", "gray8_raw.j2k"] {
        let mut data = fs::read(fixtures().join(name)).unwrap();
        let siz = data.windows(4).position(|w| w == jp2h::SOC_SIZ).unwrap() + 4;
        // Lsiz is 38 + 3 · components (T.800, Table A.9).
        let components = if name == "cmyk8_53.jp2" { 4 } else { 1 };
        assert_eq!(data[siz..siz + 2], [0, 38 + 3 * components as u8]);
        let header = read_header(&data, &Limits::default()).unwrap();
        assert!(!header.part2 && stands_alone(&header, components - 1));
        data[siz + 2] |= 0x80;
        assert_eq!(jp2h::rsiz(&data).map(|rsiz| rsiz >> 15), Some(1), "{name}");
    }
}

#[test]
fn box_lengths_zero_and_extended() {
    // I.4: LBox 1 is the length in XLBox (8 bytes); LBox 0 is to the end of the file.
    let mut colr = vec![0, 0, 0, 1];
    colr.extend_from_slice(b"colr");
    colr.extend_from_slice(&(16u64 + 7).to_be_bytes());
    colr.extend_from_slice(&[1, 0, 0, 0, 0, 0, 17]);
    let mut data = jp2h::SIGNATURE.to_vec();
    data.extend(boxed(b"jp2h", &[ihdr(1, 1, 1, 7), colr].concat()));
    data.extend_from_slice(&[0, 0, 0, 0]);
    data.extend_from_slice(b"jp2c");
    data.extend_from_slice(&[0xFF, 0x4F, 0xFF, 0x51, 1, 2, 3]);
    let parsed = jp2h::parse(&data).unwrap();
    assert_eq!(parsed.colr, vec![Colr::Enumerated(17)]);
    assert!(parsed.has_jp2c);
}

#[test]
fn broken_boxes_are_malformed() {
    let good = file(&[ihdr(1, 1, 1, 7), boxed(b"colr", &[1, 0, 0, 0, 0, 0, 17])]);
    // A box length larger than the data, a length smaller than the header, a truncated colr, a pclr
    // without entries.
    let mut long = good.clone();
    let at = jp2h::SIGNATURE.len() + 20; // jp2h after ftyp (20 bytes)
    long[at..at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut short = good.clone();
    short[at..at + 4].copy_from_slice(&3u32.to_be_bytes());
    let cut = file(&[ihdr(1, 1, 1, 7), boxed(b"colr", &[1, 0, 0, 0])]);
    let empty_pclr = file(&[ihdr(1, 1, 1, 7), boxed(b"pclr", &[0, 0, 1, 7])]);
    for data in [long, short, cut, empty_pclr] {
        let error = jp2h::parse(&data).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
    }
    assert!(jp2h::parse(&good).is_ok());
}

/// A `cdef` box of `rows` rows (T.800, I.5.3.6).
fn cdef(rows: u16) -> Vec<u8> {
    let mut body = rows.to_be_bytes().to_vec();
    body.resize(2 + 6 * usize::from(rows), 0);
    boxed(b"cdef", &body)
}

/// `count` entries of one kind in the first `jp2h`.
fn entries(kind: &str, count: u16) -> Vec<u8> {
    let colr = boxed(b"colr", &[1, 0, 0, 0, 0, 0, 17]);
    let mut boxes = vec![ihdr(1, 1, 1, 7)];
    match kind {
        "cdef" => boxes.push(cdef(count)),
        "cmap" => boxes.push(boxed(b"cmap", &vec![0; 4 * usize::from(count)])),
        _ => boxes.extend(vec![colr; usize::from(count)]),
    }
    file(&boxes)
}

/// The file of [`file`] with `extra` boxes before (`true`) or after its `jp2h`.
fn beside_header(before: bool, extra: &[u8]) -> Vec<u8> {
    let good = file(&[ihdr(1, 1, 1, 7), boxed(b"colr", &[1, 0, 0, 0, 0, 0, 17])]);
    let kind: &[u8] = if before { b"jp2h" } else { b"jp2c" };
    let at = good.windows(4).position(|w| w == kind).unwrap() - 4;
    [&good[..at], extra, &good[at..]].concat()
}

/// 256 entries are too many, also in a `cdef` that OpenJPEG alone reads: one behind the header
/// at the top level, one in a second header.
#[test]
fn more_than_255_entries_are_malformed() {
    let mut files: Vec<(&str, Vec<u8>)> = ["cdef", "cmap", "colr"]
        .map(|kind| (kind, entries(kind, 256)))
        .into();
    files.push(("top level", beside_header(false, &cdef(256))));
    files.push((
        "second jp2h",
        beside_header(false, &boxed(b"jp2h", &cdef(256))),
    ));
    for (name, data) in files {
        let error = jp2h::parse(&data).map(|_| ()).expect_err(name);
        assert_eq!(error.kind, ErrorKind::Malformed, "{name}: {error}");
        assert!(error.message.contains("more than 255"), "{name}: {error}");
    }
}

/// T6, guards: 255 entries parse, all of them kept; a `cdef` before the first header, which
/// OpenJPEG skips, is skipped whatever its length.
#[test]
fn entries_within_the_bound_parse() {
    for kind in ["cdef", "cmap", "colr"] {
        let parsed = jp2h::parse(&entries(kind, 255)).unwrap();
        let kept = match kind {
            "cdef" => parsed.cdef.len(),
            "cmap" => parsed.cmap.map_or(0, |rows| rows.len()),
            _ => parsed.colr.len(),
        };
        assert_eq!(kept, 255, "{kind}");
    }
    let parsed = jp2h::parse(&beside_header(true, &cdef(256))).unwrap();
    assert_eq!((parsed.cdef.len(), parsed.colr.len()), (0, 1));
}
