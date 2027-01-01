//!
//!
//!
//! Relation 1: the violated rules of all landings P3a-1a…P3b equal the case targets (rules with
//! status `Checked` are compared; ids outside `DONE` are skipped). Relation 2: the same as veraPDF
//! 1.30.4 (`PDFE_VERAPDF`), except T-lines; "not checked" is not compared.
//!
//!
mod common;

use std::collections::BTreeSet;

use common::content::{catalogued, form, page, part_number, report, stream, tail_of};
use common::fonts::{CIDCFF, NOCMAP, SANS, SANS10, SANS30, T1, T1C, cmaps, gid, pfb, table, width};
use common::verapdf::verapdf_utc;
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Cause, Level, Part, Report, Status};
use ifpdf_pdfa::{A1B, A2B, A3B, RULES};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

struct Case {
    name: &'static str,
    file: Vec<u8>,
    /// Tails of the violated rules of parts 1, 2, 3.
    targets: [Vec<&'static str>; 3],
}

/// Targets: part 1 and parts 2/3.
fn t(one: &[&'static str], two: &[&'static str]) -> [Vec<&'static str>; 3] {
    [one.to_vec(), two.to_vec(), two.to_vec()]
}

fn case(name: &'static str, file: Vec<u8>, targets: [Vec<&'static str>; 3]) -> Case {
    Case {
        name,
        file,
        targets,
    }
}

/// Content: `F1` at 12 pt in render mode `mode`, `text` shown as a hex string in CalGray
/// (no Device colour, so the colour rules stay quiet); an empty `text` only selects the
/// font (`Tf` without a show).
fn content(mode: u8, text: &[u8]) -> Vec<u8> {
    let hex: String = text.iter().map(|byte| format!("{byte:02X}")).collect();
    let show = if text.is_empty() {
        String::new()
    } else {
        format!(" 10 10 Td <{hex}> Tj")
    };
    format!("/G0 cs 0 sc BT /F1 12 Tf {mode} Tr{show} ET").into_bytes()
}

/// A page with font `F1` = object 5 and `objects` from 5 on.
fn font_page(objects: Vec<Vec<u8>>, mode: u8, text: &[u8]) -> Vec<u8> {
    page(
        "/Font << /F1 5 0 R >> \
         /ColorSpace << /G0 [/CalGray << /WhitePoint [0.9505 1 1.089] >>] >>",
        &content(mode, text),
        objects,
    )
}

fn descriptor(name: &str, flags: u32, program: &str) -> Vec<u8> {
    format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} \
         /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
         /CapHeight 700 /StemV 80 {program} >>"
    )
    .into_bytes()
}

fn file2(program: &[u8]) -> Vec<u8> {
    stream(&format!("/Length1 {}", program.len()), program)
}

/// Widths of `first..=last` by the glyph of each code in `cmap`.
fn widths(program: &[u8], cmap: (u16, u16, u16), first: u8, last: u8) -> Vec<f64> {
    (first..=last)
        .map(|code| {
            let glyph = gid(program, cmap.0, cmap.1, cmap.2 + u16::from(code)).expect("cmap");
            width(program, glyph).expect("hmtx") as f64
        })
        .collect()
}

fn array(values: &[f64]) -> String {
    let items: Vec<String> = values.iter().map(f64::to_string).collect();
    format!("[{}]", items.join(" "))
}

/// Simple TrueType of `program` (font 5, descriptor 6, `FontFile2` 7): `dict` — keys
/// besides `/Subtype`, `/FontDescriptor`.
fn truetype(program: &[u8], flags: u32, dict: &str, mode: u8, text: &[u8]) -> Vec<u8> {
    font_page(
        vec![
            format!("<< /Subtype /TrueType {dict} /FontDescriptor 6 0 R >>").into_bytes(),
            descriptor("PdfeTestSans", flags, "/FontFile2 7 0 R"),
            file2(program),
        ],
        mode,
        text,
    )
}

/// Keys of the satisfying non-symbolic TrueType of [`SANS`]: A–Z, `WinAnsiEncoding`.
fn sans_keys(widths_of: impl Fn(Vec<f64>) -> Vec<f64>) -> String {
    let widths = widths_of(widths(SANS, (3, 1, 0), b'A', b'Z'));
    format!(
        "/Type /Font /BaseFont /PdfeTestSans /FirstChar 65 /LastChar 90 /Widths {} \
         /Encoding /WinAnsiEncoding",
        array(&widths)
    )
}

fn sans(dict: &str, mode: u8, text: &[u8]) -> Vec<u8> {
    truetype(SANS, 32, dict, mode, text)
}

fn same(widths: Vec<f64>) -> Vec<f64> {
    widths
}

/// Standard 14 Type 1 without a program.
fn helvetica(mode: u8, text: &[u8]) -> Vec<u8> {
    font_page(
        vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()],
        mode,
        text,
    )
}

/// Symbolic TrueType of `program` showing `code`, its width by `cmap` (platform, encoding,
/// prefix of the code).
fn symbolic_of(program: &[u8], cmap: (u16, u16, u16), dict: &str, mode: u8, code: u8) -> Vec<u8> {
    let widths = widths(program, cmap, code, code);
    truetype(
        program,
        4,
        &format!(
            "/Type /Font /BaseFont /PdfeTestSans /FirstChar {code} /LastChar {code} \
             /Widths {} {dict}",
            array(&widths)
        ),
        mode,
        &[code],
    )
}

/// Symbolic TrueType of [`SANS10`] (only `cmap` (1,0), code = index).
fn symbolic(dict: &str, mode: u8, code: u8) -> Vec<u8> {
    symbolic_of(SANS10, (1, 0, 0), dict, mode, code)
}

