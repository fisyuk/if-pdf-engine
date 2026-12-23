//!
//!
//!
//! The base file is two pages of 100 × 100: page 1 — cyan and yellow squares of one stream (object
//! 5), page 2 — magenta (object 6); the replacement by an update — black. '+7' — all the table
//! offsets are shifted into the bodies; 'truncated' — the file ends after the last body.
use std::collections::BTreeMap;

use super::zlib;
use crate::{Body, File, ObjId, Object};

pub mod cases;

pub const HEAD: &[u8] = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n";
/// Page 1: cyan and yellow.
pub const C1: &[u8] = b"1 0 0 0 k 10 10 40 40 re f\n0 0 1 0 k 50 50 40 40 re f\n";
/// Page 2: magenta.
pub const C2: &[u8] = b"0 1 0 0 k 10 10 80 80 re f\n";
/// Replacement: black.
pub const CK: &[u8] = b"0 0 0 1 k 10 10 80 80 re f\n";
/// The page of the third catalog: cyan 80 × 80.
pub const CC: &[u8] = b"1 0 0 0 k 10 10 80 80 re f\n";
pub const ID: &[u8] =
    b"/ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]";

/// A body: number, generation, value.
pub type Obj = (u32, u16, Vec<u8>);

/// A page of the base tree with the content `contents`.
pub fn page(contents: u32) -> Vec<u8> {
    format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> /Contents \
         {contents} 0 R >>"
    )
    .into_bytes()
}

/// A stream with `/Length` = the length of the data (or `length`) and the addition of the
/// dictionary `extra`.
pub fn stream(data: &[u8], extra: &[u8], length: Option<&[u8]>) -> Vec<u8> {
    let length = length.map_or_else(|| data.len().to_string().into_bytes(), <[u8]>::to_vec);
    [
        b"<< /Length ".as_slice(),
        &length,
        extra,
        b" >>\nstream\n",
        data,
        b"\nendstream",
    ]
    .concat()
}

/// The bodies of the base file.
pub fn base() -> Vec<Obj> {
    vec![
        (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            0,
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        ),
        (3, 0, page(5)),
        (4, 0, page(6)),
        (5, 0, stream(C1, b"", None)),
        (6, 0, stream(C2, b"", None)),
    ]
}

/// The second catalog 8 with one page K (`SECOND` of the script).
pub fn second() -> Vec<Obj> {
    vec![
        (8, 0, b"<< /Type /Catalog /Pages 9 0 R >>".to_vec()),
        (9, 0, b"<< /Type /Pages /Kids [10 0 R] /Count 1 >>".to_vec()),
        (
            10,
            0,
            b"<< /Type /Page /Parent 9 0 R /MediaBox [0 0 100 100] /Resources << >> /Contents 11 0 R >>"
                .to_vec(),
        ),
        (11, 0, stream(CK, b"", None)),
    ]
}

/// Body offsets: number → (offset, generation).
pub type Offsets = BTreeMap<u32, (usize, u16)>;

/// The header and bodies; offsets are from the start of `head`.
pub fn body(objs: &[Obj]) -> (Vec<u8>, Offsets) {
    body_with(objs, HEAD, 0, &BTreeMap::new())
}

