//! Parse of a CMap and division of a string.
//!
use std::collections::BTreeSet;

use super::*;

/// The body of a CMap stream around the entries `text`.
fn body(text: &str) -> Vec<u8> {
    format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def\n\
         /CMapName /T def\n{text}\nendcmap\nCMapName currentdict /CMap defineresource pop\n\
         end\nend\n"
    )
    .into_bytes()
}

fn hex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| (b as char).to_digit(16).unwrap() as u8)
        .collect();
    digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect()
}

fn cids(cmap: &CMap, s: &str) -> Vec<u32> {
    split(cmap, &hex(s))
        .into_iter()
        .map(|(cid, _)| cid)
        .collect()
}

fn kinds(cmap: &CMap, s: &str) -> Vec<Kind> {
    let bytes = hex(s);
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let d = cmap.decode(&bytes[at..]);
        out.push(d.kind);
        at += d.len;
    }
    out
}

const MIXED: &str = "2 begincodespacerange <00> <7F> <8040> <9FFC> endcodespacerange\n\
                     3 begincidrange <00> <7F> 1 <8040> <80FC> 200 <8140> <81FC> 400 endcidrange";
const BYTE: &str = "1 begincodespacerange <00> <FF> endcodespacerange\n";

fn stream(text: &str) -> CMap {
    load_stream(&body(text)).unwrap()
}

/// All codes with an entry (own and of the base) ascending (length, code).
fn codes(cmap: &CMap, out: &mut BTreeSet<(usize, u64)>) {
    for table in [&cmap.cids, &cmap.notdefs] {
        for &(first, last, _) in &table.pieces {
            let len = (first >> 64) as usize;
            for code in (first as u64)..=(last as u64) {
                out.insert((len, code));
            }
        }
        assert!(table.wide.is_empty());
    }
    if let Some(base) = &cmap.base {
        codes(base, out);
    }
}

//
//
#[test]
fn predefined_match_script() {
    let want = include_str!("counts.tsv");
    let mut seen = 0;
    for line in want.lines() {
        let mut parts = line.split('\t');
        let (name, count, hash) = (
            parts.next().unwrap(),
            parts.next().unwrap().parse::<usize>().unwrap(),
            u64::from_str_radix(parts.next().unwrap(), 16).unwrap(),
        );
        let cmap = load_predefined(name)
            .unwrap_or_else(|| panic!("{name}: not in the blob"))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut all = BTreeSet::new();
        codes(&cmap, &mut all);
        let mut h: u64 = 0xcbf29ce484222325;
        for &(len, code) in &all {
            let bytes = &code.to_be_bytes()[8 - len..];
            let (cid, used) = cmap
                .lookup(bytes)
                .unwrap_or_else(|| panic!("{name}: {code:x} without an entry"));
            assert_eq!(used, len, "{name}: {code:x}");
            let text: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            for b in format!("{text}:{cid}\n").bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
            }
        }
        assert_eq!(all.len(), count, "{name}: number of codes");
        assert_eq!(h, hash, "{name}: hash");
        assert!(cmap.notes.is_empty(), "{name}: {:?}", cmap.notes);
        seen += 1;
    }
    assert_eq!(seen, 141);
    assert_eq!(index().count(), 141);
}

/// `-V` is `/WMode 1` of its own body; the `usecmap` base (`-H`) is shared with `-H`.
#[test]
fn vertical_and_base_shared() {
    let h = load_predefined("90ms-RKSJ-H").unwrap().unwrap();
    let v = load_predefined("90ms-RKSJ-V").unwrap().unwrap();
    assert_eq!((h.wmode, v.wmode), (0, 1));
    assert!(Arc::ptr_eq(v.base.as_ref().unwrap(), &h));
    assert!(load_predefined("UniAKR-UTF16-H").is_none());
    // `Identity-H`/`-V` are built in: CID = code, `-V` is WMode 1.
    let ih = load_predefined("Identity-H").unwrap().unwrap();
    let iv = load_predefined("Identity-V").unwrap().unwrap();
    assert_eq!((ih.wmode, iv.wmode), (0, 1));
    assert_eq!(cids(&ih, "0000 0102 FFFF 41"), [0, 0x102, 0xFFFF, 0]);
}