fn dictionary_cases() -> Vec<Case> {
    let base = sans_keys(same);
    let without = |key: &str| base.replace(key, "/PdfeKey 0");
    vec![
        case("truetype_ok", sans(&base, 0, b"AB"), t(&[], &[])),
        // T100: `OS/2` `fsType` Restricted License; shown in mode 3 it is not judged (T103).
        case(
            "legal_restricted",
            truetype(&restricted_sans(), 32, &base, 0, b"AB"),
            t(&["6.3.4-2"], &["6.2.11.4.1-3"]),
        ),
        case(
            "legal_restricted_mode3",
            truetype(&restricted_sans(), 32, &base, 3, b"AB"),
            t(&[], &[]),
        ),
        case("standard_mode3", helvetica(3, b"AB"), t(&[], &[])),
        case(
            "standard_shown",
            helvetica(0, b"AB"),
            t(&["6.3.4-1"], &["6.2.11.4.1-1"]),
        ),
        case("standard_referenced", helvetica(0, b""), t(&[], &[])),
        case(
            "no_type",
            sans(&without("/Type /Font"), 0, b"AB"),
            t(&["6.3.2-1"], &["6.2.11.2-1"]),
        ),
        case(
            "other_type",
            sans(&base.replace("/Type /Font", "/Type /Fonts"), 0, b"AB"),
            t(&["6.3.2-1"], &["6.2.11.2-1"]),
        ),
        case(
            "no_base_font",
            sans(&without("/BaseFont /PdfeTestSans"), 0, b"AB"),
            t(&["6.3.2-3"], &["6.2.11.2-3"]),
        ),
        case(
            "no_first_char",
            sans(&without("/FirstChar 65"), 3, b"AB"),
            t(&["6.3.2-4", "6.3.2-6"], &["6.2.11.2-4", "6.2.11.2-6"]),
        ),
        case(
            "no_last_char",
            sans(&without("/LastChar 90"), 3, b"AB"),
            t(&["6.3.2-5", "6.3.2-6"], &["6.2.11.2-5", "6.2.11.2-6"]),
        ),
        case(
            "widths_short",
            sans(
                &sans_keys(|mut widths| {
                    widths.pop();
                    widths
                }),
                0,
                b"AB",
            ),
            t(&["6.3.2-6"], &["6.2.11.2-6"]),
        ),
        case(
            "fontfile3_type1",
            font_page(
                vec![
                    b"<< /Type /Font /Subtype /Type1 /BaseFont /PdfeT1C /FirstChar 65 \
                      /LastChar 65 /Widths [500] /FontDescriptor 6 0 R >>"
                        .to_vec(),
                    descriptor("PdfeT1C", 32, "/FontFile3 7 0 R"),
                    stream("/Subtype /Type1", T1C),
                ],
                3,
                b"A",
            ),
            t(&["6.3.2-7"], &["6.2.11.2-7"]),
        ),
        case(
            "fontfile3_opentype",
            font_page(
                vec![
                    format!("<< /Subtype /TrueType {base} /FontDescriptor 6 0 R >>").into_bytes(),
                    descriptor("PdfeTestSans", 32, "/FontFile3 7 0 R"),
                    stream("/Subtype /OpenType", SANS),
                ],
                3,
                b"AB",
            ),
            t(&["6.3.2-7"], &[]),
        ),
    ]
}

fn glyph_cases() -> Vec<Case> {
    let base = sans_keys(same);
    vec![
        // Code 0x10 has GID 0 in the (1,0) subtable (T102).
        case(
            "glyph_missing",
            symbolic("", 0, 0x10),
            t(&["6.3.5-1"], &["6.2.11.4.1-2", "6.2.11.8-1"]),
        ),
        case(
            "notdef_mode3",
            symbolic("", 3, 0x10),
            t(&[], &["6.2.11.8-1"]),
        ),
        case(
            "width_wrong",
            sans(
                &sans_keys(|mut widths| {
                    widths[0] += 50.0;
                    widths
                }),
                0,
                b"AB",
            ),
            t(&["6.3.6-1"], &["6.2.11.5-1"]),
        ),
        case(
            "width_within_half",
            sans(
                &sans_keys(|mut widths| {
                    widths[0] += 0.5;
                    widths
                }),
                0,
                b"AB",
            ),
            t(&[], &[]),
        ),
        // The tolerance is 1 unit of 1/1000: with `width_within_half` this bounds it from
        // both sides, the listed widths being the advances rounded to a unit.
        //
        case(
            "width_off_by_two",
            sans(
                &sans_keys(|mut widths| {
                    widths[0] += 2.0;
                    widths
                }),
                0,
                b"AB",
            ),
            t(&["6.3.6-1"], &["6.2.11.5-1"]),
        ),
        case(
            "width_mode3",
            sans(
                &sans_keys(|mut widths| {
                    widths[0] += 50.0;
                    widths
                }),
                3,
                b"AB",
            ),
            t(&[], &[]),
        ),
        case("truetype_referenced", sans(&base, 0, b""), t(&[], &[])),
        // ISO 32000-1, 9.6.6.4: a (3,0) subtable is read at F000 + code.
        case(
            "symbolic_30_prefix",
            symbolic_of(SANS30, (3, 0, 0xF000), "", 0, 0x41),
            t(&[], &[]),
        ),
        case(
            "notdef_by_name",
            sans(
                &base.replace(
                    "/Encoding /WinAnsiEncoding",
                    "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                     /Differences [66 /.notdef] >>",
                ),
                3,
                b"B",
            ),
            t(&["6.3.7-1"], &["6.2.11.6-2", "6.2.11.8-1"]),
        ),
        // T122: a Type 3 code without a glyph procedure is a glyph the font lacks.
        case("type3_glyph", type3(b"a"), t(&[], &[])),
        case(
            "type3_no_glyph",
            type3(b"ab"),
            t(&["6.3.5-1"], &["6.2.11.4.1-2"]),
        ),
        // T121: a code the encoding names `.notdef`, shown in mode 0, selects the
        // `.notdef` glyph of the program: present, a `.notdef` reference; `/Widths` gives
        // the code the advance of GID 0.
        case(
            "notdef_by_name_shown",
            sans(
                &sans_keys(|mut list| {
                    list[1] = width(SANS, 0).expect("hmtx") as f64;
                    list
                })
                .replace(
                    "/Encoding /WinAnsiEncoding",
                    "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                     /Differences [66 /.notdef] >>",
                ),
                0,
                b"B",
            ),
            t(&["6.3.7-1"], &["6.2.11.6-2", "6.2.11.8-1"]),
        ),
    ]
}