/// The header `head` and bodies; offsets are from `start` (the position of `%` in the final file);
/// `endobjs` — its own tail of the body of a number instead of `\nendobj\n` (`body` of the script).
pub fn body_with(
    objs: &[Obj],
    head: &[u8],
    start: usize,
    endobjs: &BTreeMap<u32, Vec<u8>>,
) -> (Vec<u8>, Offsets) {
    let mut data = head.to_vec();
    let mut offsets = Offsets::new();
    for (num, r#gen, value) in objs {
        offsets.insert(*num, (start + data.len(), *r#gen));
        data.extend_from_slice(format!("{num} {gen} obj\n").as_bytes());
        data.extend_from_slice(value);
        data.extend_from_slice(
            endobjs
                .get(num)
                .map_or(b"\nendobj\n".as_slice(), Vec::as_slice),
        );
    }
    (data, offsets)
}

/// The table `0 rows`: live entries by `offsets`, the others free.
pub fn table(offsets: &Offsets, rows: u32) -> Vec<u8> {
    table_with(offsets, rows, b" \n", None, b"0000000000 65535 f")
}

/// The table `0 count` (by default `rows`) of `rows` entries with the entry end `eol` and the entry
/// of object 0 `obj0` (`table` of the script).
pub fn table_with(
    offsets: &Offsets,
    rows: u32,
    eol: &[u8],
    count: Option<u32>,
    obj0: &[u8],
) -> Vec<u8> {
    let mut out = format!("xref\n0 {}\n", count.unwrap_or(rows)).into_bytes();
    for num in 0..rows {
        let line = match (num, offsets.get(&num)) {
            (0, _) => obj0.to_vec(),
            (_, Some((offset, r#gen))) => format!("{offset:010} {gen:05} n").into_bytes(),
            _ => b"0000000000 00001 f".to_vec(),
        };
        out.extend_from_slice(&line);
        out.extend_from_slice(eol);
    }
    out
}

/// `startxref` of the `Classic` file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// At the table.
    Table,
    /// This number.
    At(usize),
    /// Neither a word nor a number.
    Absent,
}

/// Editing the table offsets by the already shifted offsets: number → (offset, generation).
pub type Fix = fn(&Offsets) -> Vec<(u32, (usize, u16))>;

/// Parameters of `classic` of the script: a file with a classic table.
#[derive(Clone, Debug)]
pub struct Classic {
    pub objs: Vec<Obj>,
    pub head: Vec<u8>,
    /// Bytes before `%PDF-`.
    pub prefix: Vec<u8>,
    /// Offsets from `%` (§7.5.2); otherwise from byte 0.
    pub rel: bool,
    /// The trailer dictionary; empty — no `trailer`; `None` — `/Size`, `/Root 1 0 R`, `/ID`.
    pub trailer: Option<Vec<u8>>,
    /// The shift of all table offsets.
    pub shift: usize,
    pub fix: Option<Fix>,
    /// Numbers without an entry.
    pub drop: Vec<u32>,
    pub entry_eol: &'static [u8],
    /// The number of entries in the subsection header.
    pub count: Option<u32>,
    pub obj0: &'static [u8],
    pub startxref: Start,
    /// Its own tail of the body of a number instead of `\nendobj\n`.
    pub endobjs: BTreeMap<u32, Vec<u8>>,
}

impl Default for Classic {
    fn default() -> Self {
        Self {
            objs: base(),
            head: HEAD.to_vec(),
            prefix: Vec::new(),
            rel: true,
            trailer: None,
            shift: 0,
            fix: None,
            drop: Vec::new(),
            entry_eol: b" \n",
            count: None,
            obj0: b"0000000000 65535 f",
            startxref: Start::Table,
            endobjs: BTreeMap::new(),
        }
    }
}

impl Classic {
    /// The base file with the bodies `objs`.
    pub fn of(objs: Vec<Obj>) -> Self {
        Self {
            objs,
            ..Self::default()
        }
    }

    pub fn build(&self) -> Vec<u8> {
        let start = if self.rel { 0 } else { self.prefix.len() };
        let (mut data, offsets) = body_with(&self.objs, &self.head, start, &self.endobjs);
        let mut offsets = offsets
            .into_iter()
            .map(|(num, (offset, r#gen))| (num, (offset + self.shift, r#gen)))
            .collect::<Offsets>();
        if let Some(fix) = self.fix {
            offsets.extend(fix(&offsets));
        }
        for num in &self.drop {
            offsets.remove(num);
        }
        let rows = self.objs.iter().map(|(num, ..)| num + 1).max().unwrap_or(1);
        let xref = start + data.len();
        data.extend_from_slice(&table_with(
            &offsets,
            rows,
            self.entry_eol,
            self.count,
            self.obj0,
        ));
        let trailer = self
            .trailer
            .clone()
            .unwrap_or_else(|| default_trailer(rows));
        if !trailer.is_empty() {
            data.extend_from_slice(b"trailer\n");
            data.extend_from_slice(&trailer);
            data.push(b'\n');
        }
        match self.startxref {
            Start::Table => data.extend_from_slice(format!("startxref\n{xref}\n").as_bytes()),
            Start::At(at) => data.extend_from_slice(format!("startxref\n{at}\n").as_bytes()),
            Start::Absent => {}
        }
        data.extend_from_slice(b"%%EOF\n");
        [self.prefix.as_slice(), &data].concat()
    }
}

/// The default trailer: `/Size rows /Root 1 0 R /ID …`.
fn default_trailer(rows: u32) -> Vec<u8> {
    [
        format!("<< /Size {rows} /Root 1 0 R ").as_bytes(),
        ID,
        b" >>",
    ]
    .concat()
}

/// A file with a classic table (`classic` of the script): offsets `+shift`, its own trailer,
/// `startxref: false` — without `startxref` and the number.
pub fn classic(objs: &[Obj], shift: usize, trailer: Option<&[u8]>, startxref: bool) -> Vec<u8> {
    Classic {
        shift,
        trailer: trailer.map(<[u8]>::to_vec),
        startxref: if startxref {
            Start::Table
        } else {
            Start::Absent
        },
        ..Classic::of(objs.to_vec())
    }
    .build()
}

/// Cut after the last `endobj\n`.
pub fn cut_after_last_obj(data: &[u8]) -> Vec<u8> {
    let end = data
        .windows(7)
        .rposition(|window| window == b"endobj\n")
        .map_or(data.len(), |at| at + 7);
    data.get(..end).unwrap_or_default().to_vec()
}

/// `dup_broken` and `dup_ok_xref`: two bodies 6 (M, then K), the table points to the first;
/// `broken` — all offsets +7.
pub fn dup_bodies(broken: bool) -> Vec<u8> {
    let mut objs = base();
    objs.push((6, 0, stream(CK, b"", None)));
    let (mut data, mut offsets) = body(&objs);
    let first6 = data
        .windows(8)
        .position(|window| window == b"6 0 obj\n")
        .unwrap_or_default();
    offsets.insert(6, (first6, 0));
    if broken {
        for entry in offsets.values_mut() {
            entry.0 += 7;
        }
    }
    let xref = data.len();
    data.extend_from_slice(&table(&offsets, 7));
    data.extend_from_slice(b"trailer\n");
    data.extend_from_slice(&default_trailer(7));
    data.extend_from_slice(format!("\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    data
}

/// `dup_ok_xref` with an entry of the number `zero` — `n` at offset 0 (`dupok_zero*`).
pub fn dup_with_zero(zero: u32) -> Vec<u8> {
    dup_with(Some(zero), false)
}

/// `dup_with` of the script: `dup_ok_xref`; `zero` — an entry of the number `n` at offset 0;
/// `lenbad` — body 5 has `/Length` shorter than the data.
pub fn dup_with(zero: Option<u32>, lenbad: bool) -> Vec<u8> {
    let mut objs = base();
    if lenbad {
        objs = replace_obj(&objs, 5, stream(C1, b"", Some(b"27")));
    }
    objs.push((6, 0, stream(CK, b"", None)));
    let (mut data, mut offsets) = body(&objs);
    let first6 = data
        .windows(8)
        .position(|window| window == b"6 0 obj\n")
        .unwrap_or_default();
    offsets.insert(6, (first6, 0));
    if let Some(zero) = zero {
        offsets.insert(zero, (0, 0));
    }
    let xref = data.len();
    data.extend_from_slice(&table(&offsets, 7));
    data.extend_from_slice(b"trailer\n");
    data.extend_from_slice(&default_trailer(7));
    data.extend_from_slice(format!("\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    data
}

/// As linearized (Annex F): object 7 `/Linearized`, the section `7 1` with the trailer `/Root 1 …
/// /Prev`, at the end the main table and a trailer without `/Root`; offsets `+shift`.
pub fn linearized_like(shift: usize) -> Vec<u8> {
    let mut pre = HEAD.to_vec();
    let o7 = pre.len();
    pre.extend_from_slice(
        b"7 0 obj\n<< /Linearized 1 /L 0 /H [0 0] /O 3 /E 0 /N 2 /T 0 >>\nendobj\n",
    );
    let fx = pre.len();
    let first_page = |main: usize| -> Vec<u8> {
        [
            format!(
                "xref\n7 1\n{:010} 00000 n \ntrailer\n<< /Size 8 /Root 1 0 R ",
                o7 + shift
            )
            .as_bytes(),
            ID,
            format!(" /Prev {:010} >>\n", main + shift).as_bytes(),
        ]
        .concat()
    };
    let body_start = fx + first_page(0).len();
    let mut data = Vec::new();
    let mut offsets = BTreeMap::new();
    for (num, r#gen, value) in base() {
        offsets.insert(num, body_start + data.len());
        data.extend_from_slice(format!("{num} {gen} obj\n").as_bytes());
        data.extend_from_slice(&value);
        data.extend_from_slice(b"\nendobj\n");
    }
    let main = body_start + data.len();
    let mut table = b"xref\n0 7\n0000000000 65535 f \n".to_vec();
    for offset in offsets.values() {
        table.extend_from_slice(format!("{:010} 00000 n \n", offset + shift).as_bytes());
    }
    [
        pre,
        first_page(main),
        data,
        table,
        format!("trailer\n<< /Size 8 >>\nstartxref\n{}\n%%EOF\n", fx + shift).into_bytes(),
    ]
    .concat()
}

/// PDF 1.5: 1–4 are compressed objects of the `/ObjStm` 7, 5 and 6 are direct, the xref stream is 8
/// (`xref_stream_file`).
pub fn xref_stream_file() -> Vec<u8> {
    xref_stream_with("", false, None)
}

/// Corrupting the bytes `range` of the compressed data (`b ^ 0x5A`).
fn spoil(data: &mut [u8], range: std::ops::Range<usize>) {
    for byte in data.get_mut(range).unwrap_or_default() {
        *byte ^= 0x5A;
    }
}

/// The last four bytes of zlib data, its adler32, inverted (`b ^ 0xFF`): a wrong sum.
fn wrong_sum(packed: &mut [u8]) {
    let start = packed.len().saturating_sub(4);
    for byte in packed.get_mut(start..).unwrap_or_default() {
        *byte ^= 0xFF;
    }
}

/// A defect of `xref_stream_file` beyond those of `xref_stream_with`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum XsDefect {
    /// The data of the object stream 7 with a wrong adler32.
    ObjStmBadSum,
    /// The data of the xref stream with a wrong adler32.
    XrefBadSum,
    /// `/Size 8`, the xref stream is 6 and the content of page 2 is 9, listed by `/Index [0 8 9 1]`:
    /// above `/Size`.
    ContentAboveSize,
}

/// `xref_stream_file` with a defect of [`XsDefect`].
pub fn xref_stream_defect(defect: XsDefect) -> Vec<u8> {
    xref_stream_build("", false, None, Some(defect))
}

/// `xref_stream_file` of the script with corruption: `objstm` — `bad_offset`, `bad_flate`, `bad_n`,
/// `bad_first`; `xs_bad_flate` — the xref stream data; `startxref` — its own number.
pub fn xref_stream_with(objstm: &str, xs_bad_flate: bool, startxref: Option<usize>) -> Vec<u8> {
    xref_stream_build(objstm, xs_bad_flate, startxref, None)
}

#[allow(clippy::too_many_lines)]
fn xref_stream_build(
    objstm: &str,
    xs_bad_flate: bool,
    startxref: Option<usize>,
    defect: Option<XsDefect>,
) -> Vec<u8> {
    let beyond = defect == Some(XsDefect::ContentAboveSize);
    let content2 = if beyond { 9 } else { 6 };
    let xs_num = if beyond { 6 } else { 8 };
    let members: [(u32, Vec<u8>); 4] = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        ),
        (3, page(5)),
        (4, page(content2)),
    ];
    let mut heads = Vec::new();
    let mut payload = Vec::new();
    for (num, value) in &members {
        heads.push(format!("{num} {}", payload.len()));
        payload.extend_from_slice(value);
        payload.push(b'\n');
    }
    let head = heads.join(" ") + "\n";
    let mut raw = [head.as_bytes(), &payload].concat();
    if objstm == "bad_offset" {
        let offset = raw.len() - head.len() - page(6).len() - 1;
        raw = replace1(&raw, format!("4 {offset}").as_bytes(), b"4 3");
    }
    let mut packed = zlib(&raw);
    if objstm == "bad_flate" {
        spoil(&mut packed, 10..30);
    }
    if defect == Some(XsDefect::ObjStmBadSum) {
        wrong_sum(&mut packed);
    }
    let count = members.len() + if objstm == "bad_n" { 3 } else { 0 };
    let first = head.len() + if objstm == "bad_first" { 7 } else { 0 };
    let objstm = stream(
        &packed,
        format!(" /Type /ObjStm /N {count} /First {first} /Filter /FlateDecode").as_bytes(),
        None,
    );
    let mut data = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (num, value) in [
        (5u32, stream(C1, b"", None)),
        (content2, stream(C2, b"", None)),
        (7, objstm),
    ] {
        offsets.insert(num, data.len());
        data.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        data.extend_from_slice(&value);
        data.extend_from_slice(b"\nendobj\n");
    }
    let xref = data.len();
    let mut rows = vec![(0u8, 0usize, 65535u16)];
    let numbers: Vec<u32> = if beyond {
        (1..8).chain([9]).collect()
    } else {
        (1..9).collect()
    };
    for num in numbers {
        rows.push(match num {
            1..=4 => (2, 7, u16::try_from(num - 1).unwrap_or_default()),
            _ if num == xs_num => (1, xref, 0),
            _ => (1, offsets.get(&num).copied().unwrap_or_default(), 0),
        });
    }
    let mut table = Vec::new();
    for (kind, field2, field3) in rows {
        table.push(kind);
        table.extend_from_slice(&u32::try_from(field2).unwrap_or_default().to_be_bytes());
        table.extend_from_slice(&field3.to_be_bytes());
    }
    let mut packed = zlib(&table);
    if xs_bad_flate {
        spoil(&mut packed, 4..20);
    }
    if defect == Some(XsDefect::XrefBadSum) {
        wrong_sum(&mut packed);
    }
    let size: &[u8] = if beyond {
        b"/Size 8 /Index [0 8 9 1]"
    } else {
        b"/Size 9"
    };
    let xs = stream(
        &packed,
        &[
            b" /Type /XRef ".as_slice(),
            size,
            b" /W [1 4 2] /Root 1 0 R ",
            ID,
            b" /Filter /FlateDecode",
        ]
        .concat(),
        None,
    );
    data.extend_from_slice(format!("{xs_num} 0 obj\n").as_bytes());
    data.extend_from_slice(&xs);
    data.extend_from_slice(
        format!(
            "\nendobj\nstartxref\n{}\n%%EOF\n",
            startxref.unwrap_or(xref)
        )
        .as_bytes(),
    );
    data
}

/// The bodies `objs` with the value of the number `num` replaced (`replace_obj` of the script).
pub fn replace_obj(objs: &[Obj], num: u32, value: Vec<u8>) -> Vec<Obj> {
    objs.iter()
        .map(|(n, r#gen, old)| {
            let value = if *n == num {
                value.clone()
            } else {
                old.clone()
            };
            (*n, *r#gen, value)
        })
        .collect()
}

/// The first occurrence of `needle` not earlier than `from`.
pub fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// Replacing the first occurrence of `from` with `to` (`bytes.replace(from, to, 1)`).
pub fn replace1(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    match find(data, from, 0) {
        Some(at) => [
            data.get(..at).unwrap_or_default(),
            to,
            data.get(at + from.len()..).unwrap_or_default(),
        ]
        .concat(),
        None => data.to_vec(),
    }
}

//
pub fn rebuild_cases() -> Vec<(&'static str, Vec<u8>)> {
    let objs = base();
    let with = |extra: Vec<Obj>| [objs.clone(), extra].concat();
    let inner = [
        b"6 0 obj\n".as_slice(),
        &stream(CK, b"", None),
        b"\nendobj\n",
    ]
    .concat();
    let emb = with(vec![(
        7,
        0,
        stream(&[b"%% embedded\n".as_slice(), &inner].concat(), b"", None),
    )]);
    let second7 = vec![
        (7, 0, b"<< /Type /Catalog /Pages 8 0 R >>".to_vec()),
        (8, 0, b"<< /Type /Pages /Kids [9 0 R] /Count 1 >>".to_vec()),
        (
            9,
            0,
            b"<< /Type /Page /Parent 8 0 R /MediaBox [0 0 100 100] /Resources << >> /Contents 10 0 R >>"
                .to_vec(),
        ),
        (10, 0, stream(CK, b"", None)),
    ];
    let two = with(second7.clone());
    let mut two_trailers = classic(&two, 7, Some(&default_trailer(11)), true);
    two_trailers.extend_from_slice(
        &[
            b"trailer\n<< /Size 11 /Root 7 0 R ".as_slice(),
            ID,
            b" >>\nstartxref\n999999\n%%EOF\n",
        ]
        .concat(),
    );
    let third = vec![
        (12, 0, b"<< /Type /Catalog /Pages 13 0 R >>".to_vec()),
        (13, 0, b"<< /Type /Pages /Kids [14 0 R] /Count 1 >>".to_vec()),
        (
            14,
            0,
            b"<< /Type /Page /Parent 13 0 R /MediaBox [0 0 100 100] /Resources << >> /Contents 15 0 R >>"
                .to_vec(),
        ),
        (15, 0, stream(CC, b"", None)),
    ];
    let mut inc_cut_size = classic(&objs, 7, None, true);
    inc_cut_size.extend_from_slice(
        &[
            b"4 0 obj\n".as_slice(),
            &page(8),
            b"\nendobj\n8 0 obj\n",
            &stream(CK, b"", None),
            b"\nendobj\n",
        ]
        .concat(),
    );
    let xs = xref_stream_file();
    let xs_cut = xs
        .windows(7)
        .position(|window| window == b"8 0 obj")
        .and_then(|at| xs.get(..at))
        .unwrap_or_default()
        .to_vec();
    let trailer =
        |root: &str| [format!("<< /Size 7 /Root {root} ").as_bytes(), ID, b" >>"].concat();
    vec![
        ("no_startxref", classic(&objs, 0, None, false)),
        ("xref_shift_all", classic(&objs, 7, None, true)),
        (
            "cut_after_objs",
            cut_after_last_obj(&classic(&objs, 0, None, true)),
        ),
        (
            "trailer_no_root_shift",
            classic(
                &objs,
                7,
                Some(&[b"<< /Size 7 ".as_slice(), ID, b" >>"].concat()),
                true,
            ),
        ),
        (
            "root_not_catalog",
            classic(&objs, 0, Some(&trailer("3 0 R")), true),
        ),
        (
            "root_missing_obj",
            classic(&objs, 0, Some(&trailer("99 0 R")), true),
        ),
        ("dup_broken", dup_bodies(true)),
        ("two_trailers_shift", two_trailers),
        (
            "two_catalogs_cut",
            cut_after_last_obj(&classic(&two, 0, Some(&default_trailer(11)), true)),
        ),
        ("xs_cut_after_objs", xs_cut),
        ("emb_shift", classic(&emb, 7, None, true)),
        (
            "unterm_then_dup6_shift",
            classic(
                &with(vec![
                    (7, 0, b"<< /S (abc >>".to_vec()),
                    (6, 0, stream(CK, b"", None)),
                ]),
                7,
                None,
                true,
            ),
        ),
        ("lin_shift", linearized_like(7)),
        ("inc_cut_size", inc_cut_size),
        (
            "Th_cat8_first_in_file_cut",
            body(&[second(), objs.clone()].concat()).0,
        ),
        (
            "three_catalogs_cut",
            body(&[objs.clone(), third, second()].concat()).0,
        ),
    ]
}

// Page colourants at the file level: shared by the P1 read tests and the P2 write tests.

/// The value of the dictionary key `id`; an error says what is wrong.
pub fn entry(file: &File, id: ObjId, key: &[u8]) -> Result<Option<Object>, &'static str> {
    match file.get(id) {
        Err(_) => Err("нечитаемо"),
        Ok(None) => Err("no object"),
        Ok(Some(parsed)) => match &parsed.body {
            Body::Object(Object::Dict(dict)) => Ok(dict.get(key).cloned()),
            _ => Err("не словарь"),
        },
    }
}

/// The colourants of the data: C, Y, M, K by the first appearance of a command at the line start;
/// 'pusto'.
pub fn ink(data: &[u8]) -> String {
    let marks: [(&[u8], &str); 4] = [
        (b"1 0 0 0 k", "C"),
        (b"0 0 1 0 k", "Y"),
        (b"0 1 0 0 k", "M"),
        (b"0 0 0 1 k", "K"),
    ];
    let mut seen = Vec::new();
    for line in data.split(|byte| *byte == b'\n' || *byte == b'\r') {
        for (mark, name) in marks {
            if line.starts_with(mark) && !seen.contains(&name) {
                seen.push(name);
            }
        }
    }
    match (seen.is_empty(), data.is_empty()) {
        (false, _) => seen.join("+"),
        (true, true) => String::from("пусто"),
        (true, false) => String::from("другое"),
    }
}

/// The colourants of the decoded content of the leaf page `leaf`.
pub fn page_ink(file: &File, leaf: ObjId) -> String {
    let contents = match entry(file, leaf, b"Contents") {
        Err(what) => return String::from(what),
        Ok(Some(Object::Ref(contents))) => contents,
        Ok(_) => return String::from("нет /Contents"),
    };
    let parsed = match file.get(contents) {
        Err(_) => return String::from("ошибка"),
        Ok(None) => return String::from("no object"),
        Ok(Some(parsed)) => parsed,
    };
    let Body::Stream(stream) = &parsed.body else {
        return String::from("not a stream");
    };
    if stream.dict.get(b"Filter").is_none() {
        return ink(&stream.data);
    }
    let mut data = Vec::new();
    let mut work = crate::filter::Work::new(1 << 24);
    let decoded = file.decode(stream, 1 << 24, &mut work, |block| {
        data.extend_from_slice(block);
    });
    match decoded {
        Ok(_) => ink(&data),
        Err(_) => format!("{} (ошибка распаковки)", ink(&data)),
    }
}

/// The colourants of the pages by `/Kids` of the tree root from `/Root`.
pub fn inks(file: &File) -> Vec<String> {
    let pages = match entry(file, file.root(), b"Pages") {
        Ok(Some(Object::Ref(pages))) => pages,
        _ => return vec![String::from("нет /Pages")],
    };
    let Ok(Some(Object::Array(kids))) = entry(file, pages, b"Kids") else {
        return vec![String::from("нет /Kids")];
    };
    kids.iter()
        .map(|kid| match kid {
            Object::Ref(leaf) => page_ink(file, *leaf),
            _ => String::from("не ссылка"),
        })
        .collect()
}