/// Division by §9.7.6.2–9.7.6.3 where gs divides the same way (measurement 2.1).
#[test]
fn division_as_gs() {
    let m = stream(MIXED);
    assert_eq!(cids(&m, "41 8041 42 8150"), [66, 201, 67, 416]);
    assert_eq!(cids(&m, "41 80"), [66, 0]);
    assert_eq!(kinds(&m, "41 80"), [Kind::Mapped, Kind::Partial]);
    let a = stream(
        "2 begincodespacerange <8140> <81FE> <A1A1A1> <A1FEFE> endcodespacerange\n\
         2 begincidrange <8140> <81FE> 100 <A1A1A1> <A1A1FE> 1000 endcidrange",
    );
    assert_eq!(cids(&a, "FFFF 8141"), [0, 101]);
    let b = stream(
        "2 begincodespacerange <8140> <817E> <8180A1> <81FEFE> endcodespacerange\n\
         2 begincidrange <8140> <817E> 100 <8180A1> <8180FE> 2000 endcidrange",
    );
    assert_eq!(cids(&b, "818041 8141 8142"), [0, 101, 102]);
    let t = stream(
        "1 begincodespacerange <A1A1A1> <A1FEFE> endcodespacerange\n\
         1 begincidrange <A1A1A1> <A1A1FE> 1000 endcidrange",
    );
    assert_eq!(cids(&t, "A1A1A2 A1A1"), [1001, 0]);
    let n = stream(&format!(
        "{BYTE}1 beginnotdefrange <00> <1F> 5 endnotdefrange\n\
         1 begincidrange <20> <7E> 10 endcidrange"
    ));
    assert_eq!(cids(&n, "05 41 80"), [5, 43, 0]);
    assert_eq!(
        kinds(&n, "05 41 80"),
        [Kind::Notdef, Kind::Mapped, Kind::Unmapped]
    );
    let f = stream(
        "2 begincodespacerange <00> <7F> <8140> <81FE> endcodespacerange\n\
         1 begincidrange <00> <7F> 1 endcidrange\n\
         1 beginnotdefrange <8100> <81FF> 9 endnotdefrange",
    );
    assert_eq!(cids(&f, "8130 41"), [9, 66]);
    assert_eq!(cids(&f, "8140 41"), [9, 66]);
}

/// Invalid and unmapped codes follow the standard (gs divides differently, measurement 2.1).
#[test]
fn division_by_standard() {
    let tie = stream(
        "2 begincodespacerange <8140> <817E> <81A0A1> <81FEFE> endcodespacerange\n\
         2 begincidrange <8140> <817E> 100 <81A0A1> <81A0FE> 2000 endcidrange",
    );
    // §9.7.6.3 b): equal partial matches give the shortest range (gs: 0, 0).
    assert_eq!(cids(&tie, "8130 8141"), [0, 101]);
    let space = stream(
        "2 begincodespacerange <00> <7F> <8040> <81A0> endcodespacerange\n\
         1 begincidrange <00> <7F> 1 endcidrange\n1 begincidchar <80B0> 500 endcidchar",
    );
    // Byte by byte 80B0 is outside <8040>…<81A0> (gs by the entry: 500).
    assert_eq!(cids(&space, "80B0 41"), [0, 66]);
    assert_eq!(kinds(&space, "80B0 41"), [Kind::Invalid, Kind::Mapped]);
    let gbk = stream(
        "3 begincodespacerange <00> <7F> <81308130> <8139FE39> <8140> <81FE> endcodespacerange\n\
         1 begincidrange <00> <7F> 1 endcidrange",
    );
    // A valid 4-byte code without an entry is one code (gs: byte by byte).
    assert_eq!(cids(&gbk, "81308130 41"), [0, 66]);
    assert_eq!(kinds(&gbk, "81308130 41"), [Kind::Unmapped, Kind::Mapped]);
}

/// Where the standard is silent, as gs does: a later entry, a rectangle, dropped entries.
#[test]
fn records_as_gs() {
    let late = stream(&format!(
        "{BYTE}2 begincidrange <20> <7E> 10 <41> <45> 500 endcidrange"
    ));
    assert_eq!(cids(&late, "41 42 46"), [500, 501, 48]);
    let early = stream(&format!(
        "{BYTE}2 begincidrange <41> <45> 500 <20> <7E> 10 endcidrange"
    ));
    assert_eq!(cids(&early, "41 42 46"), [43, 44, 48]);
    let ch = stream(&format!(
        "{BYTE}1 begincidrange <20> <7E> 10 endcidrange\n1 begincidchar <41> 900 endcidchar"
    ));
    assert_eq!(cids(&ch, "41 42"), [900, 44]);
    let rect = stream(
        "1 begincodespacerange <8140> <82FE> endcodespacerange\n\
         1 begincidrange <8140> <8250> 1000 endcidrange",
    );
    assert_eq!(
        cids(&rect, "8145 8245 81A0 8260 8150 8250"),
        [1005, 1022, 0, 0, 1016, 1033]
    );
    let wide = stream(
        "1 begincodespacerange <8140> <82FE> endcodespacerange\n\
         1 begincidrange <8140> <82FE> 1000 endcidrange",
    );
    assert_eq!(cids(&wide, "8141 8241 81FE"), [1001, 1192, 1190]);
    let cross = stream(
        "1 begincodespacerange <8140> <82FE> endcodespacerange\n\
         1 begincidrange <81F0> <8250> 1000 endcidrange",
    );
    assert_eq!(cids(&cross, "81F5 81FE 8241 8250"), [0, 0, 0, 0]);
    assert_eq!(cross.notes, ["CMap entries dropped (lo > hi): 1"]);
    let lohi = stream(&format!(
        "{BYTE}2 begincidrange <50> <40> 100 <20> <7E> 10 endcidrange"
    ));
    assert_eq!(cids(&lohi, "45 50 51"), [47, 58, 59]);
    let lens = stream(&format!(
        "{BYTE}2 begincidrange <20> <007E> 10 <41> <45> 500 endcidrange"
    ));
    assert_eq!(cids(&lens, "21 41"), [0, 500]);
    let five = stream(
        "2 begincodespacerange <00> <7F> <8000000000> <80FFFFFFFF> endcodespacerange\n\
         2 begincidrange <00> <7F> 1 <8000000041> <8000000045> 300 endcidrange",
    );
    assert_eq!(cids(&five, "41 8000000041 42"), [66, 300, 67]);
    assert_eq!(five.notes.len(), 1);
    let nine = stream(
        "2 begincodespacerange <00> <7F> <800000000000000000> <80FFFFFFFFFFFFFFFF> \
         endcodespacerange\n1 begincidrange <00> <7F> 1 endcidrange",
    );
    assert_eq!(
        nine.notes,
        ["CMap entries dropped (code longer than 8 bytes): 1"]
    );
    // A rectangle wider than 256 rows: by linear search.
    let big = stream(
        "1 begincodespacerange <000000> <FFFFFF> endcodespacerange\n\
         1 begincidrange <000000> <FFFFFF> 0 endcidrange",
    );
    assert_eq!(big.cids.wide.len(), 1);
    assert_eq!(cids(&big, "000102 FFFFFF"), [258, 0xFF_FFFF]);
    // An 8-byte rectangle: the code number + a CID beyond `u64` is CID 0, no overflow.
    //
    let eight = stream(
        "1 begincodespacerange <0000000000000000> <FFFFFFFFFFFFFFFF> endcodespacerange\n\
         1 begincidrange <0000000000000000> <FFFFFFFFFFFFFFFF> 1 endcidrange",
    );
    assert_eq!(split(&eight, &hex("FFFFFFFFFFFFFFFF")), [(0, 8)]);
}