/// Type 3 font (font 5, `/CharProcs` 6, encoding 7, procedure 8) whose encoding names
/// `/square` for code 97 only, `text` shown in mode 0.
fn type3(text: &[u8]) -> Vec<u8> {
    font_page(
        vec![
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 750 750] \
              /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 6 0 R /Encoding 7 0 R \
              /FirstChar 97 /LastChar 98 /Widths [1000 1000] >>"
                .to_vec(),
            b"<< /square 8 0 R >>".to_vec(),
            b"<< /Type /Encoding /Differences [97 /square] >>".to_vec(),
            stream("", b"1000 0 0 0 750 750 d1 0 0 750 750 re f"),
        ],
        0,
        text,
    )
}

fn truetype_cases() -> Vec<Case> {
    let base = sans_keys(same);
    let differences = |name: &str| {
        base.replace(
            "/Encoding /WinAnsiEncoding",
            &format!(
                "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                 /Differences [65 /{name}] >>"
            ),
        )
    };
    assert_eq!(cmaps(SANS), [(0, 3), (3, 1)], "fixture cmap subtables");
    assert_eq!(cmaps(SANS30), [(3, 0)], "fixture cmap subtables");
    assert_eq!(cmaps(SANS10), [(1, 0)], "fixture cmap subtables");
    assert_eq!(gid(SANS10, 1, 0, 0x10), Some(0), "code 0x10 has no glyph");
    vec![
        case(
            "nonsymbolic_no_encoding",
            sans(&base.replace("/Encoding /WinAnsiEncoding", ""), 0, b"B"),
            // T102, T115: the Nonsymbolic flag selects through glyph names and (3,1)
            // (ISO 32000-1, 9.6.6.4), so the glyph is present.
            t(&["6.3.7-1"], &["6.2.11.6-2"]),
        ),
        case(
            "differences_agl",
            sans(&differences("B"), 0, b"B"),
            t(&["6.3.7-1"], &[]),
        ),
        case(
            "differences_foreign",
            sans(&differences("pdfeGhost"), 0, b"B"),
            t(&["6.3.7-1"], &["6.2.11.6-2"]),
        ),
        case("symbolic_ok", symbolic("", 0, 0x41), t(&[], &[])),
        case(
            "symbolic_encoding",
            symbolic("/Encoding /WinAnsiEncoding", 0, 0x41),
            t(&["6.3.7-2"], &["6.2.11.6-3"]),
        ),
        case(
            "symbolic_two_cmaps",
            truetype(
                SANS,
                4,
                &base.replace("/Encoding /WinAnsiEncoding", ""),
                3,
                b"AB",
            ),
            t(&["6.3.7-3"], &["6.2.11.6-4"]),
        ),
        case(
            "nonsymbolic_no_cmap",
            truetype(NOCMAP, 32, &base, 3, b"AB"),
            t(&[], &["6.2.11.6-1"]),
        ),
    ]
}

/// [`SANS`] with `OS/2` `fsType` 0x0002, Restricted License (T100; OpenType spec, `OS/2`,
/// `fsType`).
fn restricted_sans() -> Vec<u8> {
    let os2 = table(SANS, b"OS/2").expect("OS/2");
    let at = os2.as_ptr() as usize - SANS.as_ptr() as usize + 8;
    let mut data = SANS.to_vec();
    data[at..at + 2].copy_from_slice(&2u16.to_be_bytes());
    data
}

/// Type0 subset of the CID-keyed CFF [`CIDCFF`] (font 5, CIDFont 6, descriptor 7,
/// `FontFile3` 8, `objects` from 9), `Identity-H`, CID 1 shown in mode 3: `extra` — keys
/// of the descriptor besides the program.
fn cid_cff(extra: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    cid_cff_shown(extra, objects, 3, &[0, 1])
}

/// [`cid_cff`] showing the two-byte codes `text` (CIDs, `Identity-H`) in mode `mode`.
fn cid_cff_shown(extra: &str, objects: Vec<Vec<u8>>, mode: u8, text: &[u8]) -> Vec<u8> {
    let name = "ABCDEF+PdfeCidCff";
    let mut all = vec![
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
             /DescendantFonts [6 0 R] >>"
        )
        .into_bytes(),
        format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{name} {IDENTITY} \
             /FontDescriptor 7 0 R /DW 1000 >>"
        )
        .into_bytes(),
        descriptor(name, 4, &format!("/FontFile3 8 0 R {extra}")),
        stream("/Subtype /CIDFontType0C", CIDCFF),
    ];
    all.extend(objects);
    font_page(all, mode, text)
}

/// Type0 of [`SANS`] (font 5, CIDFont 6, descriptor 7, `FontFile2` 8, `objects` from 9):
/// `encoding` — value of `/Encoding`, `cid` — keys of the CIDFont besides `/Subtype`,
/// `/BaseFont`, `/FontDescriptor`, `/W`.
fn type0(encoding: &str, cid: &str, objects: Vec<Vec<u8>>, mode: u8, text: &[u8]) -> Vec<u8> {
    type0_named("PdfeTestSans", encoding, cid, "", objects, mode, text)
}

fn type0_named(
    name: &str,
    encoding: &str,
    cid: &str,
    extra: &str,
    objects: Vec<Vec<u8>>,
    mode: u8,
    text: &[u8],
) -> Vec<u8> {
    let glyph = gid(SANS, 3, 1, u16::from(b'A')).expect("cmap");
    let advance = width(SANS, glyph).expect("hmtx");
    let mut all = vec![
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding {encoding} \
             /DescendantFonts [6 0 R] >>"
        )
        .into_bytes(),
        format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} {cid} \
             /FontDescriptor 7 0 R /W [{glyph} [{advance}]] >>"
        )
        .into_bytes(),
        descriptor(name, 32, &format!("/FontFile2 8 0 R {extra}")),
        file2(SANS),
    ];
    all.extend(objects);
    font_page(all, mode, text)
}

