//! CMap stream bombs (brief S1-41, R13): overlapping unsorted ranges and a long string are within
//! the time limit; rectangles and `usecmap` are not expanded.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::time::{Duration, Instant};

use ifpdf_content::cmap::{MAX_RECORDS, load_stream, split};

/// Pseudo-random numbers without dependencies (LCG, as in the other bombs).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }
}

fn body(records: &str) -> Vec<u8> {
    format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         1 begincodespacerange <0000> <FFFF> endcodespacerange\n{records}\nendcmap\nend\nend\n"
    )
    .into_bytes()
}

/// The thresholds are the measurement of the first version × 3 (`measurements.md`, 'Step 2.2';
/// debug build, load 10): 0.51 s and 1.64 s. The limits bound the CPU time of the test thread
/// (`cpu_time`), not the wall clock, so that other processes loading the machine do not count
/// (brief S1-81-P3).
const OVERLAP_LIMIT: Duration = Duration::from_millis(1600);
const WIDE_LIMIT: Duration = Duration::from_secs(5);
const CHAIN_LIMIT: Duration = Duration::from_secs(5);

/// 100,000 overlapping unsorted ranges × a string of 1 million codes.
#[test]
fn overlapping_ranges_long_string() {
    let mut rng = Lcg(41);
    let mut records = String::with_capacity(100_000 * 24);
    for _ in 0..1000 {
        records.push_str("100 begincidrange\n");
        for _ in 0..100 {
            let high = rng.next() % 256;
            let lo = rng.next() % 256;
            let hi = (lo + rng.next() % 256).min(255);
            let cid = rng.next() % 60_000;
            records.push_str(&format!(
                "<{high:02X}{lo:02X}> <{high:02X}{hi:02X}> {cid}\n"
            ));
        }
        records.push_str("endcidrange\n");
    }
    let data = body(&records);
    let text: Vec<u8> = (0..2_000_000).map(|_| (rng.next() % 256) as u8).collect();
    // The least of `cpu_time::ROUNDS` samples (brief S1-106): the limit is 3 × the idle time,
    // too close for one sample on a loaded machine.
    let [spent] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let start = cpu_time::now();
        let cmap = load_stream(&data).unwrap();
        let built = cpu_time::now() - start;
        let codes = split(&cmap, &text);
        let spent = cpu_time::now() - start;
        eprintln!("parse {built:?}, total {spent:?}");
        assert_eq!(codes.len(), 1_000_000);
        spent
    });
    assert!(spent < OVERLAP_LIMIT, "{spent:?}");
}

/// Rectangles 65,536 rows wide: by enumeration, the limit is 64 of them; more is an error.
#[test]
fn wide_rectangles() {
    let mut records = String::new();
    records.push_str("1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange\n");
    for k in 0..64u32 {
        records.push_str(&format!(
            "1 begincidrange <00{k:02X}0000> <FF{k:02X}FFFF> {k} endcidrange\n"
        ));
    }
    let data = format!("begincmap\n{records}endcmap\n").into_bytes();
    let cmap = load_stream(&data).unwrap();
    let text: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
    // The least of `cpu_time::ROUNDS` samples, as in `overlapping_ranges_long_string`.
    let [spent] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, codes) = cpu_time::spent(|| split(&cmap, &text));
        assert_eq!(codes.len(), 1_000_000);
        eprintln!("scan {spent:?}");
        spent
    });
    assert!(spent < WIDE_LIMIT, "{spent:?}");
    let more = format!(
        "begincmap\n{records}1 begincidrange <00000000> <FFFFFFFF> 9 endcidrange\nendcmap\n"
    );
    assert!(load_stream(more.as_bytes()).is_err());
}

/// More body records than `MAX_RECORDS` is a parse error (a font refusal), the index is not built
/// (diff review of part 2, Zh2).
#[test]
fn too_many_records() {
    let n = MAX_RECORDS + 1;
    let mut records = String::with_capacity(n * 16 + 64);
    records.push_str("100 begincidchar\n");
    for k in 0..n {
        records.push_str(&format!("<{:04X}> {k}\n", k % 65_536));
    }
    records.push_str("endcidchar\n");
    let err = load_stream(&body(&records)).unwrap_err();
    assert!(err.text.contains("CMap entries"), "{err}");
}

/// `<00000000> <FFFFFFFF>` is one record, not 4 billion codes.
#[test]
fn whole_space_is_one_record() {
    let data = b"begincmap\n1 begincodespacerange <00000000> <FFFFFFFF> endcodespacerange\n\
                 1 begincidrange <00000000> <FFFFFFFF> 0 endcidrange\nendcmap\n";
    let cmap = load_stream(data).unwrap();
    assert_eq!(cmap.counts(), (1, 0));
    assert_eq!(split(&cmap, &[0, 0, 1, 2]), [(258, 4)]);
}

/// The first access to the blob (B3 of the brief): unpacking all 141 CMaps and parsing one: once
/// per process; the second access is the same `Arc` from the cache. The time is printed
/// (`measurements.md`, 'Step 2.5'; release: `cargo test --release -p ifpdf-content --test
/// cmap_bombs first_access -- --nocapture`).
#[test]
fn first_access() {
    use ifpdf_content::cmap::load_predefined;
    let start = Instant::now();
    let first = load_predefined("UniJIS-UTF16-H").unwrap().unwrap();
    let spent = start.elapsed();
    let start = Instant::now();
    let again = load_predefined("UniJIS-UTF16-H").unwrap().unwrap();
    let cached = start.elapsed();
    let start = Instant::now();
    let other = load_predefined("90ms-RKSJ-V").unwrap().unwrap();
    let next = start.elapsed();
    eprintln!("first {spent:?}, from the cache {cached:?}, another CMap {next:?}");
    assert!(std::sync::Arc::ptr_eq(&first, &again));
    assert_eq!(other.wmode(), 1);
}

