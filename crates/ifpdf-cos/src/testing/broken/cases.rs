//! §1 (`cases` of the script), §5 (`review_cases`) and a stream without `endstream` with a readable
//! table (`trunc_table_cases`).
//!
//!
//!
use std::collections::BTreeMap;

use super::{
    C1, C2, CC, CK, Classic, ID, Obj, Offsets, Start, XsDefect, base, body, body_with,
    cut_after_last_obj, default_trailer, dup_bodies, dup_with, find, linearized_like, page,
    rebuild_cases, replace_obj, replace1, second, stream, table, xref_stream_defect,
    xref_stream_file, xref_stream_with,
};
use crate::testing::{zlib, zlib_unfinished};

//
pub type Case = (&'static str, Vec<u8>);

const HEAD: &[u8] = super::HEAD;
const FLATE: &[u8] = b" /Filter /FlateDecode";

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn trailer(size: u32, root: &str) -> Vec<u8> {
    cat(&[
        format!("<< /Size {size} /Root {root} ").as_bytes(),
        ID,
        b" >>",
    ])
}

fn at(offsets: &Offsets, num: u32) -> usize {
    offsets.get(&num).map_or(0, |entry| entry.0)
}

fn cut(data: &[u8], end: usize) -> Vec<u8> {
    data.get(..end).unwrap_or(data).to_vec()
}

fn rfind(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len())
        .rposition(|window| window == needle)
}

fn with(objs: &[Obj], extra: Vec<Obj>) -> Vec<Obj> {
    [objs.to_vec(), extra].concat()
}

fn obj(objs: &[Obj], index: usize) -> Obj {
    objs.get(index).cloned().unwrap_or_default()
}

fn plain(objs: Vec<Obj>) -> Vec<u8> {
    Classic::of(objs).build()
}

fn shifted(objs: Vec<Obj>) -> Vec<u8> {
    Classic {
        shift: 7,
        ..Classic::of(objs)
    }
    .build()
}

/// A stream without `endstream`: a dictionary with a correct `/Length`, `stream` and the data.
fn open_stream(data: &[u8]) -> Vec<u8> {
    cat(&[
        format!("<< /Length {} >>\nstream\n", data.len()).as_bytes(),
        data,
    ])
}

/// The number `value` as bytes.
fn num(value: usize) -> Vec<u8> {
    value.to_string().into_bytes()
}

/// zlib without compression (`zlib.compress(data, 0)`): one stored block and adler32.
fn stored(data: &[u8]) -> Vec<u8> {
    let len = u16::try_from(data.len()).unwrap_or(u16::MAX);
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    cat(&[
        &[0x78, 0x01, 0x01],
        &len.to_le_bytes(),
        &(!len).to_le_bytes(),
        data,
        &((b << 16) | a).to_be_bytes(),
    ])
}