const IDENTITY: &str = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";

/// Embedded CMap stream: dictionary `/WMode` `dict_wmode`, `ordering`, program body
/// `body` before the code space, CIDs of codes 0…`last` from `start`.
fn cmap_stream(ordering: &str, dict_wmode: u8, body: &str, last: &str, start: u32) -> Vec<u8> {
    let used = if body.contains("usecmap") {
        "/UseCMap /PdfeOther-H"
    } else {
        ""
    };
    let program = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
         /CIDSystemInfo 3 dict dup begin /Registry (Adobe) def /Ordering ({ordering}) def \
         /Supplement 0 def end def\n/CMapName /PdfeTest-H def\n{body}\n\
         1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
         1 begincidrange <0000> <{last}> {start} endcidrange\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n"
    );
    stream(
        &format!(
            "/Type /CMap /CMapName /PdfeTest-H /CIDSystemInfo << /Registry (Adobe) \
             /Ordering ({ordering}) /Supplement 0 >> /WMode {dict_wmode} {used}"
        ),
        program.as_bytes(),
    )
}

/// CIDFont keys of an Adobe-Japan1 font of supplement `supplement`.
fn japan1(supplement: u8) -> String {
    format!(
        "/CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement {supplement} >> \
         /CIDToGIDMap /Identity"
    )
}

fn cid_cases() -> Vec<Case> {
    let glyph = gid(SANS, 3, 1, u16::from(b'A')).expect("cmap");
    let code = glyph.to_be_bytes();
    let ok = format!("{IDENTITY} /CIDToGIDMap /Identity");
    let embedded = |cmap: Vec<u8>| type0("9 0 R", &ok, vec![cmap], 0, &code);
    let cmap = |ordering: &str, dict_wmode: u8, body: &str| {
        cmap_stream(ordering, dict_wmode, body, "FFFF", 0)
    };
    let over = cmap_stream("Identity", 0, "/WMode 0 def", "0001", 70_000);
    vec![
        case(
            "type0_ok",
            type0("/Identity-H", &ok, Vec::new(), 0, &code),
            t(&[], &[]),
        ),
        case(
            "cidfont2_no_cidtogid",
            type0("/Identity-H", IDENTITY, Vec::new(), 0, &code),
            t(&["6.3.3.2-1"], &["6.2.11.3.2-1"]),
        ),
        // Part 1 judges a Type 2 CIDFont "used for rendering" (ISO 19005-1, 6.3.3.2,
        // Cor.2:2011): shown in mode 3 only it is not judged; parts 2/3 name no such
        // condition (ISO 19005-2, 6.2.11.3.2).
        case(
            "cidfont2_no_cidtogid_hidden",
            type0("/Identity-H", IDENTITY, Vec::new(), 3, &code),
            t(&[], &["6.2.11.3.2-1"]),
        ),
        case(
            "cmap_not_embedded",
            type0("/PdfeTest-H", &ok, Vec::new(), 3, &code),
            t(
                &["6.3.3.1-1", "6.3.3.3-1"],
                &["6.2.11.3.1-1", "6.2.11.3.3-1"],
            ),
        ),
        case(
            "cmap_embedded_ok",
            embedded(cmap("Identity", 0, "/WMode 0 def")),
            t(&[], &[]),
        ),
        case(
            "cmap_ordering",
            embedded(cmap("Japan1", 0, "/WMode 0 def")),
            t(&["6.3.3.1-1"], &["6.2.11.3.1-1"]),
        ),
        case(
            "cmap_wmode",
            embedded(cmap("Identity", 1, "/WMode 0 def")),
            t(&["6.3.3.3-2"], &["6.2.11.3.3-2"]),
        ),
        case(
            "cmap_usecmap",
            embedded(cmap("Identity", 0, "/WMode 0 def /PdfeOther-H usecmap")),
            t(&["6.3.3.3-1"], &["6.2.11.3.3-1", "6.2.11.3.3-3"]),
        ),
        // A predefined CMap (ISO 32000-1, Table 118): parts 2/3 need no embedding, part 1
        // does (ISO 19005-1, 6.3.3.3); the CIDFont `Supplement` 7 is the last of
        // Adobe-Japan1, 0 is below the CMap's (ISO 19005-2, 6.2.11.3.1).
        case(
            "cmap_predefined",
            type0("/UniJIS-UTF16-H", &japan1(7), Vec::new(), 3, b"\x00\x41"),
            t(&["6.3.3.3-1"], &[]),
        ),
        case(
            "cmap_supplement_low",
            type0("/UniJIS-UTF16-H", &japan1(0), Vec::new(), 3, b"\x00\x41"),
            t(&["6.3.3.3-1"], &["6.2.11.3.1-1"]),
        ),
        case(
            "cid_over_65535",
            type0("9 0 R", &ok, vec![over], 3, &code),
            t(&["6.1.12-10"], &["6.1.13-10", "6.2.11.8-1"]),
        ),
    ]
}

/// Type 1 of [`T1`] (font 5, descriptor 6, `FontFile` 7), only selected: `name` —
/// `/BaseFont`, `charset` — keys of the descriptor besides the program.
fn type1(name: &str, charset: &str) -> Vec<u8> {
    let (program, [one, two, three]) = pfb(T1);
    font_page(
        vec![
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /FirstChar 65 /LastChar 65 \
                 /Widths [500] /FontDescriptor 6 0 R >>"
            )
            .into_bytes(),
            descriptor(name, 32, &format!("/FontFile 7 0 R {charset}")),
            stream(
                &format!("/Length1 {one} /Length2 {two} /Length3 {three}"),
                &program,
            ),
        ],
        3,
        b"A",
    )
}