/// The limit on 'wide' rectangles covers the whole chain of bases: the code lookup goes along the
/// chain.
#[test]
fn wide_limit_on_chain() {
    let wide = |from: u32, count: u32| {
        let mut text =
            String::from("1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange\n");
        for k in from..from + count {
            text.push_str(&format!(
                "1 begincidrange <00{k:02X}0000> <FF{k:02X}FFFF> {k} endcidrange\n"
            ));
        }
        body(&text)
    };
    let base = Arc::new(assemble(parse_body(&wide(0, 40)).unwrap(), None).unwrap());
    assert_eq!(base.cids.wide.len(), 40);
    assert!(assemble(parse_body(&wide(40, 24)).unwrap(), Some(base.clone())).is_ok());
    assert!(assemble(parse_body(&wide(40, 25)).unwrap(), Some(base)).is_err());
}

/// `usecmap` of the body and broken streams (R5): the operator is skipped; without any mapping, a
/// truncation and garbage are an error, as an unknown base is.
#[test]
fn base_and_broken() {
    let rk = load_predefined("90ms-RKSJ-H").unwrap().unwrap();
    let (a, _) = rk.lookup(&[0x41]).unwrap();
    let (b, _) = rk.lookup(&[0x82, 0x4f]).unwrap();
    let own = stream("/90ms-RKSJ-H usecmap\n1 begincidrange <8140> <8140> 3000 endcidrange");
    assert_eq!(cids(&own, "41 824F 8140"), [a, b, 3000]);
    assert_eq!((a, b), (264, 780));
    let op = stream(&format!(
        "{BYTE}foo bar\n1 begincidrange <00> <FF> 1 endcidrange"
    ));
    assert_eq!(cids(&op, "41 42"), [66, 67]);
    let trunc = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
                  1 begincodespacerange <00> <FF> endcodespacerange\n1 begincidrange <00> <7F> 1";
    let fault = |data: &[u8]| load_stream(data).unwrap_err().kind;
    assert_eq!(fault(trunc), CMapFaultKind::NoMapping);
    assert_eq!(fault(b"\x00\x01garbage(((<<"), CMapFaultKind::NoMapping);
    assert_eq!(
        fault(&body(
            "/NoSuch-H usecmap 1 begincidrange <00> <FF> 1 endcidrange"
        )),
        CMapFaultKind::UnknownBase
    );
    assert_eq!(stream(&format!("{BYTE}/WMode 1 def")).wmode, 1);
}

//
const TWO: &str = "1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n";