/// The `/ToUnicode` of the CID substitution (brief S1-41, R7): `bfchar` and `bfrange` (a string and
/// an array) give the same code mapping; 1–2 bytes are Unicode, longer is not; a repeat is a later
/// entry.
#[test]
fn tounicode_entries() {
    let body = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
        3 beginbfchar <0001> <0041> <0002> <41> <0003> <D83CDD00> endbfchar\n\
        2 beginbfrange <0010> <0012> <0061> <0020> <0021> [<0062> <00630064>] endbfrange\n\
        1 beginbfchar <0011> <0078> endbfchar\nendcmap\n";
    let t = ifpdf_content::cmap::load_tounicode(body).unwrap();
    assert_eq!(t.get(2, 1), Some(Some(0x41)));
    assert_eq!(t.get(2, 1), t.get(2, 2));
    assert_eq!(t.get(2, 3), Some(None));
    assert_eq!(t.get(2, 0x10), Some(Some(0x61)));
    assert_eq!(t.get(2, 0x11), Some(Some(0x78)));
    assert_eq!(t.get(2, 0x12), Some(Some(0x63)));
    assert_eq!(t.get(2, 0x20), Some(Some(0x62)));
    assert_eq!(t.get(2, 0x21), Some(None));
    assert_eq!(t.get(2, 0x13), None);
    assert_eq!(t.get(1, 1), None);
}

/// A `bfrange` range wider than the record limit is an error, not 2³² records (R13).
#[test]
fn tounicode_range_bomb() {
    let body = b"begincmap 1 beginbfrange <00000000> <FFFFFFFF> <0041> endbfrange endcmap";
    assert!(ifpdf_content::cmap::load_tounicode(body).is_err());
}

/// A code of 1 MB named by a warning, then 200,000 empty sections: the warning is not copied per
/// section, and names at most 8 bytes of the code.
#[test]
fn tounicode_long_code_many_sections() {
    let mut body = b"begincmap 1 beginbfchar <".to_vec();
    body.resize(body.len() + 2_000_000, b'4');
    body.extend_from_slice(b"> <> endbfchar\n");
    body.extend_from_slice(&b"beginbfchar endbfchar\n".repeat(200_000));
    body.extend_from_slice(b"endcmap");
    let (spent, map) = cpu_time::spent(|| ifpdf_content::cmap::load_tounicode(&body).unwrap());
    assert!(spent < OVERLAP_LIMIT, "{spent:?}");
    let sizes: Vec<_> = map.warnings().iter().map(|w| w.text.len()).collect();
    assert!(matches!(sizes[..], [size] if size < 1000), "{sizes:?}");
}

/// A chain of 128 `/UseCMap` streams and a string of 1 million codes that none of them maps: every
/// code walks the whole chain.
#[test]
fn long_chain_long_string() {
    let map = |base: &str| {
        let body = "begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange \
                    1 begincidchar <0000> 1 endcidchar endcmap";
        common::stream(format!("/Type /CMap {base}").as_bytes(), body.as_bytes())
    };
    let bases = (41..169).map(|base| map(&format!("/UseCMap {base} 0 R")));
    let streams: Vec<_> = (40..).zip(bases.chain([map("")])).collect();
    let content = format!("BT /F 10 Tf <{}> Tj ET", "4142".repeat(1_000_000));
    let page = common::Page::new(content.as_bytes(), b"<</Font <</F 14 0 R>>>>")
        .obj(14, b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding 40 0 R /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /DW 1000>>]>>")
        .objs(&streams)
        .bytes();
    let (spent, (_, sink)) = cpu_time::spent(|| common::run(&page));
    eprintln!("chain {spent:?}");
    assert_eq!(sink.glyphs.len(), 1_000_000);
    assert!(sink.glyphs.iter().all(|glyph| glyph.0 == 0));
    assert!(spent < CHAIN_LIMIT, "{spent:?}");
}

/// The entries of a CMap stream are held while its bases are read: a `/UseCMap` cycle of 20 streams
/// of 10,000 entries each meets `Limits::held` before the cycle is found, one of 2 is a refused font.
/// Catches the entries counted only once a CMap is built, which a refused one never is.
#[test]
fn chain_entries_are_held_while_the_bases_are_read() {
    let chars: String = (0..10_000).map(|k| format!("<{k:04X}> {k} ")).collect();
    let records = body(&format!("10000 begincidchar {chars} endcidchar"));
    let run = |streams: u32| {
        let map = |object: u32| {
            let base = 40 + (object - 39) % streams;
            let dict = format!("/Type /CMap /UseCMap {base} 0 R");
            (object, common::stream(dict.as_bytes(), &records))
        };
        let streams: Vec<_> = (40..40 + streams).map(map).collect();
        let page = common::Page::new(b"BT /F 10 Tf <4142> Tj ET", b"<</Font <</F 14 0 R>>>>")
            .obj(14, b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding 40 0 R /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /DW 1000>>]>>")
            .objs(&streams)
            .bytes();
        let mut options = ifpdf_content::Options::default();
        options.limits.held = 4 << 20;
        common::run_with(&page, options, &mut Default::default())
    };
    run(2).unwrap();
    let error = run(20).unwrap_err();
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit, "{error}");
}