fn set_cases() -> Vec<Case> {
    let code = gid(SANS, 3, 1, u16::from(b'A'))
        .expect("cmap")
        .to_be_bytes();
    let ok = format!("{IDENTITY} /CIDToGIDMap /Identity");
    let cidset = |extra: &str, objects: Vec<Vec<u8>>| {
        type0_named(
            "ABCDEF+PdfeTestSans",
            "/Identity-H",
            &ok,
            extra,
            objects,
            3,
            &code,
        )
    };
    vec![
        case(
            "charset_short",
            type1("ABCDEF+PdfeT1", "/CharSet (/B)"),
            t(&["6.3.5-2"], &["6.2.11.4.2-1"]),
        ),
        case(
            "subset_no_charset",
            type1("ABCDEF+PdfeT1", ""),
            t(&["6.3.5-2"], &[]),
        ),
        // T103: parts 2/3 judge every embedded Type 1 with the key, subset or not.
        case(
            "charset_short_whole_font",
            type1("PdfeT1", "/CharSet (/B)"),
            t(&[], &["6.2.11.4.2-1"]),
        ),
        case(
            "cidset_short",
            cidset("/CIDSet 9 0 R", vec![stream("", &[0x80])]),
            t(&["6.3.5-3"], &["6.2.11.4.2-2"]),
        ),
        // CID-keyed CFF (`FontFile3 /CIDFontType0C`): CIDs by the charset of the program.
        // CID 1, shown in mode 3, is not in the charset: a `.notdef` reference (T134).
        case(
            "cid_cff_cidset_short",
            cid_cff("/CIDSet 9 0 R", vec![stream("", &[0x80])]),
            t(&["6.3.5-3"], &["6.2.11.4.2-2", "6.2.11.8-1"]),
        ),
        case(
            "cid_cff_cidset_full",
            cid_cff("/CIDSet 9 0 R", vec![stream("", &[0xFF; 8192])]),
            t(&[], &["6.2.11.8-1"]),
        ),
        // T121: CID 0 shown in mode 0 is the `.notdef` glyph of the program: present,
        // a `.notdef` reference; its advance is not `/DW` 1000.
        case(
            "cid_cff_cid0_shown",
            cid_cff_shown("/CIDSet 9 0 R", vec![stream("", &[0xFF; 8192])], 0, &[0, 0]),
            t(&["6.3.6-1"], &["6.2.11.5-1", "6.2.11.8-1"]),
        ),
        case(
            "cid_subset_no_cidset",
            cidset("", Vec::new()),
            t(&["6.3.5-3"], &[]),
        ),
        // T134: a CID the charset of the program lacks has no glyph, whatever GID
        // `ifpdf_font` picks; the `CIDSet` is exactly the program's. The glyph of CID 0 is
        // drawn for it: its advance is not `/DW` 1000.
        case(
            "cid_cff_cid_absent",
            cid_cff_shown(
                "/CIDSet 9 0 R",
                vec![stream("", &program_cidset())],
                0,
                &absent_cid().to_be_bytes(),
            ),
            t(
                &["6.3.5-1", "6.3.6-1"],
                &["6.2.11.4.1-2", "6.2.11.5-1", "6.2.11.8-1"],
            ),
        ),
        // T135: one byte of a two-byte `Identity-H` code matches no codespace range; the
        // glyph of CID 0 is a substitute (its advance is not `/DW` 1000).
        case(
            "cid_cff_code_cut",
            cid_cff_shown(
                "/CIDSet 9 0 R",
                vec![stream("", &program_cidset())],
                0,
                b"#",
            ),
            t(
                &["6.3.5-1", "6.3.6-1"],
                &["6.2.11.4.1-2", "6.2.11.5-1", "6.2.11.8-1"],
            ),
        ),
    ]
}

/// The lowest CID above 0 the charset of [`CIDCFF`] lacks (`ifpdf_font::probe::cids`).
fn absent_cid() -> u16 {
    let cids: BTreeSet<u32> = ifpdf_font::probe::cids(CIDCFF).into_iter().collect();
    (1..u16::MAX)
        .find(|cid| !cids.contains(&u32::from(*cid)))
        .expect("the charset lacks a CID")
}

/// `CIDSet` bytes of exactly the CIDs of [`CIDCFF`]: CID 0 and those of its charset.
fn program_cidset() -> Vec<u8> {
    let cids = ifpdf_font::probe::cids(CIDCFF);
    let last = cids.iter().copied().max().unwrap_or(0);
    let mut bits = vec![0u8; usize::try_from(last / 8).expect("a CID fits") + 1];
    for cid in std::iter::once(0).chain(cids) {
        bits[usize::try_from(cid / 8).expect("a CID fits")] |= 0x80 >> (cid % 8);
    }
    bits
}

fn cases() -> Vec<Case> {
    let mut all = dictionary_cases();
    all.extend(glyph_cases());
    all.extend(truetype_cases());
    all.extend(cid_cases());
    all.extend(set_cases());
    all
}

/// Compared rules of a part: landings P3a-1a…P3b with status `Checked`.
fn compared(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| matches!(entry.landing, "P3a-1a" | "P3a-1b" | "P3a-2" | "P3b"))
        .filter(|entry| entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect()
}

/// Rules of P3b of a part (all, also outside `DONE`).
fn fonts(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| entry.landing == "P3b" && !entry.own)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| tail_of(entry.rule.id))
        .collect()
}

fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = compared(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&tail_of(finding.rule)))
        .map(|finding| tail_of(finding.rule).to_owned())
        .collect()
}