/// What stays of a broken stream, with the repairs that name it. Catches a section without its end
/// word that keeps its complete entries, a name that ends the section or the parse, and entries
/// lost without a note.
#[test]
fn broken_streams() {
    let read = |text: &str, string: &str| {
        let cmap = load_stream(text.as_bytes()).map_err(|e| e.kind)?;
        Ok((cids(&cmap, string), cmap.repairs().len(), cmap.notes))
    };
    let whole = |text: &str| format!("{TWO}{text}\nendcmap\n");
    let leaf = "1 begincidrange\n<0024> <0024> 36\nendcidrange\n";
    let none: Vec<String> = Vec::new();
    let dropped = |why: &str| vec![format!("CMap entries dropped ({why}): 1")];
    let bf = "bfchar or bfrange destination other than 2 bytes";
    for (name, text, want) in [
        ("whole", whole(leaf), Ok((vec![36, 0], 0, none.clone()))),
        // The only section is the broken one: its complete entry is lost too.
        (
            "cut_4",
            format!("{TWO}1 begincidrange\n<0024> <0024> 36\n"),
            Err(CMapFaultKind::NoMapping),
        ),
        (
            "cut_after",
            format!("{TWO}{leaf}2 begincidrange\n<0025> <0025> 37\n<0026> <0026>"),
            Ok((vec![36, 0], 1, none.clone())),
        ),
        (
            "cut_hex",
            whole(&format!(
                "{leaf}2 begincidrange\n<0025> <0025> 37\n<00ZZ> <0026> 38\nendcidrange"
            )),
            Ok((vec![36, 0], 1, none.clone())),
        ),
        (
            "cut_str",
            format!("{TWO}{leaf}((("),
            Ok((vec![36, 0], 1, none.clone())),
        ),
        (
            "cut_name",
            whole("2 begincidrange\n<0024> <0024> 36\n<0025> <0025> /foo\nendcidrange"),
            Ok((vec![36, 0], 1, none.clone())),
        ),
        (
            "cut_name1",
            whole("2 begincidrange\n<0025> <0025> /foo\n<0024> <0024> 36\nendcidrange"),
            Ok((vec![36, 0], 1, none.clone())),
        ),
        // A name as the only trouble of a stream that maps nothing.
        (
            "only a name",
            whole("1 begincidrange\n<0024> <0024> /foo\nendcidrange"),
            Err(CMapFaultKind::NoMapping),
        ),
        (
            "incomplete entry",
            whole("2 begincidrange\n<0024> <0024> 36\n<0025> <0025>\nendcidrange"),
            Ok((vec![36, 0], 0, dropped("incomplete entry"))),
        ),
        (
            "a word",
            whole("2 begincidrange\n<0024> <0024> 36\n<0025> <0025> foo\nendcidrange"),
            Err(CMapFaultKind::Broken),
        ),
        (
            "jk_bf",
            whole("1 beginbfchar\n<0024> <0058>\nendbfchar"),
            Ok((vec![0x58, 0], 1, none.clone())),
        ),
        (
            "jk_bfr",
            whole("1 beginbfrange\n<0024> <0025> <0058>\nendbfrange"),
            Ok((vec![0x58, 0x59], 1, none.clone())),
        ),
        (
            "another destination",
            whole(&format!(
                "{leaf}1 beginbfrange\n<0025> <0025> [<0058> <0059>]\nendbfrange"
            )),
            Ok((vec![36, 0], 0, dropped(bf))),
        ),
    ] {
        assert_eq!(read(&text, "0024 0025"), want, "{name}");
    }
}

/// Without a codespace range the entries give the code lengths. Catches notdef entries left out,
/// first bytes no entry has, and a range as narrow as the entry when there is one length.
///
#[test]
fn code_spaces_from_entries() {
    let cid = |ranges: &str| format!("9 begincidrange\n{ranges}\nendcidrange\n");
    let notdef = |ranges: &str| format!("9 beginnotdefrange\n{ranges}\nendnotdefrange\n");
    let mix = cid("<24> <24> 36\n<8124> <8124> 37");
    for (name, text, string, want) in [
        (
            "ns_4",
            cid("<0024> <0025> 36"),
            "0024 0025",
            vec![(36, 2), (37, 2)],
        ),
        (
            "ns_mix",
            mix.clone(),
            "24 8124 24",
            vec![(36, 1), (37, 2), (36, 1)],
        ),
        (
            "ns_un",
            cid("<0024> <0024> 36"),
            "0024 0026",
            vec![(36, 2), (0, 2)],
        ),
        ("ns_mixun", mix, "24 26 24", vec![(36, 1), (0, 1), (36, 1)]),
        (
            "nd_ns",
            notdef("<0000> <FFFF> 36"),
            "0024 0025",
            vec![(36, 2), (36, 2)],
        ),
        (
            "nd_mix",
            cid("<24> <24> 36") + &notdef("<8124> <8124> 37"),
            "24 8124 24",
            vec![(36, 1), (37, 2), (36, 1)],
        ),
    ] {
        let cmap = stream(&text);
        assert_eq!(split(&cmap, &hex(string)), want, "{name}");
        assert_eq!(cmap.repairs().len(), 1, "{name}: {:?}", cmap.repairs());
    }
}

/// Equal codespace ranges count once, of `[A, B, A]` the last stays, and [`Decoded::gs_differs`]
/// of an invalid code is as with all three (gs goes by the last range with the same first byte).
/// Catches the first of equal ranges kept.
#[test]
fn repeated_code_spaces() {
    let (a, b) = ("<8140> <81FE>", "<813030> <8130FF>");
    let of = |ranges: &[&str]| {
        stream(&format!(
            "3 begincodespacerange {} endcodespacerange\n1 begincidchar <8140> 1 endcidchar",
            ranges.join(" ")
        ))
    };
    let (ab, ba, aba) = (of(&[a, b]), of(&[b, a]), of(&[a, b, a]));
    assert_eq!(aba.spaces.len(), 2);
    let string = hex("8120 41 41");
    assert_eq!(aba.decode(&string), ba.decode(&string));
    assert_ne!(aba.decode(&string), ab.decode(&string));
}