/// An update (`incremental` of the script): object 6 → K, a new section with `/Prev`.
fn incremental(
    base: &[u8],
    prev: Option<usize>,
    with_prev: bool,
    update_fix: Option<usize>,
) -> Vec<u8> {
    let x0 = rfind(base, b"\nxref\n").map_or(0, |at| at + 1);
    let mut update = cat(&[b"6 0 obj\n", &stream(CK, b"", None), b"\nendobj\n"]);
    let xref = base.len() + update.len();
    let offset = update_fix.unwrap_or(base.len());
    update.extend_from_slice(
        format!("xref\n0 1\n0000000000 65535 f \n6 1\n{offset:010} 00000 n \n").as_bytes(),
    );
    let prev = if with_prev {
        format!(" /Prev {}", prev.unwrap_or(x0))
    } else {
        String::new()
    };
    update.extend_from_slice(&cat(&[
        b"trailer\n<< /Size 7 /Root 1 0 R ",
        ID,
        prev.as_bytes(),
        format!(" >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    ]));
    cat(&[base, &update])
}

/// A form whose `/BBox` holds `1e2` (the shape of `exp_bbox`) and a non-stream body 8 holding
/// `5e1`, both reachable from the catalog.
pub fn exp_bbox() -> Vec<u8> {
    let mut objs = base();
    if let Some(catalog) = objs.first_mut() {
        catalog.2 = b"<< /Type /Catalog /Pages 2 0 R /Form 7 0 R /Extra 8 0 R >>".to_vec();
    }
    objs.push((
        7,
        0,
        stream(
            CK,
            b" /Type /XObject /Subtype /Form /BBox [0 0 1e2 100]",
            None,
        ),
    ));
    objs.push((8, 0, b"<< /A 5e1 >>".to_vec()));
    plain(objs)
}

/// The content stream 5 of page 1 has its dictionary closed by one `>`; the table is correct.
///
pub fn body_gt() -> Vec<u8> {
    let mut objs = base();
    if let Some(content) = objs.iter_mut().find(|obj| obj.0 == 5) {
        content.2 = cat(&[
            format!("<< /Length {} >\nstream\n", C1.len()).as_bytes(),
            C1,
            b"\nendstream",
        ]);
    }
    plain(objs)
}

/// Page 1 (object 3) holds an unclosed string, bodies 4–6 follow; the table is correct.
///
pub fn body_unterm() -> Vec<u8> {
    let mut objs = base();
    if let Some(page) = objs.iter_mut().find(|obj| obj.0 == 3) {
        page.2 = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R /X (abc >>"
            .to_vec();
    }
    plain(objs)
}

/// The stream data under `filter`: zlib for `FlateDecode`, the bytes as they are otherwise.
fn under(filter: &str, data: &[u8]) -> Vec<u8> {
    if filter == "FlateDecode" {
        zlib(data)
    } else {
        data.to_vec()
    }
}

/// PDF 1.5, bodies 1–6 of the base direct, page 4 with `/Resources 9 0 R`; 9 is the only
/// compressed object of the `/ObjStm` 7 with `/Filter /{objstm}`; the xref stream 8 with `/Filter
/// /{xref}`. Data under a filter other than `FlateDecode` is not encoded.
pub fn objstm_filter(objstm: &str, xref: &str) -> Vec<u8> {
    structural(
        &[(9, b"<< /ProcSet [/PDF] >>")],
        &[],
        &|raw| (under(objstm, raw), format!(" /Filter /{objstm}")),
        &|table| (under(xref, table), format!(" /W [1 4 2] /Filter /{xref}")),
        b"",
    )
}

/// What encodes a structural stream of [`structural`]: the decoded bytes to the stream data and the
/// tail of its dictionary.
pub type Encode<'a> = &'a dyn Fn(&[u8]) -> (Vec<u8>, String);

/// The file of [`objstm_filter`] by parts. Bodies 1–6 of the base and `extra` are direct, page 4
/// has `/Resources 9 0 R`; `members` (number, value; the numbers above 8) are the compressed
/// objects of the `/ObjStm` 7, whose decoded bytes ([`objstm_raw`]) `objstm` encodes; the xref
/// stream 8 holds what `xref` makes of the table in rows of `/W [1 4 2]` (the dictionary tail names
/// `/W`). `gap` goes before the xref stream object, and `startxref` points at its start. A base
/// body whose number is among `members` is left out.
pub fn structural(
    members: &[(u32, &[u8])],
    extra: &[Obj],
    objstm: Encode<'_>,
    xref: Encode<'_>,
    gap: &[u8],
) -> Vec<u8> {
    let raw = objstm_raw(members);
    let first = raw
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let (packed, tail) = objstm(&raw);
    let container = stream(
        &packed,
        format!(" /Type /ObjStm /N {} /First {first}{tail}", members.len()).as_bytes(),
        None,
    );
    let mut objs = base();
    if let Some(page) = objs.iter_mut().find(|obj| obj.0 == 4) {
        page.2 = replace1(&page.2, b"/Resources << >>", b"/Resources 9 0 R");
    }
    // A base body whose number is a compressed object is not written.
    objs.retain(|obj| !members.iter().any(|(num, _)| *num == obj.0));
    objs.push((7, 0, container));
    objs.extend(extra.iter().cloned());
    let mut data = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (num, _, value) in &objs {
        offsets.insert(*num, data.len());
        data.extend_from_slice(&cat(&[
            format!("{num} 0 obj\n").as_bytes(),
            value,
            b"\nendobj\n",
        ]));
    }
    let start = data.len();
    let at = start + gap.len();
    let size = members
        .iter()
        .map(|(num, _)| *num)
        .chain(offsets.keys().copied())
        .fold(8, u32::max)
        + 1;
    let mut table = vec![0u8, 0, 0, 0, 0, 0xFF, 0xFF];
    for num in 1..size {
        let member = members.iter().position(|(member, _)| *member == num);
        let (kind, field2, field3) = match (num, member, offsets.get(&num)) {
            (8, _, _) => (1u8, at, 0u16),
            (_, Some(index), _) => (2, 7, u16::try_from(index).unwrap_or_default()),
            (_, None, Some(offset)) => (1, *offset, 0),
            (_, None, None) => (0, 0, 0),
        };
        table.push(kind);
        table.extend_from_slice(&u32::try_from(field2).unwrap_or_default().to_be_bytes());
        table.extend_from_slice(&field3.to_be_bytes());
    }
    let (packed, tail) = xref(&table);
    let section = stream(
        &packed,
        &cat(&[
            format!(" /Type /XRef /Size {size} /Root 1 0 R ").as_bytes(),
            ID,
            tail.as_bytes(),
        ]),
        None,
    );
    cat(&[
        &data,
        gap,
        b"8 0 obj\n",
        &section,
        format!("\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes(),
    ])
}

/// The decoded bytes of the `/ObjStm` of [`structural`]: the pairs 'number, offset' on one line,
/// then the values, each ended by a line feed except the last.
pub fn objstm_raw(members: &[(u32, &[u8])]) -> Vec<u8> {
    let mut heads = Vec::new();
    let mut payload = Vec::new();
    for (index, (num, value)) in members.iter().enumerate() {
        if index > 0 {
            payload.push(b'\n');
        }
        heads.push(format!("{num} {}", payload.len()));
        payload.extend_from_slice(value);
    }
    cat(&[heads.join(" ").as_bytes(), b"\n", &payload])
}

/// The Flate control of [`structural`]: both streams under `/FlateDecode` alone.
pub fn structural_flate(members: &[(u32, &[u8])], extra: &[Obj]) -> Vec<u8> {
    structural(members, extra, FLATE_OBJSTM, FLATE_XREF, b"")
}

/// The `/ObjStm` of [`structural`] under `/FlateDecode` alone.
pub const FLATE_OBJSTM: Encode<'static> = &|raw| (zlib(raw), String::from(" /Filter /FlateDecode"));
/// The xref stream of [`structural`] under `/FlateDecode` alone, rows of `/W [1 4 2]`.
pub const FLATE_XREF: Encode<'static> = &|table| {
    (
        zlib(table),
        String::from(" /W [1 4 2] /Filter /FlateDecode"),
    )
};

/// [`structural`] whose `/ObjStm` 7 under `/FlateDecode` holds deflate data that breaks after the
/// first `keep` decoded bytes of [`objstm_raw`]: with `error` a block of the reserved type follows
/// them (RFC 1951 §3.2.3: BTYPE 11), so the inflater reports an error; without it the data ends
/// there with no final block and no checksum.
pub fn objstm_broken(members: &[(u32, &[u8])], keep: usize, error: bool) -> Vec<u8> {
    structural(
        members,
        &[],
        &|raw| {
            let mut data = zlib_unfinished(raw.get(..keep).unwrap_or(raw));
            if error {
                data.extend_from_slice(&[0x07, 0xFF, 0xFF, 0xFF, 0xFF]);
            }
            (data, String::from(" /Filter /FlateDecode"))
        },
        FLATE_XREF,
        b"",
    )
}

/// The members of `os_brk_mid`: 9 is the `/Resources` of page 4.
pub const BROKEN_MEMBERS: [(u32, &[u8]); 4] = [
    (9, b"<< /ProcSet [/PDF] >>"),
    (10, b"90"),
    (11, b"/Lost"),
    (12, b"<< /A 1 /B [2 3] >>"),
];

/// `os_brk_mid`: the data of the `/ObjStm` breaks with an inflater error after the compressed
/// object 10 and the line feed that follows it; 11 and 12 are beyond the break.
pub fn os_brk_mid() -> Vec<u8> {
    objstm_broken(&BROKEN_MEMBERS, objstm_upto(&BROKEN_MEMBERS, 1) + 1, true)
}

/// The length of [`objstm_raw`] up to the end of the value of the member at `index`.
pub fn objstm_upto(members: &[(u32, &[u8])], index: usize) -> usize {
    let rest = members.iter().skip(index + 1);
    objstm_raw(members).len() - rest.map(|(_, value)| value.len() + 1).sum::<usize>()
}

/// PNG rows of `columns` bytes with the tag 2 (Up, RFC 2083 §6.5): each byte less the byte above.
/// `data` is a whole number of rows.
pub fn png_up(data: &[u8], columns: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut above = vec![0u8; columns];
    for row in data.chunks(columns.max(1)) {
        out.push(2);
        out.extend(
            row.iter()
                .zip(&above)
                .map(|(byte, up)| byte.wrapping_sub(*up)),
        );
        above = row.to_vec();
    }
    out
}

/// TIFF predictor 2 rows of `columns` one-byte samples (`/Colors 1`, `/BitsPerComponent 8`): each
/// byte less the byte to its left.
pub fn tiff2(data: &[u8], columns: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for row in data.chunks(columns.max(1)) {
        let mut left = 0u8;
        for byte in row {
            out.push(byte.wrapping_sub(left));
            left = *byte;
        }
    }
    out
}

/// 50 000 and 200 000 objects without xref and trailer (`big_noxref` of the script).
pub fn big_noxref(n: usize) -> Vec<u8> {
    let mut objs = base();
    objs.extend((0..n).map(|i| {
        (
            u32::try_from(7 + i).unwrap_or(u32::MAX),
            0,
            format!("<< /K {i} /V (filler) >>").into_bytes(),
        )
    }));
    cat(&[&body(&objs).0, b"%%EOF\n"])
}

/// `n` bodies `6 0 obj` in a row without xref (`many_dup` of the script).
pub fn many_dup(n: usize) -> Vec<u8> {
    let filler = cat(&[b"6 0 obj\n", &stream(C2, b"", None), b"\nendobj\n"]);
    cat(&[&body(&base()).0, &filler.repeat(n), b"%%EOF\n"])
}

/// A rebuild case ported earlier (`rebuild_cases`).
fn rebuilt(name: &str) -> Vec<u8> {
    rebuild_cases()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, bytes)| bytes)
        .unwrap_or_default()
}

/// §1 without the cases `rebuild_cases` and without the bulky ones (`big_noxref`, `many_dup`).
#[allow(clippy::too_many_lines)]
pub fn section1() -> Vec<Case> {
    let objs = base();
    let default = Classic::default;
    let ok = default().build();
    let o = body(&objs).1;
    let junk = cat(&[&b"JUNKJUNKJUNK".repeat(8), b"JUNK\n"]);
    let pages = |kids: &str, count: u32| {
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes()
    };
    let five = |value: Vec<u8>| plain(replace_obj(&objs, 5, value));
    let with_trailer = |trailer: Vec<u8>, shift: usize| {
        Classic {
            trailer: Some(trailer),
            shift,
            ..default()
        }
        .build()
    };
    let no_root = cat(&[b"<< /Size 7 ", ID, b" >>"]);
    let cat_notype = replace_obj(&objs, 1, b"<< /Pages 2 0 R >>".to_vec());
    let no_catalog_pages = replace_obj(&objs, 1, b"<< /Type /Catalog >>".to_vec());
    let last5 = vec![
        obj(&objs, 0),
        obj(&objs, 1),
        obj(&objs, 2),
        obj(&objs, 3),
        obj(&objs, 5),
        (5, 0, open_stream(C1)),
    ];
    let mut badsum = zlib(C1);
    if let Some(last) = badsum.last_mut() {
        *last ^= 0xFF;
    }
    let trunc = stored(C1);
    let trunc = cut(&trunc, trunc.len() / 2 + 6);
    let in_data = cat(&[C1.split_at(27).0, b"% endstream\n", C1.split_at(27).1]);
    vec![
        ("ok", ok.clone()),
        (
            "head_junk_rel",
            Classic {
                prefix: junk.clone(),
                ..default()
            }
            .build(),
        ),
        (
            "head_junk_rel_20",
            Classic {
                head: b"%PDF-2.0\n%\xe2\xe3\xcf\xd3\n".to_vec(),
                prefix: junk.clone(),
                ..default()
            }
            .build(),
        ),
        (
            "head_junk_abs",
            Classic {
                prefix: junk,
                rel: false,
                ..default()
            }
            .build(),
        ),
        (
            "head_junk_2k_abs",
            Classic {
                prefix: cat(&[&b"J".repeat(1999), b"\n"]),
                rel: false,
                ..default()
            }
            .build(),
        ),
        (
            "head_missing",
            Classic {
                head: Vec::new(),
                ..default()
            }
            .build(),
        ),
        (
            "startxref_mid",
            Classic {
                startxref: Start::At(at(&o, 5) + 20),
                ..default()
            }
            .build(),
        ),
        (
            "startxref_beyond",
            Classic {
                startxref: Start::At(1_000_000),
                ..default()
            }
            .build(),
        ),
        ("cut_mid_obj6", cut(&ok, at(&o, 6) + 40)),
        ("cut_mid_obj4", cut(&ok, at(&o, 4) + 30)),
        ("cut_mid_obj3", cut(&ok, at(&o, 3) + 30)),
        (
            "concat_two",
            cat(&[
                &ok,
                &plain(vec![
                    (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
                    (2, 0, pages("3 0 R", 1)),
                    (3, 0, page(4)),
                    (4, 0, stream(CK, b"", None)),
                ]),
            ]),
        ),
        ("eof_twice_junk", cat(&[&ok, b"garbage garbage\n%%EOF\n"])),
        (
            "xref_one_bad",
            Classic {
                fix: Some(|f| vec![(6, (at(f, 5) + 30, 0))]),
                ..default()
            }
            .build(),
        ),
        (
            "xref_swap",
            Classic {
                fix: Some(|f| vec![(5, (at(f, 6), 0)), (6, (at(f, 5), 0))]),
                ..default()
            }
            .build(),
        ),
        (
            "xref_entry19",
            Classic {
                entry_eol: b"\n",
                ..default()
            }
            .build(),
        ),
        (
            "xref_count_more",
            Classic {
                count: Some(9),
                ..default()
            }
            .build(),
        ),
        (
            "xref_obj0_n",
            Classic {
                obj0: b"0000000000 65535 n",
                ..default()
            }
            .build(),
        ),
        (
            "xref_zero_off",
            Classic {
                fix: Some(|_| vec![(6, (0, 0))]),
                ..default()
            }
            .build(),
        ),
        ("size_small", with_trailer(trailer(5, "1 0 R"), 0)),
        ("size_large", with_trailer(trailer(100, "1 0 R"), 0)),
        ("no_trailer_dict", with_trailer(Vec::new(), 0)),
        ("trailer_no_root", with_trailer(no_root, 0)),
        ("inc_ok", incremental(&ok, None, true, None)),
        (
            "inc_prev_bad",
            incremental(&ok, Some(at(&o, 5) + 20), true, None),
        ),
        ("inc_prev_missing", incremental(&ok, None, false, None)),
        (
            "inc_upd_bad",
            incremental(&ok, None, true, Some(at(&o, 5) + 20)),
        ),
        (
            "inc_base_shift",
            incremental(&shifted(objs.clone()), None, true, None),
        ),
        ("dup_ok_xref", dup_bodies(false)),
        ("len_short", five(stream(C1, b"", Some(b"27")))),
        ("len_long", five(stream(C1, b"", Some(&num(C1.len() + 30))))),
        ("len_beyond_eof", five(stream(C1, b"", Some(b"1000000")))),
        (
            "len_missing",
            five(cat(&[b"<< >>\nstream\n", C1, b"\nendstream"])),
        ),
        ("len_ref_missing", five(stream(C1, b"", Some(b"99 0 R")))),
        (
            "len_ref_ok",
            plain(vec![
                obj(&objs, 0),
                obj(&objs, 1),
                obj(&objs, 2),
                obj(&objs, 3),
                (5, 0, stream(C1, b"", Some(b"7 0 R"))),
                obj(&objs, 5),
                (7, 0, num(C1.len())),
            ]),
        ),
        ("no_endstream", five(open_stream(C1))),
        (
            "no_endstream_endobj",
            replace1(&five(open_stream(C1)), b"\nendobj\n6 0 obj", b"\n6 0 obj"),
        ),
        (
            "no_endobj_dict",
            replace1(
                &ok,
                &cat(&[&page(6), b"\nendobj\n"]),
                &cat(&[&page(6), b"\n"]),
            ),
        ),
        (
            "stream_cr",
            five(cat(&[
                format!("<< /Length {} >>\nstream\r", C1.len()).as_bytes(),
                C1,
                b"\nendstream",
            ])),
        ),
        ("flate_badsum", five(stream(&badsum, FLATE, None))),
        ("flate_trunc", five(stream(&trunc, FLATE, None))),
        ("obj_glued", replace1(&ok, b"5 0 obj", b"5 0obj")),
        ("gen_mismatch", replace1(&ok, b"6 0 obj", b"6 1 obj")),
        (
            "ref_missing_contents",
            plain(replace_obj(&objs, 4, page(99))),
        ),
        (
            "ref_body_noentry",
            replace1(
                &Classic {
                    drop: vec![7],
                    count: Some(7),
                    trailer: Some(trailer(7, "1 0 R")),
                    ..Classic::of(with(
                        &replace_obj(&objs, 4, page(7)),
                        vec![(7, 0, stream(CK, b"", None))],
                    ))
                }
                .build(),
                b"0000000000 00001 f \ntrailer",
                b"trailer",
            ),
        ),
        (
            "unterm_string",
            plain(replace_obj(
                &objs,
                4,
                replace1(&page(6), b"/Resources", b"/X (abc /Resources"),
            )),
        ),
        ("xs_ok", xref_stream_file()),
        ("xs_bad_flate", xref_stream_with("", true, None)),
        ("xs_startxref_bad", xref_stream_with("", false, Some(30))),
        ("objstm_bad_n", xref_stream_with("bad_n", false, None)),
        (
            "objstm_bad_first",
            xref_stream_with("bad_first", false, None),
        ),
        (
            "objstm_bad_flate",
            xref_stream_with("bad_flate", false, None),
        ),
        (
            "objstm_bad_offset",
            xref_stream_with("bad_offset", false, None),
        ),
        (
            "kids_cycle",
            plain(replace_obj(&objs, 2, pages("3 0 R 2 0 R 4 0 R", 2))),
        ),
        (
            "count_more",
            plain(replace_obj(&objs, 2, pages("3 0 R 4 0 R", 3))),
        ),
        (
            "count_less",
            plain(replace_obj(&objs, 2, pages("3 0 R 4 0 R", 1))),
        ),
        (
            "page_no_type",
            plain(replace_obj(
                &objs,
                4,
                replace1(&page(6), b"/Type /Page ", b""),
            )),
        ),
        (
            "kids_missing_ref",
            plain(replace_obj(&objs, 2, pages("3 0 R 99 0 R 4 0 R", 2))),
        ),
        (
            "parent_wrong",
            plain(replace_obj(
                &objs,
                4,
                replace1(&page(6), b"/Parent 2 0 R", b"/Parent 1 0 R"),
            )),
        ),
        ("catalog_no_pages", plain(no_catalog_pages.clone())),
        ("catalog_no_pages_shift", shifted(no_catalog_pages)),
        (
            "cut_cat_notype",
            cut_after_last_obj(&plain(cat_notype.clone())),
        ),
        (
            "root_page_cat_notype",
            Classic {
                trailer: Some(trailer(7, "3 0 R")),
                ..Classic::of(cat_notype)
            }
            .build(),
        ),
        (
            "no_endstream_endobj_last",
            replace1(
                &plain(last5),
                &cat(&[C1, b"\nendobj\n"]),
                &cat(&[C1, b"\n"]),
            ),
        ),
        (
            "len_short_noeol",
            five(cat(&[b"<< /Length 27 >>\nstream\n", C1, b"endstream"])),
        ),
        ("endstream_in_data", five(stream(&in_data, b"", None))),
        (
            "endstream_in_data_badlen",
            five(stream(&in_data, b"", Some(b"10"))),
        ),
    ]
}

/// A layout with two trailers (`two_trailer_layout` of the script): the first is `/Root 1`, the
/// last is `<< /Size 12 >>`; `extra` is a second catalog 8 in direct bodies.
fn two_trailer_layout(extra: &[Obj], shift: usize, lin: bool) -> Vec<u8> {
    let mut pre = HEAD.to_vec();
    let o7 = pre.len();
    let v7: &[u8] = if lin {
        b"<< /Linearized 1 /L 0 /H [0 0] /O 3 /E 0 /N 2 /T 0 >>"
    } else {
        b"<< /Producer (x) >>"
    };
    pre.extend_from_slice(&cat(&[b"7 0 obj\n", v7, b"\nendobj\n"]));
    let fx = pre.len();
    let first_page = |main: usize| {
        cat(&[
            format!(
                "xref\n7 1\n{:010} 00000 n \ntrailer\n<< /Size 12 /Root 1 0 R ",
                o7 + shift
            )
            .as_bytes(),
            ID,
            format!(" /Prev {:010} >>\n", main + shift).as_bytes(),
        ])
    };
    let body_start = fx + first_page(0).len();
    let mut data = Vec::new();
    let mut offsets = BTreeMap::new();
    for (num, r#gen, value) in with(&base(), extra.to_vec()) {
        offsets.insert(num, body_start + data.len());
        data.extend_from_slice(format!("{num} {gen} obj\n").as_bytes());
        data.extend_from_slice(&value);
        data.extend_from_slice(b"\nendobj\n");
    }
    let main = body_start + data.len();
    let rows = |range: std::ops::Range<u32>| {
        range
            .map(|num| {
                format!(
                    "{:010} 00000 n \n",
                    offsets.get(&num).copied().unwrap_or_default() + shift
                )
            })
            .collect::<String>()
    };
    let mut table = format!("xref\n0 7\n0000000000 65535 f \n{}", rows(1..7));
    if !extra.is_empty() {
        table.push_str(&format!("8 4\n{}", rows(8..12)));
    }
    cat(&[
        &pre,
        &first_page(main),
        &data,
        table.as_bytes(),
        format!(
            "trailer\n<< /Size 12 >>\nstartxref\n{}\n%%EOF\n",
            fx + shift
        )
        .as_bytes(),
    ])
}

/// `lin_section_first` of the script: at the start an empty section `0 1` with the trailer `/Root 1
/// … /Prev`, at the end the main table (`+shift`) and a trailer with `/Root` or without.
fn lin_section_first(shift: usize, last_has_root: bool) -> Vec<u8> {
    let mut data = cat(&[
        HEAD,
        b"xref\n0 1\n0000000000 65535 f \ntrailer\n<< /Size 7 /Root 1 0 R ",
        ID,
        b" /Prev 99999 >>\n",
    ]);
    let mut offsets = Offsets::new();
    for (num, r#gen, value) in base() {
        offsets.insert(num, (data.len() + shift, r#gen));
        data.extend_from_slice(format!("{num} {gen} obj\n").as_bytes());
        data.extend_from_slice(&value);
        data.extend_from_slice(b"\nendobj\n");
    }
    let xref = data.len();
    data.extend_from_slice(&table(&offsets, 7));
    let trailer: &[u8] = if last_has_root {
        b"<< /Size 7 /Root 1 0 R >>"
    } else {
        b"<< /Size 7 >>"
    };
    let startxref = if shift == 0 { xref } else { xref + 3 };
    cat(&[
        &data,
        b"trailer\n",
        trailer,
        format!("\nstartxref\n{startxref}\n%%EOF\n").as_bytes(),
    ])
}

/// §5 without the cases `rebuild_cases`.
#[allow(clippy::too_many_lines)]
pub fn section5() -> Vec<Case> {
    let objs = base();
    let second = second();
    let tail3 = second.get(1..).unwrap_or_default().to_vec();
    let plus = |extra: Vec<Obj>| with(&objs, extra);
    let seven = |value: Vec<u8>| plus(vec![(7, 0, value)]);
    let inner = cat(&[b"6 0 obj\n", &stream(CK, b"", None), b"\nendobj\n"]);
    let inner2 = cat(&[b"6 0 obj\n<< /Length 27 >>\nstream\n", CK, b"\n"]);
    let emb2 = cat(&[b"%% embedded\n", &inner2]);
    let emb_da = seven(stream(&inner, b" /Type /EmbeddedFile", None));
    let fake4 = cat(&[b"4 0 obj\n", &page(5), b"\nendobj\n"]);
    let plain7 = shifted(seven(b"<< /S 1 >>".to_vec()));
    let fake4_line = fake4
        .iter()
        .map(|byte| if *byte == b'\n' { b' ' } else { *byte })
        .collect::<Vec<u8>>();
    let cat8: &[u8] = b"8 0 obj\n<< /Type /Catalog /Pages 9 0 R >>\nendobj\n";
    let data_after_es = cat(&[b"xx\nendstream\n", cat8]);
    let fake6 = cat(&[
        b"\x00\x01endstream\n6 0 obj\n",
        &stream(CK, b"", None),
        b"\nendobj\n\x02\x03",
    ]);
    // Catalog 8 after stream 7 with the data `data` and `/Length` (or a correct one), truncated.
    let after7 = |data: &[u8], length: Option<&[u8]>| {
        cut_after_last_obj(&plain(with(
            &seven(stream(data, b"", length)),
            tail3.clone(),
        )))
    };
    let trailer_in_stream = |root: u32| {
        cut_after_last_obj(&plain(with(
            &plus(second.clone()),
            vec![(
                7,
                0,
                stream(
                    format!("trailer\n<< /Size 12 /Root {root} 0 R >>\n").as_bytes(),
                    b"",
                    None,
                ),
            )],
        )))
    };
    let good = linearized_like(0);
    let mut three_trailers = Classic {
        shift: 7,
        trailer: Some(trailer(12, "1 0 R")),
        ..Classic::of(plus(second.clone()))
    }
    .build();
    three_trailers.extend_from_slice(
        b"trailer\n<< /Size 12 /Root 8 0 R >>\nstartxref\n999999\n%%EOF\n\
          trailer\n<< /Size 12 >>\nstartxref\n999999\n%%EOF\n",
    );
    let ok6 = plain(replace_obj(&objs, 6, stream(C1, b"", None)));
    let data_start = |file: &[u8]| {
        find(file, b"6 0 obj", 0)
            .and_then(|at| find(file, b"stream\n", at))
            .map_or(0, |at| at + 7)
    };
    let packed = zlib(&C1.repeat(20));
    let ok7 = plain(replace_obj(&objs, 6, stream(&packed, FLATE, None)));
    let len_ref_wrong = vec![
        obj(&objs, 0),
        obj(&objs, 1),
        obj(&objs, 2),
        obj(&objs, 3),
        (5, 0, stream(C1, b"", Some(b"7 0 R"))),
        obj(&objs, 5),
        (7, 0, b"27".to_vec()),
    ];
    let no_endobj = |num: u32| {
        Classic {
            endobjs: BTreeMap::from([(num, b"\n".to_vec())]),
            ..Classic::default()
        }
        .build()
    };
    let gen1 = Classic {
        fix: Some(|f| vec![(6, (at(f, 6), 1))]),
        ..Classic::default()
    }
    .build();
    let (mut nobody, mut zero_offsets) = body(&replace_obj(&objs, 4, page(7)));
    zero_offsets.insert(7, (0, 0));
    let zero_xref = nobody.len();
    nobody.extend_from_slice(&cat(&[
        &table(&zero_offsets, 8),
        b"trailer\n",
        &default_trailer(8),
        format!("\nstartxref\n{zero_xref}\n%%EOF\n").as_bytes(),
    ]));
    let line = cat(&[&b"JUNK ".repeat(15), b"\n"]).repeat(20);
    let head_win = |n: usize| {
        Classic {
            prefix: cat(&[&cut(&line, n - 1), b"\n"]),
            rel: false,
            ..Classic::default()
        }
        .build()
    };
    vec![
        (
            "emb_ok",
            plain(seven(stream(&cat(&[b"%% embedded\n", &inner]), b"", None))),
        ),
        ("emb2_shift", shifted(seven(stream(&emb2, b"", None)))),
        ("emb_hdr_cut", cut_after_last_obj(&plain(emb_da.clone()))),
        ("emb_hdr_shift", shifted(emb_da)),
        ("emb_trailer_cut", trailer_in_stream(8)),
        ("len_ok_noshift", plain(seven(stream(&emb2, b"", None)))),
        ("len5_shift", shifted(seven(stream(&emb2, b"", Some(b"5"))))),
        (
            "nolen_shift",
            shifted(seven(cat(&[b"<< >>\nstream\n", &emb2, b"\nendstream"]))),
        ),
        (
            "instr_shift",
            shifted(seven(cat(&[b"<< /S (\n", &inner, b") >>"]))),
        ),
        (
            "str4_shift",
            shifted(seven(cat(&[b"<< /S (x\n", &fake4, b") >>"]))),
        ),
        (
            "cmt4_shift",
            replace1(
                &plain7,
                b"7 0 obj\n",
                &cat(&[b"% ", &fake4_line, b"\n7 0 obj\n"]),
            ),
        ),
        (
            "dup4_shift",
            replace1(&plain7, b"7 0 obj\n", &cat(&[&fake4, b"7 0 obj\n"])),
        ),
        (
            "inline_shift",
            replace1(
                &shifted(objs.clone()),
                b"endobj\n6 0 obj",
                b"endobj 6 0 obj",
            ),
        ),
        (
            "closed_then_dup6_shift",
            shifted(plus(vec![
                (7, 0, b"<< /S (abc) >>".to_vec()),
                (6, 0, stream(CK, b"", None)),
            ])),
        ),
        ("Tc_trailer_in_stream_cut", trailer_in_stream(1)),
        (
            "Td_catalog_in_stream_cut",
            cut_after_last_obj(&plain(with(&seven(stream(cat8, b"", None)), tail3.clone()))),
        ),
        (
            "Td_ctrl_catalog_direct_cut",
            cut_after_last_obj(&plain(plus(second.clone()))),
        ),
        (
            "Te_cat_after_inner_endstream_goodlen",
            after7(&data_after_es, None),
        ),
        (
            "Tf_cat_after_inner_endstream_badlen",
            after7(&data_after_es, Some(b"2")),
        ),
        (
            "Tg_obj6_after_inner_endstream_goodlen_shift",
            shifted(seven(stream(
                &fake6,
                format!(
                    " /Type /XObject /Subtype /Image /Width 1 /Height {} /BitsPerComponent 8 \
                     /ColorSpace /DeviceGray",
                    fake6.len()
                )
                .as_bytes(),
                None,
            ))),
        ),
        (
            "V1_endobj_in_data_goodlen",
            after7(&cat(&[b"xx\nendobj\n", cat8]), None),
        ),
        (
            "V2_es_eo_in_data_goodlen",
            after7(&cat(&[b"xx\nendstream\nendobj\n", cat8]), None),
        ),
        (
            "V3_es_eo_in_data_len2",
            after7(&cat(&[b"xx\nendstream\nendobj\n", cat8]), Some(b"2")),
        ),
        (
            "V4_ctrl_direct_after_stream",
            cut_after_last_obj(&plain(with(
                &plus(vec![
                    (7, 0, stream(b"xx", b"", None)),
                    (8, 0, b"<< /Type /Catalog /Pages 9 0 R >>".to_vec()),
                ]),
                tail3.clone(),
            ))),
        ),
        ("lin_ok", good.clone()),
        (
            "lin_badstartxref",
            cat(&[
                &cut(&good, rfind(&good, b"startxref\n").unwrap_or(good.len())),
                b"startxref\n999999\n%%EOF\n",
            ]),
        ),
        ("lin_last_noroot_shift", lin_section_first(7, false)),
        ("lin_last_root_shift", lin_section_first(7, true)),
        (
            "Ta_lin_shift_extra_cat",
            two_trailer_layout(&second, 7, true),
        ),
        (
            "Tb_plain_shift_lastnoroot",
            two_trailer_layout(&[], 7, false),
        ),
        (
            "Tb2_plain_shift_lastnoroot_extra_cat",
            two_trailer_layout(&second, 7, false),
        ),
        ("Tb_ctrl_noshift", two_trailer_layout(&second, 0, false)),
        ("Ti_three_trailers_last_noroot", three_trailers),
        (
            "three_last_noroot",
            cat(&[
                &rebuilt("two_trailers_shift"),
                b"trailer\n<< /Size 11 >>\nstartxref\n999999\n%%EOF\n",
            ]),
        ),
        (
            "cut_eof_after_first_piece",
            cut(&ok6, data_start(&ok6) + 27),
        ),
        (
            "cut_eof_flate_mid",
            cut(&ok7, data_start(&ok7) + packed.len() * 6 / 10),
        ),
        (
            "noend_then_catalog_cut",
            body_with(
                &[
                    obj(&objs, 1),
                    obj(&objs, 2),
                    obj(&objs, 3),
                    obj(&objs, 5),
                    (5, 0, cat(&[&open_stream(C1), b"\n"])),
                    obj(&objs, 0),
                ],
                HEAD,
                0,
                &BTreeMap::from([(5, Vec::new())]),
            )
            .0,
        ),
        ("len_ref_wrong", plain(len_ref_wrong)),
        ("dup_ok_xref_lenbad", dup_with(None, true)),
        ("no_endobj_stream", no_endobj(5)),
        ("no_endobj_dict_ok", no_endobj(4)),
        ("gen_entry1_body0", gen1.clone()),
        ("gen_entry1_body1", replace1(&gen1, b"6 0 obj", b"6 1 obj")),
        ("dupok_zero5", dup_with(Some(5), false)),
        ("dupok_zero3", dup_with(Some(3), false)),
        ("xref_zero_nobody", nobody),
        (
            "xref_zero_unref",
            Classic {
                fix: Some(|_| vec![(7, (0, 0))]),
                ..Classic::of(seven(b"<< /X 1 >>".to_vec()))
            }
            .build(),
        ),
        ("head_win_1018", head_win(1018)),
        ("head_win_1019", head_win(1019)),
        ("head_win_1024", head_win(1024)),
        ("head_win_1025", head_win(1025)),
        (
            "head_tok_1025",
            Classic {
                prefix: cat(&[&b"J".repeat(1024), b"\n"]),
                rel: false,
                ..Classic::default()
            }
            .build(),
        ),
    ]
}

/// The command K 10 × 10 in the gap after body 5 (`GAPK` of the script).
pub const GAPK: &[u8] = b"0 0 0 1 k 0 0 10 10 re f\n";

/// A stream without `endstream` with a readable table (`trunc_table_cases` of the script): the
/// position (`mid` — stream 6 after body 5, `last` — it is the last before xref, `midns` — only
/// dictionaries after it), `/Length` (none, `10`, correct) and whether there is `endobj`; in the
/// gap — `GAPK`.
pub fn trunc_table() -> Vec<Case> {
    const NAMES: [&str; 18] = [
        "tt_mid_endobj_nolen",
        "tt_mid_noendobj_nolen",
        "tt_mid_endobj_badlen",
        "tt_mid_noendobj_badlen",
        "tt_mid_endobj_lenok",
        "tt_mid_noendobj_lenok",
        "tt_last_endobj_nolen",
        "tt_last_noendobj_nolen",
        "tt_last_endobj_badlen",
        "tt_last_noendobj_badlen",
        "tt_last_endobj_lenok",
        "tt_last_noendobj_lenok",
        "tt_midns_endobj_nolen",
        "tt_midns_noendobj_nolen",
        "tt_midns_endobj_badlen",
        "tt_midns_noendobj_badlen",
        "tt_midns_endobj_lenok",
        "tt_midns_noendobj_lenok",
    ];
    let objs = base();
    let mut out = Vec::new();
    let mut names = NAMES.into_iter();
    for order in [[1, 2, 3, 4, 5, 6], [1, 2, 3, 4, 6, 5], [1, 6, 5, 2, 3, 4]] {
        for length in [None, Some(b"10".to_vec()), Some(num(C1.len()))] {
            for endobj in [true, false] {
                let dict = length.as_ref().map_or_else(
                    || b"<< >>".to_vec(),
                    |length| cat(&[b"<< /Length ", length, b" >>"]),
                );
                let value = cat(&[&dict, b"\nstream\n", C1]);
                let tail = cat(&[if endobj { b"\nendobj\n" } else { b"\n" }, GAPK]);
                let ordered = order
                    .iter()
                    .filter_map(|num| objs.iter().find(|(n, ..)| n == num).cloned())
                    .map(|(n, r#gen, old)| (n, r#gen, if n == 5 { value.clone() } else { old }))
                    .collect();
                let file = Classic {
                    endobjs: BTreeMap::from([(5, tail)]),
                    ..Classic::of(ordered)
                }
                .build();
                if let Some(name) = names.next() {
                    out.push((name, file));
                }
            }
        }
    }
    out
}

/// All cases by name: `rebuild_cases`, §1, §5 and `tt_*`; without the bulky ones.
pub fn all() -> Vec<Case> {
    [rebuild_cases(), section1(), section5(), trunc_table()].concat()
}

/// An xref stream whose `/Index` lists a number above its `/Size` (ISO 32000-2 Table 15, Table
/// 17); the data of the xref stream and of the object stream with a wrong adler32.
///
pub fn size_adler32() -> Vec<Case> {
    vec![
        (
            "xs_size_beyond",
            xref_stream_defect(XsDefect::ContentAboveSize),
        ),
        ("xs_flate_badsum", xref_stream_defect(XsDefect::XrefBadSum)),
        (
            "objstm_flate_badsum",
            xref_stream_defect(XsDefect::ObjStmBadSum),
        ),
    ]
}

/// Appending: the live body `num` — `value` with `endobj`, a section with `/Prev` to `base`.
fn update(base: &[u8], num: u32, value: &[u8]) -> Vec<u8> {
    let x0 = rfind(base, b"\nxref\n").map_or(0, |at| at + 1);
    let mut update = cat(&[format!("{num} 0 obj\n").as_bytes(), value, b"\nendobj\n"]);
    let xref = base.len() + update.len();
    update.extend_from_slice(
        format!(
            "xref\n0 1\n0000000000 65535 f \n{num} 1\n{:010} 00000 n \n",
            base.len()
        )
        .as_bytes(),
    );
    update.extend_from_slice(&cat(&[
        b"trailer\n<< /Size 7 /Root 1 0 R ",
        ID,
        format!(" /Prev {x0} >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    ]));
    cat(&[base, &update])
}

/// The write cases of P2; they are not part of [`all`].
///
pub fn save_p2() -> Vec<Case> {
    let objs = base();
    let catalog = |objs: &[Obj], extra: &str| {
        replace_obj(
            objs,
            1,
            format!("<< /Type /Catalog /Pages 2 0 R {extra} >>").into_bytes(),
        )
    };
    let gen6 = |objs: Vec<Obj>| replace1(&plain(objs), b"6 0 obj", b"6 1 obj");
    let zero = |num: u32, objs: Vec<Obj>| {
        let fix: super::Fix = match num {
            6 => |_| vec![(6, (0, 0))],
            _ => |_| vec![(7, (0, 0))],
        };
        Classic {
            fix: Some(fix),
            ..Classic::of(objs)
        }
        .build()
    };
    let x7 = with(&objs, vec![(7, 0, b"<< /X 1 >>".to_vec())]);
    let no_endobj = |num: u32, objs: Vec<Obj>| {
        Classic {
            endobjs: BTreeMap::from([(num, b"\n".to_vec())]),
            ..Classic::of(objs)
        }
        .build()
    };
    // The linearization dictionary as the first body.
    let lin = || {
        let dict = b"<< /Linearized 1 /L 0 /H [0 0] /O 3 /E 0 /N 2 /T 0 >>".to_vec();
        [vec![(7, 0, dict)], objs.clone()].concat()
    };
    vec![
        // A dead 5 without `endobj`, a live 5 of the append — clean.
        (
            "dead5_noendobj",
            update(&no_endobj(5, objs.clone()), 5, &stream(C1, b"", None)),
        ),
        ("lin_endobj", plain(lin())),
        ("lin_noendobj", no_endobj(7, lin())),
        ("gen_refs_both", gen6(catalog(&objs, "/S161 6 1 R"))),
        (
            "gen_unref",
            replace1(
                &plain(with(&objs, vec![(9, 0, b"<< /U 1 >>".to_vec())])),
                b"9 0 obj",
                b"9 1 obj",
            ),
        ),
        (
            "zero_lenbad",
            zero(6, replace_obj(&objs, 6, stream(C2, b"", Some(b"5")))),
        ),
        ("zero_dup6", super::dup_with_zero(6)),
        ("zero_dict_compact", zero(7, catalog(&x7, "/S161 7 0 R"))),
        (
            "zero_lenref",
            zero(
                6,
                with(
                    &replace_obj(&objs, 6, stream(C2, b"", Some(b"9 0 R"))),
                    vec![(9, 0, C2.len().to_string().into_bytes())],
                ),
            ),
        ),
        (
            "stream_cr_tight",
            plain(replace_obj(
                &objs,
                5,
                cat(&[
                    format!("<</Length {}/S161 1>>\nstream\r", C1.len()).as_bytes(),
                    C1,
                    b"\nendstream",
                ]),
            )),
        ),
        (
            "gen_refs_dead",
            gen6(with(&objs, vec![(9, 0, b"<< /D 6 1 R >>".to_vec())])),
        ),
        (
            "unterm_ref7",
            super::classic(
                &with(
                    &catalog(&objs, "/S161 7 0 R"),
                    vec![
                        (7, 0, b"<< /S (abc >>".to_vec()),
                        (6, 0, stream(CK, b"", None)),
                    ],
                ),
                7,
                None,
                true,
            ),
        ),
    ]
}

/// The page of the third catalog — cyan 80 × 80 (for comparing inks).
pub const THIRD: &[u8] = CC;