fn expected(case: &Case, index: usize) -> BTreeSet<String> {
    let rules = compared(PARTS[index]);
    case.targets[index]
        .iter()
        .filter(|rule| rules.contains(rule))
        .map(|rule| (*rule).to_owned())
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.file, part);
            let mine = ours(&report, part);
            let want = expected(&case, index);
            if mine != want {
                wrong.push(format!(
                    "{} {}: ours {mine:?}, target {want:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

//
//
fn exceptions() -> Vec<(&'static str, u8, &'static str, &'static str)> {
    let mut list = Vec::new();
    // T112: a predefined CMap carries its CIDSystemInfo (ISO 19005-2, 6.2.11.3.1).
    for name in ["cmap_predefined", "cmap_supplement_low"] {
        list.push((name, 1, "6.3.3.1-1", "T112"));
        list.push((name, 2, "6.2.11.3.1-1", "T112"));
        list.push((name, 3, "6.2.11.3.1-1", "T112"));
    }
    // T113: a code reaching GID 0 references `.notdef` (T102).
    for name in ["glyph_missing", "notdef_mode3"] {
        list.push((name, 2, "6.2.11.8-1", "T113"));
        list.push((name, 3, "6.2.11.8-1", "T113"));
    }
    // T114: a (3,0) subtable is read at F000 + code; T115: a Nonsymbolic TrueType without
    // `/Encoding` selects through (3,1).
    for (name, row) in [
        ("symbolic_30_prefix", "T114"),
        ("nonsymbolic_no_encoding", "T115"),
    ] {
        list.push((name, 1, "6.3.5-1", row));
        list.push((name, 2, "6.2.11.4.1-2", row));
        list.push((name, 3, "6.2.11.4.1-2", row));
    }
    // T114: the glyph at F000 + code has the dictionary width.
    list.push(("symbolic_30_prefix", 1, "6.3.6-1", "T114"));
    list.push(("symbolic_30_prefix", 2, "6.2.11.5-1", "T114"));
    list.push(("symbolic_30_prefix", 3, "6.2.11.5-1", "T114"));
    // T116: part 1 `CharSet` lists every name of the subset; T117: parts 2/3 judge
    // `CharSet` of a whole font too (T103).
    list.push(("charset_short", 1, "6.3.5-2", "T116"));
    list.push(("cid_cff_cidset_short", 1, "6.3.5-3", "T116"));
    // T120: `.notdef` is not in the Adobe Glyph List.
    for name in ["notdef_by_name", "notdef_by_name_shown"] {
        list.push((name, 2, "6.2.11.6-2", "T120"));
        list.push((name, 3, "6.2.11.6-2", "T120"));
    }
    // T118: CIDs set beyond the program are not a violation.
    for part in [2, 3] {
        list.push(("cid_cff_cidset_full", part, "6.2.11.4.2-2", "T118"));
        list.push(("cid_cff_cid0_shown", part, "6.2.11.4.2-2", "T118"));
    }
    // T134, T135: the width of a CID the program lacks and of an incomplete code is
    // compared with the advance of CID 0, the glyph drawn for them.
    for (name, row) in [("cid_cff_cid_absent", "T134"), ("cid_cff_code_cut", "T135")] {
        list.push((name, 1, "6.3.6-1", row));
        list.push((name, 2, "6.2.11.5-1", row));
        list.push((name, 3, "6.2.11.5-1", row));
    }
    // T121: the width of a code the encoding names `.notdef` is the advance of GID 0.
    list.push(("notdef_by_name_shown", 1, "6.3.6-1", "T121"));
    list.push(("notdef_by_name_shown", 2, "6.2.11.5-1", "T121"));
    list.push(("notdef_by_name_shown", 3, "6.2.11.5-1", "T121"));
    list.push(("charset_short_whole_font", 2, "6.2.11.4.2-1", "T117"));
    list.push(("charset_short_whole_font", 3, "6.2.11.4.2-1", "T117"));
    // T128: a Type 3 font has no embedded font program to compare widths with.
    list.push(("type3_no_glyph", 1, "6.3.6-1", "T128"));
    list.push(("type3_no_glyph", 2, "6.2.11.5-1", "T128"));
    list.push(("type3_no_glyph", 3, "6.2.11.5-1", "T128"));
    list
}

//
const MEASURED: [&str; 18] = [
    "6.1.12",
    "6.1.13",
    "6.2.11.2",
    "6.2.11.3.1",
    "6.2.11.3.2",
    "6.2.11.3.3",
    "6.2.11.4.1",
    "6.2.11.4.2",
    "6.2.11.5",
    "6.2.11.6",
    "6.2.11.8",
    "6.3.2",
    "6.3.3.1",
    "6.3.3.2",
    "6.3.3.3",
    "6.3.4",
    "6.3.5",
    "6.3.6",
];

#[test]
fn verapdf_agrees_on_p3b_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p3b-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let exceptions = exceptions();
    let mut mismatches = Vec::new();
    for (flavour, part) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ] {
        let n = part_number(part);
        let dir = root.join(format!("part{n}"));
        std::fs::create_dir_all(&dir).expect("folder");
        for (number, case) in cases.iter().enumerate() {
            std::fs::write(dir.join(format!("{number}.pdf")), &case.file).expect("file");
        }
        let run = vera.validate(&dir, flavour);
        for (number, case) in cases.iter().enumerate() {
            let outcome = run
                .files
                .get(&format!("{number}.pdf"))
                .expect("file outcome");
            let measured: Vec<String> = match outcome {
                Outcome::Validated { rules, .. } => rules
                    .iter()
                    .filter(|rule| {
                        rule.status == "failed"
                            && (MEASURED.contains(&&*rule.clause) || rule.clause == "6.3.7")
                    })
                    .map(|rule| format!("{}-{}", rule.clause, rule.test))
                    .collect(),
                other => vec![format!("{other:?}")],
            };
            println!(
                "veraPDF {} {}: {}",
                part.name,
                case.name,
                measured.join(" ")
            );
            let index = usize::from(n - 1);
            for rule in fonts(part) {
                let (clause, test) = rule.rsplit_once('-').expect("clause and test");
                let theirs = outcome.failed(clause, test);
                let target = case.targets[index].contains(&rule);
                if target != theirs {
                    println!(
                        "P3b target {} {} {rule}: target {target}, veraPDF {theirs}",
                        part.name, case.name
                    );
                }
            }
            let report = report(&case.file, part);
            let mine_all = ours(&report, part);
            for rule in compared(part) {
                if report
                    .unchecked
                    .iter()
                    .any(|item| tail_of(item.rule) == rule)
                {
                    continue;
                }
                let (clause, test) = rule.rsplit_once('-').expect("clause and test");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(rule);
                let excused = exceptions
                    .iter()
                    .any(|(name, p, r, _)| *name == case.name && *p == n && *r == rule);
                if mine != theirs && fonts(part).contains(&rule) && !excused {
                    mismatches.push(format!(
                        "{} {} {rule}: ours {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {rule}: an exception without a disagreement",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    assert!(
        mismatches.is_empty(),
        "disagreements with veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// K2: the P3b findings on `full.pdf` are those of veraPDF 1.30.4, and no checked P3b rule is
/// "not checked" (ids out of `DONE` are "not checked" by design).
///
#[test]
fn full_pdf_has_the_p3b_findings_of_verapdf() {
    for (part, want) in PARTS
        .into_iter()
        .zip(["6.3.4-1", "6.2.11.4.1-1", "6.2.11.4.1-1"])
    {
        let report = report(&common::full(), part);
        let p3b: BTreeSet<&str> = report
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Error)
            .filter(|finding| {
                RULES
                    .iter()
                    .any(|entry| entry.rule.id == finding.rule && entry.landing == "P3b")
            })
            .map(|finding| tail_of(finding.rule))
            .collect();
        assert_eq!(p3b, BTreeSet::from([want]), "{}", part.name);
        let unchecked: Vec<&str> = report
            .unchecked
            .iter()
            .filter(|item| {
                RULES.iter().any(|entry| {
                    entry.rule.id == item.rule
                        && entry.landing == "P3b"
                        && entry.rule.status == Status::Checked
                })
            })
            .map(|item| item.rule)
            .collect();
        assert!(unchecked.is_empty(), "{}: {unchecked:?}", part.name);
    }
}

/// `ifpdf_font` reads an empty `/FontFile2` as not embedded and draws the substitute of the same
/// font without a program, as gs does. The rules judged through `ifpdf_font` (glyph present,
/// widths, `.notdef`) do not judge that substitute: they stay unchecked (`Cause::Engine`) with
/// no finding, as when the program was refused (the verdict of `main` before D1).
///
#[test]
fn unread_program_leaves_the_glyph_rules_unchecked() {
    let file = truetype(b"", 32, &sans_keys(same), 0, b"AB");
    let two = ["6.2.11.4.1-2", "6.2.11.5-1", "6.2.11.8-1"];
    for (part, picked) in PARTS
        .into_iter()
        .zip([&["6.3.5-1", "6.3.6-1"][..], &two, &two])
    {
        let report = report(&file, part);
        let unchecked: BTreeSet<&str> = report
            .unchecked
            .iter()
            .filter(|item| item.cause == Cause::Engine)
            .map(|item| tail_of(item.rule))
            .collect();
        let errors: BTreeSet<&str> = report
            .findings
            .iter()
            .filter(|finding| finding.level == Level::Error)
            .map(|finding| tail_of(finding.rule))
            .collect();
        for rule in picked {
            assert!(
                unchecked.contains(rule) && !errors.contains(rule),
                "{} {rule}: unchecked {:?}, errors {errors:?}",
                part.name,
                report.unchecked
            );
        }
    }
}

/// K7: the check leaves the document as it was (as in P3a-1b).
#[test]
fn check_does_not_change_the_document() {
    use ifpdf_conform::Options;
    use ifpdf_model::{Bytes, Document, Limits};
    let fingerprint = |doc: &Document| {
        let store = doc.store();
        (
            store.changed().count(),
            store.next_id(),
            doc.catalog().clone(),
        )
    };
    for case in cases() {
        let doc =
            Document::open(Bytes::from(case.file.clone()), &Limits::default()).expect("opens");
        let before = fingerprint(&doc);
        for part in PARTS {
            let options = Options {
                part: Some(part),
                ..Options::default()
            };
            ifpdf_pdfa::check(&doc, &options).expect("check");
            assert_eq!(fingerprint(&doc), before, "{} {}", case.name, part.name);
        }
    }
}

/// K7: the same input gives the same report, in one process and in two.
#[test]
fn reports_are_deterministic() {
    const CHILD: &str = "PDFE_PDFA_P3B_CHILD";
    const REPORT: &str = "report: ";
    let reports = || -> Vec<String> {
        let mut out = Vec::new();
        for case in cases() {
            for part in PARTS {
                out.push(format!(
                    "{REPORT}{} {} {:?}",
                    case.name,
                    part.name,
                    report(&case.file, part)
                ));
            }
        }
        out
    };
    if std::env::var_os(CHILD).is_some() {
        for line in reports() {
            println!("{line}");
        }
        return;
    }
    let here = reports();
    assert_eq!(here, reports());
    let exe = std::env::current_exe().expect("test binary");
    let run = || {
        let output = std::process::Command::new(&exe)
            .args(["--exact", "reports_are_deterministic", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("child process");
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        stdout
            .lines()
            .filter(|line| line.starts_with(REPORT))
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    let first = run();
    assert_eq!(first.len(), here.len());
    assert_eq!(first, run());
    assert_eq!(first, here);
}

/// The part 2 findings of rule 6.2.11.4.1-1, a font not embedded: the texts.
fn not_embedded(file: &[u8]) -> Vec<String> {
    let found = report(file, &A2B).findings;
    let found = found.into_iter();
    let found = found.filter(|found| found.rule == "pdfa2:6.2.11.4.1-1");
    found.map(|found| found.text).collect()
}

/// A page whose layer 5 is off; `extras` from 6.
fn layered(page: &str, content: &[u8], extras: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![b"<< /Type /OCG /Name (l) >>".to_vec()];
    objects.extend(extras);
    let catalog = "/OCProperties << /OCGs [5 0 R] \
                   /D << /Name (d) /Order [5 0 R] /OFF [5 0 R] >> >>";
    catalogued(catalog, "", page, content, objects)
}

const HELVETICA: &str = "/Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
const SHOW: &[u8] = b"BT /H 9 Tf (A) Tj ET";

/// Text that optional content hides is judged by its font (ISO 19005-2, 6.9, NOTE 4): the `/OC` of an
/// annotation, of its appearance stream, of a form, a tiling cell under a hidden `BDC`. One file per
/// way the census passes over content; each catches a font not embedded that nobody judges.
#[test]
fn fonts_of_hidden_content() {
    let own = format!("/Resources << {HELVETICA} >>");
    let annotation = |oc: &str| {
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 4 {oc} /AP << /N 7 0 R >> >>"
        )
        .into_bytes()
    };
    let cell = format!(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 \
         /YStep 9 {own}"
    );
    let annotated = "/Resources << >> /Annots [6 0 R]";
    let hidden = b"/OC /L BDC /Pattern cs /P scn 0 0 50 50 re f EMC";
    for (name, file) in [
        (
            "annotation",
            layered(
                annotated,
                b"n",
                vec![annotation("/OC 5 0 R"), form(&own, SHOW)],
            ),
        ),
        (
            "appearance",
            layered(
                annotated,
                b"n",
                vec![annotation(""), form(&format!("/OC 5 0 R {own}"), SHOW)],
            ),
        ),
        (
            "form",
            layered(
                "/Resources << /XObject << /F 6 0 R >> >>",
                b"/F Do",
                vec![form(&format!("/OC 5 0 R {own}"), SHOW)],
            ),
        ),
        (
            "cell",
            layered(
                "/Resources << /Properties << /L 5 0 R >> /Pattern << /P 6 0 R >> >>",
                hidden,
                vec![stream(&cell, SHOW)],
            ),
        ),
    ] {
        assert_eq!(not_embedded(&file).len(), 1, "{name}");
    }
}

/// The objects of an embedded font from number `first`: the font, its descriptor, the program.
fn embedded(first: usize) -> Vec<Vec<u8>> {
    let widths = array(&widths(SANS, (3, 1, 0), b'A', b'A'));
    vec![
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Sans /FirstChar 65 /LastChar 65 \
             /Widths {widths} /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >>",
            first + 1
        )
        .into_bytes(),
        descriptor("Sans", 32, &format!("/FontFile2 {} 0 R", first + 2)),
        file2(SANS),
    ]
}

/// Hidden text of an embedded font breaks no rule of a font: the second census makes no finding of
/// its own.
#[test]
fn hidden_text_of_an_embedded_font_is_good() {
    let mut extras = vec![form(
        "/OC 5 0 R /Resources << /Font << /H 7 0 R >> >>",
        SHOW,
    )];
    extras.extend(embedded(7));
    let file = layered("/Resources << /XObject << /F 6 0 R >> >>", b"/F Do", extras);
    let found = report(&file, &A2B).findings;
    let rules: Vec<_> = found.iter().map(|found| found.rule).collect();
    assert!(
        !rules.iter().any(|rule| rule.starts_with("pdfa2:6.2.11")),
        "{rules:?}"
    );
}

/// `/FontFile2` that leads to a null object or to no object is no font program (ISO 32000-1, 7.3.9,
/// 7.3.10). Catches a font not embedded that passes for its key.
#[test]
fn null_font_file_is_no_program() {
    for (part, tail) in [(&A1B, "pdfa1:6.3.4-1"), (&A2B, "pdfa2:6.2.11.4.1-1")] {
        let count = |program: usize, last: &[u8]| {
            let mut extras = embedded(5);
            extras[1] = descriptor("Sans", 32, &format!("/FontFile2 {program} 0 R"));
            extras.push(last.to_vec());
            let file = page("/Font << /H 5 0 R >>", SHOW, extras);
            let found = report(&file, part).findings;
            found.iter().filter(|found| found.rule == tail).count()
        };
        assert_eq!(count(7, b"null"), 0, "{tail}: embedded");
        assert_eq!(count(8, b"null"), 1, "{tail}: null");
        assert_eq!(count(99, b"null"), 1, "{tail}: undefined");
    }
}

/// A page cut before its first font proves nothing about fonts, so the rules that rest on the
/// census are `unchecked`, not done. Without the cut they are done.
#[test]
fn a_page_cut_before_its_first_font_leaves_the_rules_unchecked() {
    let mut content = "q Q ".repeat(5_000).into_bytes();
    content.extend_from_slice(b"BT /F1 12 Tf (A) Tj ET");
    let bytes = page(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        &content,
        Vec::new(),
    );
    let unchecked = |items: Option<u64>| {
        let mut options = ifpdf_conform::Options {
            part: Some(&ifpdf_pdfa::A2U),
            ..Default::default()
        };
        if let Some(items) = items {
            options.limits.ceiling.items = items;
        }
        let bytes = ifpdf_cos::Bytes::from(bytes.clone());
        let report = ifpdf_pdfa::check_bytes(bytes, &options).expect("check");
        let rules = report.unchecked.iter().map(|item| item.rule);
        rules.collect::<BTreeSet<_>>()
    };
    let (whole, cut) = (unchecked(None), unchecked(Some(3_000)));
    // Fonts (dictionary, encoding, program, glyph), Unicode, colour.
    for tail in [
        "6.2.11.2-1",
        "6.2.11.6-2",
        "6.2.11.4.1-1",
        "6.2.11.4.2-1",
        "6.2.11.8-1",
        "6.2.11.7.2-1",
        "6.2.4.3-4",
    ] {
        let rule = format!("pdfa2:{tail}");
        assert!(RULES.iter().any(|known| known.rule.id == rule), "{rule}");
        assert!(!whole.contains(rule.as_str()), "{rule}");
        assert!(cut.contains(rule.as_str()), "{rule}: {cut:?}");
    }
}