/// A stream without any mapping that is an error is read by codes of 4 bytes, CID 0 (`jk_*`,
/// `cut_4`); a valid one (`em_4`) by its codespace range, where gs differs when that code is
/// shorter.
#[test]
fn no_mapping() {
    let unmapped = CMap::unmapped();
    for (len, want) in [
        (1, vec![1]),
        (4, vec![4]),
        (5, vec![4, 1]),
        (9, vec![4, 4, 1]),
    ] {
        let bytes = vec![0x24; len];
        let codes: Vec<(u32, usize)> = want.into_iter().map(|n| (0, n)).collect();
        assert_eq!(split(&unmapped, &bytes), codes, "{len} bytes");
        assert!(!unmapped.decode(&bytes).gs_differs);
    }
    let valid = stream(TWO);
    let string = hex("00 24 00 25");
    assert_eq!(split(&valid, &string), [(0, 2), (0, 2)]);
    assert!(valid.decode(&string).gs_differs);
    // The last code has the bytes left, as gs's.
    assert!(!valid.decode(&string[2..]).gs_differs);
    let one = stream(&format!("{TWO}1 begincidchar <0041> 5 endcidchar"));
    assert!(!one.decode(&string).gs_differs);
}

/// A broken blob is an error, not a panic; the length is exactly by the index.
#[test]
fn broken_blob() {
    let total = index().map(|(_, at, len, _)| at + len).max().unwrap();
    assert_eq!(blob().unwrap().len(), total);
    let mut bad = compressed().to_vec();
    let mid = bad.len() / 2;
    for b in &mut bad[mid..mid + 64] {
        *b ^= 0x5a;
    }
    assert!(unpack(&bad, total).is_err());
    assert!(unpack(&compressed()[..1000], total).is_err());
    assert!(unpack(compressed(), total - 1).is_err());
}

/// A6: the rollback 'the partial match of §9.7.6.3 b) is removed' fails its division cases.
#[test]
fn rollback_partial() {
    let cases: Vec<(&str, &str, Vec<u32>)> = vec![
        (MIXED, "41 8041 42 8150", vec![66, 201, 67, 416]),
        (MIXED, "41 80", vec![66, 0]),
        (
            "2 begincodespacerange <8140> <81FE> <A1A1A1> <A1FEFE> endcodespacerange\n\
             2 begincidrange <8140> <81FE> 100 <A1A1A1> <A1A1FE> 1000 endcidrange",
            "FFFF 8141",
            vec![0, 101],
        ),
        (
            "2 begincodespacerange <8140> <817E> <8180A1> <81FEFE> endcodespacerange\n\
             2 begincidrange <8140> <817E> 100 <8180A1> <8180FE> 2000 endcidrange",
            "818041 8141 8142",
            vec![0, 101, 102],
        ),
        (
            "2 begincodespacerange <8140> <817E> <81A0A1> <81FEFE> endcodespacerange\n\
             2 begincidrange <8140> <817E> 100 <81A0A1> <81A0FE> 2000 endcidrange",
            "8130 8141",
            vec![0, 101],
        ),
        (
            "3 begincodespacerange <00> <7F> <81308130> <8139FE39> <8140> <81FE> \
             endcodespacerange\n1 begincidrange <00> <7F> 1 endcidrange",
            "81308130 41",
            vec![0, 66],
        ),
        (
            "2 begincodespacerange <00> <7F> <8140> <81FE> endcodespacerange\n\
             1 begincidrange <00> <7F> 1 endcidrange\n\
             1 beginnotdefrange <8100> <81FF> 9 endnotdefrange",
            "8130 41",
            vec![9, 66],
        ),
    ];
    let mut failed = 0;
    for (records, string, want) in &cases {
        let cmap = stream(records);
        assert_eq!(&cids(&cmap, string), want, "{string}");
        let bytes = hex(string);
        let mut got = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let d = cmap.decode_with(&bytes[at..], false);
            got.push(d.cid);
            at += d.len;
        }
        failed += usize::from(&got != want);
    }
    assert_eq!(failed, 2, "the rollback fails its cases");
}

/// A ToUnicode stream around the entries `text`.
fn tounicode(text: &str) -> ToUnicode {
    load_tounicode(&body(&format!(
        "1 begincodespacerange <0000> <FFFF> endcodespacerange\n{text}"
    )))
    .unwrap()
}

/// The bases of a ToUnicode map (ISO 32000-2 Table 118: a map has only the entries that differ
/// from its base): both readings take the entry of the map over the one of the base, cut out of a
/// range too; a section the base leaves open ends with the base; the limit of entries holds the
/// chain.
#[test]
fn tounicode_over_its_base() {
    let chain = |texts: &[&str]| {
        let mut bodies = Bodies::default();
        for text in texts {
            bodies.read(&body(text), None)?;
        }
        Ok::<_, String>(bodies.merged())
    };
    let t = chain(&[
        "1 beginbfchar <0025> <0051> endbfchar",
        "1 beginbfrange <0024> <0026> <0058> endbfrange 1 beginbfchar <0027> <0041>",
    ])
    .unwrap();
    for (code, want) in [(0x24, "X"), (0x25, "Q"), (0x26, "Z"), (0x27, "")] {
        let want = want.chars().next();
        let text = scalars_of(&t, code).map(|(text, _)| text);
        assert_eq!(text, want.map(String::from), "text {code:02X}");
        assert_eq!(
            t.get(2, code).flatten(),
            want.map(u32::from),
            "get {code:02X}"
        );
    }
    let half = "1 beginbfrange <00000000> <00080000> <0041> endbfrange";
    assert!(chain(&[half]).is_ok());
    assert!(chain(&[half, half]).is_err());
}

/// The scalars `text` gives for the two-byte code `code`, and whether it replaced a surrogate.
fn scalars_of(t: &ToUnicode, code: u64) -> Option<(String, bool)> {
    let mut out = Vec::new();
    t.text(2, code, &mut out)
        .map(|replaced| (out.into_iter().collect(), replaced))
}

/// The `what` of each warning of the map, in order (`Tally::warnings`).
fn kinds_of(t: &ToUnicode) -> Vec<&'static str> {
    const WHAT: [&str; 5] = [
        "empty destination",
        "odd length",
        "over 512 bytes",
        "past the bound",
        "undefined shape",
    ];
    t.warnings()
        .iter()
        .map(|w| {
            assert_eq!((w.code, w.object), ("pdf.gs_reading", None), "{w}");
            WHAT.into_iter()
                .find(|what| w.text.contains(what))
                .unwrap_or("?")
        })
        .collect()
}

//
//
//
//
#[test]
fn tounicode_text() {
    let s = |v: &str| Some((v.to_string(), false));
    let fffd = Some(("\u{FFFD}".to_string(), true));
    let a256 = "0041".repeat(256);
    let a257 = "0041".repeat(257);
    let big514p = format!("00410042{}00430044", "0000".repeat(253));
    // (entries, [(code, scalars)], warnings by kind)
    type Row<'a> = (String, Vec<(u64, Option<(String, bool)>)>, Vec<&'a str>);
    let rows: Vec<Row> = vec![
        // Valid destinations, no warning: §9.10.3 and its example of a pair.
        (
            format!(
                "6 beginbfchar <0001> <0041> <0002> <00660069> <0003> <D83DDE00> \
                 <0004> <0041004200430044> <0005> <{a256}> <0006> <41> endbfchar\n\
                 2 beginbfrange <0010> <0017> <00F8> <0020> <0021> [<0062> <D840DC3E>] endbfrange"
            ),
            vec![
                (1, s("A")),
                (2, s("fi")),
                (3, s("\u{1F600}")),
                (4, s("ABCD")),
                (5, s(&"A".repeat(256))),
                (6, s("A")),
                (0x10, s("\u{F8}")),
                (0x17, s("\u{FF}")),
                (0x20, s("b")),
                (0x21, s("\u{2003E}")),
                (0x18, None),
            ],
            vec![],
        ),
        // Lone surrogates: U+FFFD, reported.
        (
            "2 beginbfchar <0001> <D83D> <0002> <DE00> endbfchar".into(),
            vec![(1, fffd.clone()), (2, fffd.clone())],
            vec![],
        ),
        // Past the bound of §9.10.3: bytewise growth without carry, one warning per map.
        (
            "3 beginbfrange <0010> <0020> <00F8> <0100> <02FF> <0000> <0300> <0400> <D700> \
             endbfrange"
                .into(),
            vec![
                (0x17, s("\u{FF}")),
                (0x18, s("\u{0}")),
                (0x20, s("\u{8}")),
                (0x1FF, s("\u{FF}")),
                (0x2FF, s("\u{1FF}")),
                (0x3FF, s("\u{D7FF}")),
                (0x400, fffd.clone()),
            ],
            vec!["past the bound"],
        ),
        // D5: one empty destination drops its `bfchar` block; two bring the pairs back in line.
        (
            "3 beginbfchar <0001> <0041> <0002> <> <0003> <0043> endbfchar\n\
             1 beginbfchar <0004> <0044> endbfchar\n\
             2 beginbfchar <0011> <> <0045> <> endbfchar"
                .into(),
            vec![(1, None), (2, None), (3, None), (4, s("D")), (0x11, s("E"))],
            vec!["empty destination"],
        ),
        // D5 in `bfrange`: the block re-paired in triples from its end.
        (
            "2 beginbfrange <0001> <0002> <> <0003> <0003> <0043> endbfrange\n\
             2 beginbfrange <0011> <0011> <0041> <0012> <0012> <> endbfrange"
                .into(),
            vec![
                (1, None),
                (2, None),
                (3, s("C")),
                (0x11, None),
                (0x12, None),
            ],
            vec!["empty destination", "undefined shape"],
        ),
        // D5 in arrays: an empty element shortens the array.
        (
            "2 beginbfrange <0001> <0003> [<0041> <> <0043>] <0011> <0013> [<> <> <0043>] \
             endbfrange"
                .into(),
            vec![
                (1, s("A")),
                (2, s("C")),
                (3, None),
                (0x11, s("C")),
                (0x12, s("D")),
                (0x13, s("E")),
            ],
            vec!["empty destination", "undefined shape"],
        ),
        // Range shape without empty elements.
        (
            "4 beginbfrange <0001> <0003> [<0041>] <0011> <0012> [<0041> <0042> <0043>] \
             <0021> <0024> [<0041> <0042>] <0031> <0033> [<0041> <0042>] endbfrange"
                .into(),
            vec![
                (1, s("A")),
                (2, s("B")),
                (3, s("C")),
                (0x11, s("A")),
                (0x12, s("B")),
                (0x13, None),
                (0x21, None),
                (0x24, None),
                (0x31, s("A")),
                (0x32, s("B")),
                (0x33, None),
            ],
            vec!["undefined shape"],
        ),
        // D6 and over 512 bytes by the `txt_broken` values and m 13: a sum in `bfchar`, an OR
        // in `bfrange`, the stored size by the value, growth after the folding.
        (
            format!(
                "6 beginbfchar <0001> <01F600> <0002> <0041004243> <0003> <{a257}> \
                 <0004> <{big514p}> <0005> <00FF000000FF000000> <0006> <000000004100000000> \
                 endbfchar\n\
                 3 beginbfrange <0011> <0013> [<0041004243> <{big514p}> <{a257}>] \
                 <0021> <0022> <{big514p}> <0031> <0032> <000000004100000000> endbfrange"
            ),
            vec![
                (1, s("\u{1}\u{F600}")),
                (2, s("\u{4100}\u{4243}")),
                (3, s("\u{2080}\u{20C1}")),
                (4, s("\u{85}\u{85}")),
                (5, s("\u{FE00}\u{0}")),
                (6, s("A")),
                (0x11, s("\u{4100}\u{4243}")),
                (0x12, s("CE")),
                (0x13, s("AA")),
                (0x21, s("CE")),
                (0x22, s("CF")),
                (0x31, s("A")),
                (0x32, s("B")),
            ],
            vec!["odd length", "over 512 bytes"],
        ),
        // A one-element array over a reversed range: no entry, one entry of undefined shape.
        (
            "1 beginbfrange <0003> <0001> [<0041>] endbfrange".into(),
            vec![(1, None), (3, None)],
            vec!["undefined shape"],
        ),
    ];
    for (entries, codes, warnings) in &rows {
        let t = tounicode(entries);
        for (code, want) in codes {
            assert_eq!(&scalars_of(&t, *code), want, "code {code:#x} of {entries}");
        }
        assert_eq!(&kinds_of(&t), warnings, "{entries}");
    }
    // Each kind once per map, with the count of its entries.
    let t = tounicode(&rows[3].0);
    assert!(
        t.warnings()[0].text.contains("ToUnicode: 3 empty"),
        "{:?}",
        t.warnings()
    );
    let reversed = tounicode(&rows[rows.len() - 1].0);
    assert!(
        reversed.warnings()[0]
            .text
            .contains("ToUnicode: 1 bfrange range of undefined shape"),
        "{:?}",
        reversed.warnings()
    );
    // `get` keeps its meaning (decision 7): the other entries of a block with an empty
    // destination, the growth with carry, two bytes at most.
    assert_eq!(t.get(2, 1), Some(Some(0x41)));
    assert_eq!(t.get(2, 2), Some(None));
    assert_eq!(t.get(2, 3), Some(Some(0x43)));
    let t = tounicode(&rows[2].0);
    assert_eq!(t.get(2, 0x18), Some(Some(0x100)));
    assert_eq!(t.get(2, 0x2FF), Some(Some(0x1FF)));
    let t = tounicode(&rows[0].0);
    assert_eq!(t.get(2, 2), Some(None));
    assert_eq!(t.get(2, 0x21), Some(None));
    // A range is stored once: the weight follows the stream, not the 2²⁰ codes.
    let entries = format!(
        "1 beginbfrange <000000> <0FFFFF> <{}> endbfrange",
        "0041".repeat(256)
    );
    let t = tounicode(&entries);
    let mut out = Vec::new();
    assert_eq!(t.text(3, 0x0F_FFFF, &mut out), Some(false));
    assert_eq!(t.len(), 1 << 20);
    assert!(t.weight() < 4 * entries.len(), "{}", t.weight());
}

/// Of the 44 measured names outside Table 116, exactly the 24 gs reads as `Identity-H` are read
/// so, and none of them is predefined (so the D3 reading is the one taken); `FooBar-Baz` and
/// `Adobe-Korea1-2-V` (`cu_foo`, `cu_v`) stay unknown. Catches a list wider or narrower than the
/// measured one.
#[test]
fn unknown_names_read_as_identity_h() {
    let mut measured = Vec::new();
    for (ordering, as_identity) in [
        ("CNS1", 0..=7),
        ("GB1", 0..=5),
        ("Japan1", 0..=6),
        ("Korea1", 0..=2),
    ] {
        for n in 0..=9 {
            measured.push((format!("Adobe-{ordering}-{n}"), as_identity.contains(&n)));
        }
    }
    for name in [
        "Adobe-Identity-0",
        "Adobe-Korea1-UCS2",
        "Adobe-Japan1-UCS2",
        "Identity",
        "FooBar-Baz",
        "Adobe-Korea1-2-V",
    ] {
        measured.push((name.to_string(), false));
    }
    for (name, as_identity) in &measured {
        assert!(predefined(name.as_bytes()).is_none(), "{name}");
        assert_eq!(read_as_identity_h(name.as_bytes()), *as_identity, "{name}");
    }
    assert_eq!(measured.iter().filter(|(_, yes)| *yes).count(), 24);
}

/// A `bfrange` whose destination is a name, and a name item of a destination array, are skipped;
/// the other ranges, the other item and the `bfchar` stay, with one warning. Catches the
/// whole-map refusal and a wrong item index.
///
#[test]
fn tounicode_name_destinations_skipped() {
    let map = |range: &str| {
        load_tounicode(&body(&format!(
            "1 begincodespacerange <00> <FF> endcodespacerange\n\
             3 beginbfrange <41> <42> /foo\n<43> <44> [<0058> <0059>]\n{range}\nendbfrange\n\
             1 beginbfchar <47> <0051> endbfchar"
        )))
    };
    let t = map("<45> <46> [/x <005A>]").unwrap();
    for (code, want) in [
        (0x41, None),
        (0x42, None),
        (0x43, Some('X')),
        (0x44, Some('Y')),
        (0x45, None),
        (0x46, Some('Z')),
        (0x47, Some('Q')),
    ] {
        let mut out = Vec::new();
        let text = t
            .text(1, code, &mut out)
            .map(|_| out.into_iter().collect::<String>());
        assert_eq!(text, want.map(String::from), "text {code:02X}");
        assert_eq!(
            t.get(1, code).flatten(),
            want.map(u32::from),
            "get {code:02X}"
        );
    }
    assert_eq!(t.warnings().len(), 1, "{:?}", t.warnings());
    assert!(
        t.warnings()[0]
            .text
            .contains("bfrange destination is a name"),
        "{}",
        t.warnings()[0]
    );
}

/// An array item that is no string is skipped, a nested array as one item, and a map that breaks
/// off keeps its closed sections; one warning each. Catches a refusal of the whole map, a string
/// of a nested array taken for the next code, and an entry of the broken section kept.
///
#[test]
fn tounicode_broken_parts_skipped() {
    let char = "1 beginbfchar\n<0024> <0058>\nendbfchar\n";
    let range = |array: &str| {
        format!("{TWO}{char}1 beginbfrange\n<0025> <0026> {array}\nendbfrange\nendcmap\n")
    };
    for (name, text, second, what) in [
        (
            "tu_int",
            range("[<0059> 5]"),
            Some('Y'),
            "an item that is no",
        ),
        (
            "tu_nest",
            range("[<0059> [<005A>]]"),
            Some('Y'),
            "an item that is no",
        ),
        (
            "tu_cut",
            format!("{TWO}{char}2 beginbfchar\n<0025> <0059>\n<0026>"),
            None,
            "breaks off",
        ),
    ] {
        let t = load_tounicode(text.as_bytes()).unwrap();
        for (code, want) in [(0x24, Some('X')), (0x25, second), (0x26, None)] {
            let mut out = Vec::new();
            let found = t.text(2, code, &mut out).is_some();
            assert_eq!(out.first().copied().filter(|_| found), want, "{name} text");
            assert_eq!(t.get(2, code).flatten(), want.map(u32::from), "{name} get");
        }
        assert_eq!(t.warnings().len(), 1, "{name}: {:?}", t.warnings());
        assert!(t.warnings()[0].text.contains(what), "{}", t.warnings()[0]);
    }
}

/// The inverted map answers as [`ToUnicode::find`] for every scalar: growing ranges of one unit
/// and of a surrogate pair, from an offset inside the entry on, whose last byte wraps without a
/// carry, entries that overlap, a scalar of two codes, a destination of two scalars. Catches a
/// run past the wrap, a wrong order of codes, a surrogate as a scalar.
#[test]
fn the_inverted_map_answers_as_find() {
    let maps = [
        "2 beginbfrange <0010> <0FFF> <00F0> <0100> <01FF> <0410> endbfrange \
         3 beginbfchar <0012> <0066006C> <0200> <0041> <0201> <0041> endbfchar",
        "1 beginbfrange <0000> <FFFF> <D7F0> endbfrange 1 beginbfchar <0000> <FFFD> endbfchar",
        "1 beginbfrange <0000> <FFFF> <D83DDE00> endbfrange \
         1 beginbfrange <0000> <0005> <0041> endbfrange",
        "1 beginbfrange <00000000> <000FFFFD> <D8F0DBF0> endbfrange \
         1 beginbfrange <0000> <0001> <0061> endbfrange",
        "1 beginbfrange <00> <FF> <80> endbfrange 1 beginbfchar <0041> <D83D> endbfchar",
    ];
    for entries in maps {
        let map = load_tounicode(&body(entries)).unwrap();
        let mut steps = 0;
        let inverse = map
            .inverted(&mut |items, _| {
                steps += items;
                Ok(())
            })
            .unwrap();
        let mut found = 0;
        for c in (0..=0x2_FFFFu32).filter_map(char::from_u32) {
            let answer = map.find(c);
            found += usize::from(answer.is_some());
            assert_eq!(inverse.find(c), answer, "{entries}: U+{:04X}", u32::from(c));
        }
        assert!(found > 0 && steps > 0, "{entries}");
    }
}
