//! A6: limits and bombs (decisions 10–12). The tests are `#[ignore]`: `cargo test --release -p
//! ifpdf-content --test bombs -- --ignored`. The check is by `spent` and `Limit`; the peak RSS is
//! measured on the test binary under `/usr/bin/time -l`. A few tests carry no attribute and run
//! in every `cargo test`.
//!
//!
//!
//! The check of the memory estimate against what was really allocated: the counting allocator of
//! this binary measures the peak of what is allocated during a page run, and every run checks `peak
//! ≤ K × (Spent::memory + Spent::decoded + file size)
//! + C`. A bomb that holds memory outside the estimate fails by itself. The tests go one at a time
//! (`serial`): the counter is shared by the process.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
#[path = "bombs/memory.rs"]
mod memory;

use std::collections::BTreeMap;

use common::*;
use ifpdf_content::{Interpreter, NoSink, Options, Outcome};
use ifpdf_model::{Bytes, Category, Document, Error, ErrorKind, Limits};
use memory::*;

fn document(bytes: Vec<u8>, limits: Limits) -> Document {
    Document::open(Bytes::from(bytes), &limits).expect("the file opens")
}

/// `run` (without a sink) and `inks` of the first page, each with the memory check.
fn both(bytes: &[u8], limits: Limits) -> (Result<Outcome, Error>, Result<Outcome, Error>) {
    let doc = document(bytes.to_vec(), limits);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let run = measured(&page, &interpreter, bytes.len(), false);
    let inks = measured(&page, &interpreter, bytes.len(), true);
    (run, inks)
}

fn run_page(bytes: &[u8]) -> Result<Outcome, Error> {
    both_run(bytes, Limits::default())
}

fn both_run(bytes: &[u8], limits: Limits) -> Result<Outcome, Error> {
    let doc = document(bytes.to_vec(), limits);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    measured(&page, &interpreter, bytes.len(), false)
}

fn limit_kind(result: &Result<Outcome, Error>, text: &str) {
    match result {
        Err(error) => {
            assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
            assert!(error.message.contains(text), "{error:?}");
        }
        Ok(outcome) => panic!(
            "expected Limit '{text}', the outcome is Ok: {:?}",
            outcome.spent
        ),
    }
}

fn repeat(piece: &str, times: usize) -> Vec<u8> {
    piece.repeat(times).into_bytes()
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const HELVETICA: &[u8] = b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>";

// ---- elements ----

/// The `/Resources` holder is its own object, the categories are shared objects of ~1 million
/// elements; the content takes one resource from each.
fn shared_holder(count: usize) -> Vec<u8> {
    let big = format!("[{}]", "0 ".repeat(999_000));
    let categories: [(&str, &str, &str); 5] = [
        ("ColorSpace", "/A /DeviceGray", "/A cs "),
        ("ExtGState", "/A <</LW 1>>", "/A gs "),
        (
            "Shading",
            "/A <</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
            "q 0 0 1 1 re W n /A sh Q ",
        ),
        ("XObject", "/A 40 0 R", "/A Do "),
        (
            "Font",
            "/A <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>",
            "BT /A 1 Tf ET ",
        ),
    ];
    let mut holder = String::from("<<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"30 0 R");
    for (index, (category, entry, use_it)) in categories.iter().take(count).enumerate() {
        let number = 31 + index as u32;
        holder.push_str(&format!("/{category} {number} 0 R "));
        content.push_str(use_it);
        page = page.obj(number, format!("<<{entry} /Z {big}>>").as_bytes());
    }
    holder.push_str(">>");
    page.content = vec![content.into_bytes()];
    page.obj(30, holder.as_bytes())
        .obj(40, &form(b"0 g", Some(b"<<>>"), b""))
        .bytes()
}

#[test]
#[ignore]
fn shared_holder_bomb_five_objects() {
    let _serial = serial();
    let bytes = shared_holder(5);
    limit_kind(
        &both_run(&bytes, Limits::default()),
        "elements of read objects",
    );
    let no_cache = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    limit_kind(&both_run(&bytes, no_cache), "elements of read objects");
}

#[test]
#[ignore]
fn shared_holder_bomb_three_objects() {
    let _serial = serial();
    let bytes = shared_holder(3);
    let cached = both_run(&bytes, Limits::default()).expect("three objects — Ok");
    let no_cache = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let uncached = both_run(&bytes, no_cache).expect("without cache — Ok");
    assert_eq!(cached.spent.items, uncached.spent.items);
    assert!(cached.spent.items > 3 * 999_000, "{:?}", cached.spent);
}

// ---- operators and nesting ----

/// A form of 1,000 operators, `Do` × 1,000,000.
#[test]
#[ignore]
fn form_called_a_million_times() {
    let _serial = serial();
    let page = Page::new(&repeat("/F Do\n", 1_000_000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&repeat("0 g\n", 1000), Some(b"<<>>"), b""));
    let (run, inks) = both(&page.bytes(), Limits::default());
    limit_kind(&run, "page operator limit exceeded");
    assert_eq!(inks.expect("inks — Ok").spent.operators, 1_001_000);
}

/// A fan: a form calls the next one twice, 40 levels.
#[test]
#[ignore]
fn fan_of_forty_levels() {
    let _serial = serial();
    let mut page = Page::new(b"/F0 Do", b"<</XObject <</F0 100 0 R>>>>");
    for level in 0..40u32 {
        let body = if level + 1 < 40 {
            b"/N Do /N Do".to_vec()
        } else {
            b"0 g 0 0 1 1 re f".to_vec()
        };
        let resources = format!("<</XObject <</N {} 0 R>>>>", 101 + level).into_bytes();
        page = page.obj(100 + level, &form(&body, Some(&resources), b""));
    }
    let (run, inks) = both(&page.bytes(), Limits::default());
    limit_kind(&run, "page work limit exceeded");
    let inks = inks.expect("inks — Ok");
    assert!(inks.spent.operators < 200, "{:?}", inks.spent);
}

fn chain(length: u32) -> Vec<u8> {
    let mut page = Page::new(b"/F Do", b"<</XObject <</F 100 0 R>>>>");
    for index in 0..length {
        let (body, resources) = if index + 1 < length {
            (
                b"/F Do".to_vec(),
                format!("<</XObject <</F {} 0 R>>>>", 101 + index).into_bytes(),
            )
        } else {
            (b"0 g 0 0 1 1 re f".to_vec(), b"<<>>".to_vec())
        };
        page = page.obj(100 + index, &form(&body, Some(&resources), b""));
    }
    page.bytes()
}

#[test]
#[ignore]
fn chains_of_600_and_1100_forms() {
    let _serial = serial();
    let outcome = run_page(&chain(600)).expect("600 — Ok");
    assert!(has(&outcome, "pdf.gs_limit", "form nesting"));
    limit_kind(&run_page(&chain(1100)), "nesting limit exceeded");
}

#[test]
#[ignore]
fn saves_and_marks_200000() {
    let _serial = serial();
    limit_kind(
        &run_page(&Page::new(&repeat("q ", 200_000), b"<<>>").bytes()),
        "q",
    );
    limit_kind(
        &run_page(&Page::new(&repeat("/T <<>> BDC ", 200_000), b"<<>>").bytes()),
        "BMC/BDC",
    );
}

/// 10,000,000 numbers before `re`: the stack is the last 128, class 2.
#[test]
#[ignore]
fn ten_million_numbers_before_re() {
    let _serial = serial();
    let content = cat(&[&repeat("1 ", 10_000_000), b"0 0 1 1 re f"]);
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    assert!(has(&outcome, "pdf.content", "more than 128 operands"));
}

/// `gs` operators in one text object, `/N` (`TK false`) and `/Y` (`TK true`) alternating.
/// `TK` keeps its `BT` value, true (ISO 32000-2 §9.3.8), so each `/N` is counted and no `/Y`
/// is; the warnings do not grow with the number of operators.
#[test]
#[ignore]
fn tk_gs_100000_in_one_text_object() {
    let _serial = serial();
    let page = |pairs: usize| {
        Page::new(
            &cat(&[b"BT ", &repeat("/N gs /Y gs ", pairs), b"ET"]),
            b"<</ExtGState <</N <</TK false>> /Y <</TK true>>>>>>",
        )
        .bytes()
    };
    let large = run_page(&page(50_000)).expect("100 000 gs: Ok");
    assert_eq!(large.tk_in_text, 50_000);
    let small = run_page(&page(50)).expect("100 gs: Ok");
    assert_eq!(small.tk_in_text, 50);
    assert_eq!(
        large.warnings.len(),
        small.warnings.len(),
        "warnings grow with the number of gs"
    );
}

// ---- decompression ----

/// A zlib stream of `1 + 258 · matches` zeros: the literal 0 and repeats of length 258 at distance
/// 1 with fixed Huffman codes (RFC 1951, §3.2.6), adler32 (RFC 1950).
fn zlib_zeros(matches: usize) -> (Vec<u8>, u64) {
    struct Bits {
        out: Vec<u8>,
        acc: u64,
        count: u32,
    }
    impl Bits {
        fn put(&mut self, value: u64, width: u32) {
            self.acc |= value << self.count;
            self.count += width;
            while self.count >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.count -= 8;
            }
        }
        /// A Huffman code, most significant bit first.
        fn code(&mut self, code: u64, width: u32) {
            let mut reversed = 0;
            for bit in 0..width {
                reversed |= ((code >> bit) & 1) << (width - 1 - bit);
            }
            self.put(reversed, width);
        }
    }
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        count: 0,
    };
    bits.put(1, 1); // BFINAL
    bits.put(1, 2); // BTYPE = 01, fixed codes
    bits.code(0x30, 8); // literal 0
    for _ in 0..matches {
        bits.code(0xC5, 8); // length 258 is symbol 285
        bits.code(0, 5); // distance 1 is code 0
    }
    bits.code(0, 7); // end of block is symbol 256
    if bits.count > 0 {
        bits.put(0, 8 - bits.count);
    }
    let total = 1 + 258 * matches as u64;
    let adler = ((total % 65_521) << 16) | 1;
    bits.out.extend_from_slice(&(adler as u32).to_be_bytes());
    (bits.out, total)
}

#[test]
#[ignore]
fn flate_gibibyte_of_zeros() {
    let _serial = serial();
    let (data, total) = zlib_zeros(4_161_790);
    assert!(total >= (1 << 30) - 258);
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    objects.insert(
        3,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents 4 0 R>>"
            .to_vec(),
    );
    objects.insert(4, stream(b"/Filter /FlateDecode", &data));
    limit_kind(
        &run_page(&build(&objects, b"")),
        "page decompression limit exceeded",
    );
}

/// One part of 1 MiB, 300 times in `/Contents`: a join of 300 MiB beyond the decompression
/// limit.
#[test]
#[ignore]
fn contents_part_repeated_300_times() {
    let _serial = serial();
    let mut part = b"%".to_vec();
    part.extend(std::iter::repeat_n(b'x', (1 << 20) - 2));
    part.push(b'\n');
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    let refs = vec!["5 0 R"; 300].join(" ");
    objects.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents [{refs}]>>"
        )
        .into_bytes(),
    );
    objects.insert(5, stream(b"", &part));
    limit_kind(
        &run_page(&build(&objects, b"")),
        "joining the /Contents parts",
    );
}

// ---- visible ----

const OCPROPS: &[u8] = b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>";

fn ocgs_array() -> Vec<u8> {
    format!("[{}]", "20 0 R ".repeat(999_000)).into_bytes()
}

/// An OCMD with `/OCGs` of 999,000 references, `BDC` with it × 100,000: the weight of `/OCGs` once.
#[test]
#[ignore]
fn ocmd_shared_by_reference() {
    let _serial = serial();
    let page = Page::new(
        &repeat("/OC /m BDC EMC ", 100_000),
        b"<</Properties <</m 21 0 R>>>>",
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .obj(21, b"<</Type /OCMD /OCGs 22 0 R /P /AnyOn>>")
    .obj(22, &ocgs_array())
    .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.items < 2 * 999_000, "{:?}", outcome.spent);
    assert!(outcome.spent.items > 999_000, "{:?}", outcome.spent);
}

/// 99,000 different OCMDs with a shared `/OCGs`, `BDC` with each: the weight of `/OCGs` once.
#[test]
#[ignore]
fn many_ocmds_share_one_ocgs() {
    let _serial = serial();
    let count = 99_000u32;
    let mut properties = String::from("<</Properties <<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"");
    for index in 0..count {
        properties.push_str(&format!("/m{index} {} 0 R ", 100 + index));
        content.push_str(&format!("/OC /m{index} BDC EMC "));
        page = page.obj(100 + index, b"<</Type /OCMD /OCGs 22 0 R /P /AnyOn>>");
    }
    properties.push_str(">>>>");
    page.content = vec![content.into_bytes()];
    page.resources = properties.into_bytes();
    let page = page
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .obj(22, &ocgs_array())
        .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.items < 2 * 999_000, "{:?}", outcome.spent);
}

/// A direct OCMD in `/Properties` with a direct `/OCGs` of 999,000 references, `BDC` × 100,000.
#[test]
#[ignore]
fn direct_ocmd_in_properties() {
    let _serial = serial();
    let properties = b"<</Properties 23 0 R>>";
    let holder = cat(&[
        b"<</m <</Type /OCMD /P /AnyOn /OCGs ",
        &ocgs_array(),
        b">>>>",
    ]);
    let page = Page::new(&repeat("/OC /m BDC EMC ", 100_000), properties)
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .obj(23, &holder)
        .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    // The holder weight (the touch) and the `/OCGs` weight at a miss: once each, not × 100,000.
    assert!(outcome.spent.items < 3 * 999_000, "{:?}", outcome.spent);
}

/// A form with a direct OCMD in `/OC` (`/OCGs` of 999,000 references), `Do` × 100,000: the `/OC`
/// value is not copied at every `Do`.
#[test]
#[ignore]
fn form_with_direct_ocmd_called_many_times() {
    let _serial = serial();
    let extra = cat(&[b" /OC <</Type /OCMD /P /AnyOn /OCGs ", &ocgs_array(), b">>"]);
    let page = Page::new(&repeat("/F Do ", 100_000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(b"0 g 0 0 1 1 re f", Some(b"<<>>"), &extra))
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .catalog_extra(OCPROPS);
    let outcome = run_page(&page.bytes()).expect("Ok");
    // The form weight (the touch) and the `/OCGs` weight at a miss: once each.
    assert!(outcome.spent.items < 3 * 999_000, "{:?}", outcome.spent);
}

// ---- state ----

/// A dash of 999,999 numbers, then `q` × 100,000: the dash is shared, not copied.
#[test]
#[ignore]
fn long_dash_then_saves() {
    let _serial = serial();
    let content = cat(&[
        b"[",
        &repeat("1 ", 999_999),
        b"] 0 d ",
        &repeat("q ", 100_000),
        &repeat("Q ", 100_000),
    ]);
    run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
}

/// `re W n` × 1,000,000, then `q Q` × 1,000,000; the same with `q W n Q`.
#[test]
#[ignore]
fn million_clips_and_saves() {
    let _serial = serial();
    let content = cat(&[
        &repeat("0 0 1 1 re W n ", 1_000_000),
        &repeat("q Q ", 1_000_000),
    ]);
    run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    let content = repeat("q 0 0 1 1 re W n Q ", 1_000_000);
    run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
}

#[test]
#[ignore]
fn tj_with_two_million_elements() {
    let _serial = serial();
    let content = cat(&[b"BT /F 1 Tf [", &repeat("(A) ", 2_000_000), b"] TJ ET"]);
    let resources = cat(&[b"<</Font <</F ", HELVETICA, b">>>>"]);
    // Flate-compressed: the file is small, and the memory check sees the temporary parse of the
    // failed array (re-check).
    limit_kind(&run_page(&flate_page(&content, &resources).bytes()), "");
}

/// A page whose content is Flate-compressed.
fn flate_page(content: &[u8], resources: &[u8]) -> Page {
    Page::new(b"", resources).obj(
        4,
        &stream(b"/Filter /FlateDecode", &ifpdf_cos::testing::zlib(content)),
    )
}

#[test]
#[ignore]
fn path_of_two_to_the_23_segments() {
    let _serial = serial();
    let content = cat(&[b"0 0 m ", &repeat("1 1 l ", 1 << 23), b"f"]);
    limit_kind(
        &run_page(&Page::new(&content, b"<<>>").bytes()),
        "segment limit",
    );
}

/// `(` 100 MB `) Tj` at `0 Tr` and `7 Tr`: `Ok` or `Limit`. The file is built without extra copies:
/// the peak RSS is the interpreter's, not the builder's.
#[test]
#[ignore]
fn hundred_megabyte_string() {
    let _serial = serial();
    for mode in ["0", "7"] {
        let head = format!("BT /F 1 Tf {mode} Tr (");
        let tail = b") Tj ET";
        let length = head.len() + 100_000_000 + tail.len();
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        let objects: [&[u8]; 3] = [
            b"<</Type /Catalog /Pages 2 0 R>>",
            b"<</Type /Pages /Kids [3 0 R] /Count 1>>",
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>> /Contents 4 0 R>>",
        ];
        for (index, body) in objects.iter().enumerate() {
            offsets.push(file.len());
            file.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            file.extend_from_slice(body);
            file.extend_from_slice(b"\nendobj\n");
        }
        offsets.push(file.len());
        file.reserve(length + 200);
        file.extend_from_slice(format!("4 0 obj\n<</Length {length}>>stream\n{head}").as_bytes());
        file.resize(file.len() + 100_000_000, b'A');
        file.extend_from_slice(tail);
        file.extend_from_slice(b"\nendstream\nendobj\n");
        let xref = file.len();
        file.extend_from_slice(b"xref\n0 5\n0000000000 65535 f\r\n");
        for offset in offsets {
            file.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        file.extend_from_slice(
            format!("trailer\n<</Size 5 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        let size = file.len();
        let doc = document(file, Limits::default());
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("and")
            .value;
        let page = doc.page(1).expect("page").expect("page");
        match measured(&page, &interpreter, size, false) {
            Ok(outcome) => eprintln!("Tr {mode}: Ok, {:?}", outcome.spent),
            Err(error) => {
                assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
                eprintln!("Tr {mode}: Limit — {}", error.message);
            }
        }
    }
}

/// A text clip of exactly the segment limit (2^20 glyphs, `Limits::segments` by default after the
/// re-check, N5), then `ET`: the clip node is assembled whole.
#[test]
#[ignore]
fn text_clip_at_the_segment_limit() {
    let _serial = serial();
    let resources = cat(&[b"<</Font <</F ", HELVETICA, b">>>>"]);
    let mut content = b"BT /F 1 Tf 7 Tr (".to_vec();
    content.resize(
        content.len() + ifpdf_content::Limits::default().segments,
        b'A',
    );
    content.extend_from_slice(b") Tj ET");
    let outcome = run_page(&Page::new(&content, &resources).bytes()).expect("Ok");
    assert_eq!(
        outcome.spent.segments,
        ifpdf_content::Limits::default().segments
    );
}

/// A Type0 with `/W` of 100,000 elements, `Tj` × 10,000: the weight of `/W` is counted once.
#[test]
#[ignore]
fn type0_with_large_w() {
    let _serial = serial();
    let font = b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /DW 1000 /W 50 0 R>>]>>";
    let w = format!("[0 [{}]]", "500 ".repeat(99_996)).into_bytes();
    let content = cat(&[b"BT /F 1 Tf ", &repeat("<0001> Tj ", 10_000), b"ET"]);
    let page = Page::new(&content, b"<</Font <</F 14 0 R>>>>")
        .obj(14, font)
        .obj(50, &w);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.items < 2 * 100_000, "{:?}", outcome.spent);
    assert!(outcome.spent.items > 99_996, "{:?}", outcome.spent);
}

/// 20,000 pages with a shared font dictionary whose name is 5 MB: the names of the outcomes share
/// one copy; the run time of all pages goes to stderr.
#[test]
#[ignore]
fn font_entries_on_twenty_thousand_pages() {
    let _serial = serial();
    let pages = 20_000u32;
    let name = "N".repeat(5_000_000);
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    let kids: Vec<String> = (0..pages)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{}] /Count {pages}>>", kids.join(" ")).into_bytes(),
    );
    objects.insert(5, stream(b"", b"/CSA cs 1 scn 0 0 1 1 re f"));
    objects.insert(6, format!("<</{name} 7 0 R>>").into_bytes());
    objects.insert(7, HELVETICA.to_vec());
    objects.insert(
        8,
        cat(&[
            b"<</Font 6 0 R /ColorSpace <</CSA ",
            &sep("SpotA", "0 1 0 0"),
            b">>>>",
        ]),
    );
    for index in 0..pages {
        objects.insert(
            100 + index,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources 8 0 R /Contents 5 0 R>>"
                .to_vec(),
        );
    }
    let file = build(&objects, b"");
    let size = file.len();
    let doc = document(file, Limits::default());
    let first = doc.page(1).expect("1").expect("1");
    let last = doc.page(pages as usize).expect("n").expect("n");
    let a = first
        .resources()
        .entries(Category::Font)
        .expect("entries")
        .value;
    let b = last
        .resources()
        .entries(Category::Font)
        .expect("entries")
        .value;
    assert!(a[0].0.shares(&b[0].0), "the names share one copy");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("and")
        .value;
    let started = std::time::Instant::now();
    for number in 1..=pages as usize {
        let page = doc.page(number).expect("page").expect("page");
        let outcome = measured(&page, &interpreter, size, true).expect("Ok");
        assert_eq!(outcome.inks.spots.len(), 1);
    }
    eprintln!(
        "font_entries_on_twenty_thousand_pages: {} pages in {:.2} s",
        pages,
        started.elapsed().as_secs_f64()
    );
}

/// A pattern whose cell draws with itself; a Type 3 glyph that shows itself.
#[test]
#[ignore]
fn self_referencing_pattern_and_glyph() {
    let _serial = serial();
    let page = Page::new(
        b"/Pattern cs /P1 scn 0 0 10 10 re f",
        b"<</Pattern <</P1 12 0 R>>>>",
    )
    .obj(
        12,
        &stream(
            b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <</Pattern <</P1 12 0 R>>>>",
            b"/Pattern cs /P1 scn 0 0 5 5 re f",
        ),
    );
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(
        has(&outcome, "pdf.gs_repair", "pattern loop"),
        "{:?}",
        outcome.repairs
    );
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <</Font <</T 14 0 R>>>>>>";
    let page = Page::new(b"BT /T 10 Tf (A) Tj ET", b"<</Font <</T 14 0 R>>>>")
        .obj(14, font)
        .obj(15, &stream(b"", b"1000 0 d0 BT /T 10 Tf (A) Tj ET"));
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(
        has(&outcome, "pdf.gs_repair", "glyph loop"),
        "{:?}",
        outcome.repairs
    );
}

/// An inline image without a filter `W 1000000 H 1000000`: a repair by length, the data is not
/// allocated.
#[test]
#[ignore]
fn inline_image_of_a_terapixel() {
    let _serial = serial();
    let content = b"q BI /W 1000000 /H 1000000 /BPC 8 /CS /G ID \x00\x80 EI Q";
    let outcome = run_page(&Page::new(content, b"<<>>").bytes()).expect("Ok");
    assert!(
        has(&outcome, "pdf.gs_repair", "W·H"),
        "{:?}",
        outcome.repairs
    );
}

//

/// 1,000,000 different unknown operators: the entries are not more than `Limits::warnings` and one
/// summary.
#[test]
#[ignore]
fn million_distinct_unknown_operators() {
    let _serial = serial();
    let mut content = Vec::new();
    for index in 0..1_000_000 {
        content.extend_from_slice(format!("x{index} ").as_bytes());
    }
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    assert_eq!(outcome.repairs.len(), 4096 + 1);
    assert!(
        outcome
            .repairs
            .last()
            .expect("summary")
            .text
            .ends_with(": 995904")
    );
}

/// A form with a 10 MB comment, `Do` × 100,000: a repeat costs by size: `Limit` of bytes.
#[test]
#[ignore]
fn ten_megabyte_form_called_many_times() {
    let _serial = serial();
    let mut body = b"%".to_vec();
    body.extend(std::iter::repeat_n(b'x', 10_000_000));
    body.extend_from_slice(b"\n0 g");
    let page = Page::new(&repeat("/F Do ", 100_000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&body, Some(b"<<>>"), b""));
    let started = std::time::Instant::now();
    limit_kind(&run_page(&page.bytes()), "lexer byte limit");
    eprintln!(
        "ten_megabyte_form_called_many_times: {:.2} s",
        started.elapsed().as_secs_f64()
    );
}

/// A form with `(` 1 MB `) Tj` at `3 Tr`, `Do` × 1,000: `Limit` of glyphs.
#[test]
#[ignore]
fn megabyte_string_form_called_many_times() {
    let _serial = serial();
    let mut body = b"BT /F 1 Tf 3 Tr (".to_vec();
    body.extend(std::iter::repeat_n(b'A', 1_000_000));
    body.extend_from_slice(b") Tj ET");
    let form_resources = cat(&[b"<</Font <</F ", HELVETICA, b">>>>"]);
    let page = Page::new(&repeat("/F Do ", 1000), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&body, Some(&form_resources), b""));
    limit_kind(&run_page(&page.bytes()), "page glyph limit exceeded");
}

/// A chain of 1,000 forms, the inner one with 10,000 different names that exist nowhere: the probes
/// of the calling streams are counted as operators, the outcome is finite.
#[test]
#[ignore]
fn missing_names_under_a_deep_chain() {
    let _serial = serial();
    let depth = 1000u32;
    let mut inner = String::new();
    for index in 0..10_000 {
        inner.push_str(&format!("/X{index} cs "));
    }
    let mut page = Page::new(b"/F Do", b"<</XObject <</F 100 0 R>>>>");
    for index in 0..depth {
        let (body, resources) = if index + 1 < depth {
            (
                b"/F Do".to_vec(),
                format!("<</XObject <</F {} 0 R>>>>", 101 + index).into_bytes(),
            )
        } else {
            (inner.clone().into_bytes(), b"<<>>".to_vec())
        };
        page = page.obj(100 + index, &form(&body, Some(&resources), b""));
    }
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(
        outcome.spent.operators >= 10_000 * u64::from(depth - 1),
        "{:?}",
        outcome.spent
    );
}

//

/// The run time in seconds.
fn timed<T>(label: &str, work: impl FnOnce() -> T) -> (T, f64) {
    let started = std::time::Instant::now();
    let result = work();
    let seconds = started.elapsed().as_secs_f64();
    eprintln!("{label}: {seconds:.2} s");
    (result, seconds)
}

const MIB: usize = 1024 * 1024;

const TINT: &[u8] = b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";

/// DeviceN from `names` (object 7) with a tint function (object 8).
fn devn(names: &[u8], attributes: &[u8]) -> Vec<u8> {
    cat(&[
        b"[/DeviceN [",
        names,
        b"] /DeviceCMYK 8 0 R",
        attributes,
        b"]",
    ])
}

fn distinct(count: usize) -> Vec<u8> {
    (0..count)
        .map(|index| format!("/S{index:07} "))
        .collect::<String>()
        .into_bytes()
}

/// Item 1: `/BM` of 999,990 names, then `q` × 99,999, `q Q` × 100,000 and `Do` × 10,000: the array
/// is one `Arc` per ExtGState (before the fix: `q` × 40 took 2.0 GB, `q Q` 10 ms).
#[test]
#[ignore]
fn review_blend_array_with_saves_and_forms() {
    let _serial = serial();
    let blend = cat(&[b"<</BM [", &repeat("/Multiply ", 999_990), b"]>>"]);
    let content = cat(&[
        b"/G gs ",
        &repeat("q ", 99_999),
        &repeat("Q ", 99_999),
        &repeat("q Q ", 100_000),
        &repeat("/F Do ", 10_000),
    ]);
    let page = Page::new(
        &content,
        b"<</ExtGState <</G 7 0 R>> /XObject <</F 5 0 R>>>>",
    )
    .obj(7, &blend)
    .obj(5, &form(b"", Some(b"<<>>"), b""));
    let (outcome, seconds) = timed("review_blend", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    assert!(outcome.spent.held < 64 * MIB, "{:?}", outcome.spent);
    assert!(seconds < 10.0);
}

/// Item 4: DeviceN of 100,000 different names, `cs` × 5,000: the spot colourants are at parse time,
/// the repeat of the registration is by memory (before the fix: one `cs` took 6.45 s).
#[test]
#[ignore]
fn review_device_n_distinct_names() {
    let _serial = serial();
    let page = Page::new(&repeat("/CS0 cs ", 5000), b"<</ColorSpace <</CS0 7 0 R>>>>")
        .obj(7, &devn(&distinct(100_000), b""))
        .obj(8, TINT);
    let (outcome, seconds) = timed("review_device_n_distinct", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 100_000);
    assert!(seconds < 3.0);
}

/// Item 4: DeviceN of 100,000 equal names, (`cs q`) × 2,000: the initial colour is one `Arc` per
/// space (before the fix: 1.55 GB).
#[test]
#[ignore]
fn review_device_n_initial_under_saves() {
    let _serial = serial();
    let page = Page::new(
        &repeat("/CS0 cs q ", 2000),
        b"<</ColorSpace <</CS0 7 0 R>>>>",
    )
    .obj(7, &devn(&repeat("/S ", 100_000), b""))
    .obj(8, TINT);
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 1);
    assert!(outcome.spent.held < 16 * MIB, "{:?}", outcome.spent);
}

/// `count` forms with their own `/Resources` and a shared ExtGState 7 (`ext`), each does `/G gs`.
fn forms_sharing_extgstate(count: usize, ext: &[u8]) -> Vec<u8> {
    let mut xobjects = String::from("<</XObject <<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"").obj(7, ext);
    for index in 0..count {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        content.push_str(&format!("/F{index} Do "));
        page = page.obj(
            100 + index as u32,
            &form(b"/G gs", Some(b"<</ExtGState <</G 7 0 R>>>>"), b""),
        );
    }
    xobjects.push_str(">>>>");
    page.content = vec![content.into_bytes()];
    page.resources = xobjects.into_bytes();
    page.bytes()
}

/// Item 3: 200 forms with a shared ExtGState `/D` of 999,990 numbers: one parse (before the fix:
/// 1.63 GB in `run` and in `inks`).
#[test]
#[ignore]
fn review_forms_share_extgstate_dash() {
    let _serial = serial();
    let dash = cat(&[b"<</D [[", &repeat("1 ", 999_990), b"] 0]>>"]);
    let (run, inks) = both(
        &forms_sharing_extgstate(200, &dash),
        ifpdf_model::Limits::default(),
    );
    for outcome in [run.expect("run — Ok"), inks.expect("inks — Ok")] {
        assert!(outcome.spent.held < 32 * MIB, "{:?}", outcome.spent);
    }
}

/// Item 3: 20 forms with a shared ExtGState `/BM` of 999,990 names (before the fix: 1.05 GB).
#[test]
#[ignore]
fn review_forms_share_extgstate_blend() {
    let _serial = serial();
    let blend = cat(&[b"<</BM [", &repeat("/Multiply ", 999_990), b"]>>"]);
    let outcome = run_page(&forms_sharing_extgstate(20, &blend)).expect("Ok");
    assert!(outcome.spent.held < 64 * MIB, "{:?}", outcome.spent);
}

/// Items 3–4: DeviceN of 20,000 equal names under 2,000 `/ColorSpace` names, `cs` for each: one
/// parse, one registration (before the fix: 660 MB and 3.8 s).
#[test]
#[ignore]
fn review_device_n_under_many_names() {
    let _serial = serial();
    let entries: String = (0..2000).map(|index| format!("/C{index} 7 0 R ")).collect();
    let content: String = (0..2000).map(|index| format!("/C{index} cs ")).collect();
    let page = Page::new(
        content.as_bytes(),
        format!("<</ColorSpace <<{entries}>>>>").as_bytes(),
    )
    .obj(7, &devn(&repeat("/S ", 20_000), b""))
    .obj(8, TINT);
    let (outcome, seconds) = timed("review_device_n_names", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    assert!(outcome.spent.held < 16 * MIB, "{:?}", outcome.spent);
    assert!(seconds < 1.0);
}

/// Item 2: a Type0 with `/W` of 999,000 widths under 200 `/Font` names: the width index is one per
/// font (before the fix: 1.58 GB).
#[test]
#[ignore]
fn review_font_under_many_names() {
    let _serial = serial();
    let fonts: String = (0..200).map(|index| format!("/F{index} 8 0 R ")).collect();
    let content: String = (0..200).map(|index| format!("/F{index} 1 Tf ")).collect();
    let page = Page::new(
        format!("BT {content}ET").as_bytes(),
        format!("<</Font <<{fonts}>>>>").as_bytes(),
    )
    .obj(
        8,
        b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [9 0 R]>>",
    )
    .obj(
        9,
        b"<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (A) /Ordering (B) /Supplement 0>> /W 10 0 R>>",
    )
    .obj(10, &cat(&[b"[0 [", &repeat("500 ", 999_000), b"]]"]));
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.held < 32 * MIB, "{:?}", outcome.spent);
}

/// Item 6: `W` × 20,000,000 without a path: `Limit` of segments (before the fix: 910 MB, segments
/// 0).
#[test]
#[ignore]
fn review_twenty_million_w() {
    let _serial = serial();
    let page = Page::new(&repeat("W\n", 20_000_000), b"<<>>");
    limit_kind(&run_page(&page.bytes()), "segment limit");
}

/// Item 7: 5,000,000 different missing names: the misses are not remembered (before the fix: 1.61
/// GB).
#[test]
#[ignore]
fn review_five_million_missing_names() {
    let _serial = serial();
    let content: String = (0..5_000_000)
        .map(|index| format!("/N{index:07} cs\n"))
        .collect();
    let page = Page::new(content.as_bytes(), b"<<>>");
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert!(outcome.spent.held < MIB, "{:?}", outcome.spent);
}

/// Item 5: 40 arrays of 999,990 numbers each, then `n`: the stack weight is within the limit of one
/// operand, the older ones are discarded (before the fix: 1.43 GB).
#[test]
#[ignore]
fn review_forty_heavy_operands() {
    let _serial = serial();
    let array = cat(&[b"[", &repeat("0 ", 999_990), b"]\n"]);
    let content = cat(&[&array.repeat(40), b"n"]);
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("Ok");
    assert!(has(&outcome, "pdf.content", "elements together"));
}

/// Item 9: an OCG with a 5 MB `/Type` under `BDC` × 50,000 and an XObject with a 5 MB `/Subtype`
/// under `Do` × 50,000: the `visible` key and the kind of the XObject are without a copy of the
/// name (before the fix: 0.26 ms per operator, 13 s).
#[test]
#[ignore]
fn review_long_names_under_repeats() {
    let _serial = serial();
    let big = repeat("T", 5_000_000);
    let page = Page::new(
        &repeat("/OC /P1 BDC EMC\n", 50_000),
        b"<</Properties <</P1 7 0 R>>>>",
    )
    .obj(7, &cat(&[b"<</Type /", &big, b" /Name (x)>>"]));
    let (outcome, seconds) = timed("review_long_oc_type", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 2.0);
    let page = Page::new(&repeat("/X Do\n", 50_000), b"<</XObject <</X 7 0 R>>>>")
        .obj(7, &stream(&cat(&[b"/Type /XObject /Subtype /", &big]), b""));
    let (outcome, seconds) = timed("review_long_subtype", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 2.0);
}

/// Item 11: a chain of 1,000 forms without `/Resources`, the inner one with 10,000 missing names,
/// the page calls the chain 40 times: every frame passed is an operator, `Limit` of operators
/// (before the fix: frames with one context were not counted).
#[test]
#[ignore]
fn review_callers_chain_without_resources() {
    let _serial = serial();
    let depth = 1000usize;
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(&repeat("/F0 Do\n", 40), b"");
    for index in 0..depth {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = if index + 1 < depth {
            format!("/F{} Do", index + 1)
        } else {
            (0..10_000)
                .map(|name| format!("/M{name:07} cs\n"))
                .collect()
        };
        page = page.obj(100 + index as u32, &form(body.as_bytes(), None, b""));
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    let (outcome, _) = timed("review_callers", || run_page(&page.bytes()));
    limit_kind(&outcome, "page operator limit exceeded");
}

/// Item 11 with F0 having its own `/Resources` (the same `/XObject` as the page): F1…F999 without
/// `/Resources` take the page by the standard, the gs context is the dictionary of F0; the 10,000
/// names of the inner form are neither in the page nor in F0: the Ts6 probe runs at every lookup.
/// The probe walk over the callers is within the same operator limit, the time is not more than
/// 1.5 × item 11 of the same run. The times are the least of `cpu_time::ROUNDS` thread-CPU samples
/// each, the two scenes taking turns: one wall-clock sample each went red once in three runs under
/// load.
#[test]
#[ignore]
fn review_callers_chain_with_caller_resources() {
    let _serial = serial();
    let depth = 1000usize;
    let build = |own: bool| {
        let mut xobjects = String::from("<</XObject <<");
        for index in 0..depth {
            xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        }
        xobjects.push_str(">>>>");
        let mut page = Page::new(&repeat("/F0 Do\n", 40), xobjects.as_bytes());
        for index in 0..depth {
            let body = if index + 1 < depth {
                format!("/F{} Do", index + 1)
            } else {
                (0..10_000)
                    .map(|name| format!("/M{name:07} cs\n"))
                    .collect()
            };
            let resources = (own && index == 0).then_some(xobjects.as_bytes());
            page = page.obj(100 + index as u32, &form(body.as_bytes(), resources, b""));
        }
        page.bytes()
    };
    let scenes = [build(false), build(true)];
    let [base, probe] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let (spent, outcome) = cpu_time::spent(|| run_page(&scenes[index]));
        limit_kind(&outcome, "page operator limit exceeded");
        spent
    });
    let (base, probe) = (base.as_secs_f64(), probe.as_secs_f64());
    eprintln!("review_callers: {base:.2} s, review_callers_f0_own: {probe:.2} s");
    assert!(
        probe <= 1.5 * base.max(0.05),
        "probe Ts6: {probe:.2} s against item 11 {base:.2} s"
    );
}

/// Item 8: an open path of almost 2^22 segments and a soft mask whose group has the same path, 4
/// levels: the segments of all regions are in one limit (before the fix: 1.09 GB).
#[test]
#[ignore]
fn review_nested_mask_paths() {
    let _serial = serial();
    let path = cat(&[b"0 0 m\n", &repeat("h\n", (1 << 22) - 8)]);
    let levels = 4u32;
    let mut extgstates = String::from("<</ExtGState <<");
    let mut page = Page::new(&cat(&[&path, b"/GS0 gs\n"]), b"");
    for level in 0..levels {
        extgstates.push_str(&format!("/GS{level} {} 0 R ", 200 + level));
        page = page.obj(
            200 + level,
            format!("<</SMask <</S /Luminosity /G {} 0 R>>>>", 300 + level).as_bytes(),
        );
        let tail = if level + 1 < levels {
            format!("/GS{} gs\n", level + 1).into_bytes()
        } else {
            Vec::new()
        };
        page = page.obj(
            300 + level,
            &form(&cat(&[&path, &tail]), None, b" /Group <</S /Transparency>>"),
        );
    }
    extgstates.push_str(">>>>");
    page.resources = extgstates.into_bytes();
    limit_kind(&run_page(&page.bytes()), "segment limit");
}

/// Item 3: capacity: DeviceN of 50,000 equal names under 5,000 `/ColorSpace` names, one `cs`: the
/// shared space is scanned once (before the fix: 2,000 names took 4.4 s).
#[test]
#[ignore]
fn review_capacity_one_space_many_names() {
    let _serial = serial();
    let entries: String = (0..5000).map(|index| format!("/C{index} 7 0 R ")).collect();
    let page = Page::new(
        b"/C0 cs",
        format!("<</ColorSpace <<{entries}>>>>").as_bytes(),
    )
    .obj(7, &devn(&repeat("/S ", 50_000), b""))
    .obj(8, TINT);
    let (outcome, seconds) = timed("review_capacity", || run_page(&page.bytes()));
    assert_eq!(outcome.expect("Ok").inks.spots.len(), 1);
    assert!(seconds < 2.0);
}

/// Under the gs reading an NChannel `/CS0` whose 1,000 `/Colorants` entries each name a held
/// Separation, set by 1,000 `cs`: every name a cached parse looked up is checked at each `cs` hit,
/// each check an operator, so the run ends at the page operator limit (100,000) in under 2 s.
/// Catches the checks not counted: entries × operators lookups, unbounded.
#[test]
fn colorant_names_checked_at_every_cs() {
    let _serial = serial();
    const F: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";
    let entries: String = (0..1000)
        .map(|index| format!("/S{index} /C{index} "))
        .collect();
    let held: String = (0..1000)
        .map(|index| format!("/C{index} [/Separation /S{index} /DeviceCMYK {F}] "))
        .collect();
    let resources = format!(
        "<< /ColorSpace << /CS0 [/DeviceN [/Spot] /DeviceCMYK {F} << /Subtype /NChannel \
         /Colorants << {entries}>> >>] {held}>> >>"
    );
    let bytes = Page::new(&repeat("/CS0 cs ", 1000), resources.as_bytes()).bytes();
    let doc = Document::open_gs_reading(
        Bytes::from(bytes),
        &Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    let options = Options {
        limits: ifpdf_content::Limits {
            operators: 100_000,
            ..ifpdf_content::Limits::default()
        },
        ..Options::default()
    };
    let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let (result, seconds) = timed("colorant_names", || interpreter.run(&page, &mut NoSink));
    limit_kind(&result, "page operator limit exceeded");
    assert!(seconds < 2.0, "{seconds} s");
}

/// Item 4: NChannel of 20,000 names and 20,000 `/Process /Components` names, `cs` × 20: the
/// `/Components` places are at parse time (before the fix: O(names × /Process) at every `cs`). Of
/// the names of the array in `/Process` only the last one: the search without an early exit.
#[test]
#[ignore]
fn review_nchannel_process_components() {
    let _serial = serial();
    let names = distinct(20_000);
    let process: String = (0..19_999)
        .map(|index| format!("/P{index:07} "))
        .chain(std::iter::once("/S0019999".to_string()))
        .collect();
    let attributes = cat(&[
        b" <</Subtype /NChannel /Process <</ColorSpace /DeviceCMYK /Components [",
        process.as_bytes(),
        b"]>>>>",
    ]);
    let page = Page::new(&repeat("/CS0 cs ", 20), b"<</ColorSpace <</CS0 7 0 R>>>>")
        .obj(7, &devn(&names, &attributes))
        .obj(8, TINT);
    let (outcome, seconds) = timed("review_nchannel", || run_page(&page.bytes()));
    let outcome = outcome.expect("Ok");
    // No `/Process` note; a CMYK `/Components` name is a process component.
    assert!(!has(&outcome, "pdf.gs_reading", "/Process"));
    assert!(seconds < 2.0);
}

/// Item 3: a form with `/Group /CS` as DeviceN of 100,000 names, `Do` × 5,000: the group is one
/// parse per form (before the fix: 4 ms per `Do`).
#[test]
#[ignore]
fn review_form_group_space_under_repeats() {
    let _serial = serial();
    let page = Page::new(&repeat("/F0 Do\n", 5000), b"<</XObject <</F0 5 0 R>>>>")
        .obj(
            5,
            &form(
                b"",
                Some(b"<<>>"),
                b" /Group <</S /Transparency /CS 7 0 R>>",
            ),
        )
        .obj(7, &devn(&repeat("/S ", 100_000), b""))
        .obj(8, TINT);
    let (outcome, seconds) = timed("review_group", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 2.0);
}

//

/// The DeviceN tint function as a direct dictionary.
const TINT_DIRECT: &str = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>";

/// N1: 100 images with a shared `/Filter` of 999,990 names: the filter list is one per run (before
/// the fix: a copy per image, 1.6 GB).
#[test]
#[ignore]
fn recheck_images_share_a_million_filters() {
    let _serial = serial();
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter 9 0 R",
        b"00>",
    );
    let mut xobjects = String::from("<</XObject <<");
    let mut content = String::new();
    let mut page = Page::new(b"", b"").obj(9, &cat(&[b"[", &repeat("/AHx ", 999_990), b"]"]));
    for index in 0..100u32 {
        xobjects.push_str(&format!("/I{index} {} 0 R ", 100 + index));
        content.push_str(&format!("/I{index} Do "));
        page = page.obj(100 + index, &image);
    }
    xobjects.push_str(">>>>");
    page.content = vec![content.into_bytes()];
    page.resources = xobjects.into_bytes();
    let (run, inks) = both(&page.bytes(), Limits::default());
    run.expect("run — Ok");
    inks.expect("inks — Ok");
}

/// A form with an inline image whose space is `space`; `Do` × `calls`. The `/ColorSpace` of the
/// page is `/CS0` from object 7 (`extra` is its body and object 8).
fn inline_image_in_form(space: &str, components: usize, calls: usize, devn: &[u8]) -> Vec<u8> {
    let mut body = format!("BI /W 1 /H 1 /BPC 8 /CS {space} ID ").into_bytes();
    body.extend(std::iter::repeat_n(0u8, components));
    body.extend_from_slice(b" EI\n");
    Page::new(
        &repeat("/F Do\n", calls),
        b"<</XObject <</F 5 0 R>> /ColorSpace <</CS0 7 0 R>>>>",
    )
    .obj(5, &form(&body, None, b""))
    .obj(7, devn)
    .obj(8, TINT)
    .bytes()
}

/// N2: a form with an inline DeviceN of 1,000 different names in the `BI` dictionary, `Do` ×
/// 20,000: the space from the dictionary is new at every `BI`, the registration memory does not
/// hold it (before the fix: 1.43 GB). The time bound is on the least of `cpu_time::ROUNDS`
/// thread-CPU samples: the bound is under 10 times the idle time.
#[test]
#[ignore]
fn recheck_inline_device_n_in_a_form() {
    let _serial = serial();
    let names: String = (0..1000).map(|index| format!("/A{index} ")).collect();
    let space = format!("[/DeviceN [{names}] /DeviceCMYK {TINT_DIRECT}]");
    let bytes = inline_image_in_form(&space, 1000, 20_000, &devn(names.as_bytes(), b""));
    let mut last = None;
    let [spent] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, outcome) = cpu_time::spent(|| run_page(&bytes));
        last = Some(outcome.expect("Ok"));
        spent
    });
    let seconds = spent.as_secs_f64();
    eprintln!("recheck_inline_device_n: {seconds:.2} s");
    let outcome = last.expect("five rounds");
    assert_eq!(outcome.inks.spots.len(), 1000);
    assert!(outcome.spent.held < 16 * MIB, "{:?}", outcome.spent);
    assert!(seconds < 30.0);
}

/// The same, but the `/CS` of the inline image is a DeviceN resource name of 100,000 different
/// names. The space is shared (memory by place), its registration is remembered: a repeat goes
/// without walking the spot colourants. The rollback is caught not by memory but by time (O(spot
/// colourants) per `BI`): the time limit catches it, not the memory check.
///
#[test]
#[ignore]
fn recheck_inline_space_from_resources() {
    let _serial = serial();
    let bytes = inline_image_in_form("/CS0", 100_000, 20_000, &devn(&distinct(100_000), b""));
    let (outcome, seconds) = timed("recheck_inline_space_from_resources", || run_page(&bytes));
    let outcome = outcome.expect("Ok");
    assert_eq!(outcome.inks.spots.len(), 100_000);
    assert!(seconds < 5.0);
}

/// A Type 3 font with the glyph `a` (the procedure is the object `glyph`).
fn type3_font(glyph: u32) -> Vec<u8> {
    format!(
        "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a {glyph} 0 R>> /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [1000]>>"
    )
    .into_bytes()
}

/// N3: a chain of 30 Type 3 fonts, the glyph of each shows the next one through a `TJ` of 999,991
/// elements: the deferred operands are within the limit, the second level is `Limit` (before the
/// fix: 30 × 40 MB).
#[test]
#[ignore]
fn recheck_type3_show_chain() {
    let _serial = serial();
    let count = 30u32;
    let mut fonts = String::from("<</Font <<");
    let mut page = Page::new(b"BT /T0 10 Tf (a) Tj ET", b"");
    let zeros = repeat("0 ", 999_990);
    for index in 0..count {
        fonts.push_str(&format!("/T{index} {} 0 R ", 200 + index));
        page = page.obj(200 + index, &type3_font(300 + index));
        let body = if index + 1 < count {
            cat(&[
                format!("1000 0 d0 BT /T{} 1 Tf [(a) ", index + 1).as_bytes(),
                &zeros,
                b"] TJ ET",
            ])
        } else {
            b"1000 0 d0".to_vec()
        };
        page = page.obj(300 + index, &stream(b"", &body));
    }
    fonts.push_str(">>>>");
    page.resources = fonts.into_bytes();
    limit_kind(&run_page(&page.bytes()), "nested Type 3 glyph showing");
}

/// N4: DeviceN of 999,990 names, `1 sc` × 300,000: the lack of operands is seen before the list of
/// kinds for each component (before the fix: `vec![Arg; n]` per operator).
#[test]
#[ignore]
fn recheck_sc_under_a_million_components() {
    let _serial = serial();
    let content = cat(&[b"/CS0 cs\n", &repeat("1 sc\n", 300_000)]);
    let page = Page::new(&content, b"<</ColorSpace <</CS0 7 0 R>>>>")
        .obj(7, &devn(&repeat("/S ", 999_990), b""))
        .obj(8, TINT);
    let (outcome, seconds) = timed("recheck_sc", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 5.0);
}

/// N5: a clip `re W n` × 4,194,000 reaches the segment limit; the clip nodes are in the memory
/// estimate (before the fix: a node was about four segments outside the estimate).
#[test]
#[ignore]
fn recheck_clip_chain_at_the_segment_limit() {
    let _serial = serial();
    let content = repeat("0 0 1 1 re W n\n", 4_194_000);
    limit_kind(
        &run_page(&Page::new(&content, b"<<>>").bytes()),
        "segment limit",
    );
}

/// N5, the estimate of the clip nodes: `re W n` of exactly the segment limit, the content
/// Flate-compressed: almost all the run memory is in the clip nodes, and the memory check sees
/// whether they are in the estimate.
#[test]
#[ignore]
fn recheck_clip_nodes_in_the_estimate() {
    let _serial = serial();
    let limit = ifpdf_content::Limits::default().segments;
    let content = repeat("0 0 1 1 re W n\n", limit);
    let outcome = run_page(&flate_page(&content, b"<<>>").bytes()).expect("Ok");
    assert_eq!(outcome.spent.segments, limit);
}

/// To N5: `BT 7 Tr 0 Tr ET` × (2^20 + 1), the content Flate-compressed: the node of an empty text clip
/// carries no segments, the nodes are within the limit as a separate count (before the fix: `Ok`,
/// 139 bytes per node, with no limit up to 24 million nodes per 256 MiB of unpacked data). The clip
/// ends at the change of `Tr`: at an `ET` one without glyphs does not clip (ISO 32000-1, 9.3.6) and
/// makes no node.
#[test]
#[ignore]
fn recheck_empty_text_clips() {
    let _serial = serial();
    let limit = ifpdf_content::Limits::default().segments;
    let content = repeat("BT 7 Tr 0 Tr ET\n", limit + 1);
    limit_kind(
        &run_page(&flate_page(&content, b"<<>>").bytes()),
        "clip node",
    );
}

/// N6: 10,000 Type 3 fonts with a shared `/Encoding` of 999,990 `/Differences` elements and 10,000
/// with a shared `/FontMatrix` of 999,990 numbers: each shared array is walked once (before the
/// fix: a walk per font, about 1 ms).
#[test]
#[ignore]
fn recheck_type3_shared_differences_and_matrix() {
    let _serial = serial();
    let count = 10_000u32;
    let mut fonts = String::from("<</Font <<");
    let mut content = String::from("BT\n");
    let mut page = Page::new(b"", b"")
        .obj(
            9,
            &cat(&[
                b"<</Type /Encoding /Differences [0 ",
                &repeat("/g ", 999_989),
                b"]>>",
            ]),
        )
        .obj(10, b"<<>>")
        .obj(11, &cat(&[b"[", &repeat("0.001 ", 999_990), b"]"]));
    for index in 0..count {
        fonts.push_str(&format!(
            "/T{index} {} 0 R /U{index} {} 0 R ",
            100 + index,
            20_000 + index
        ));
        content.push_str(&format!("/T{index} 1 Tf /U{index} 1 Tf\n"));
        page = page
            .obj(
                100 + index,
                b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 10 0 R /Encoding 9 0 R>>",
            )
            .obj(
                20_000 + index,
                b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix 11 0 R /CharProcs 10 0 R /Encoding 9 0 R>>",
            );
    }
    fonts.push_str(">>>>");
    content.push_str("ET\n");
    page.content = vec![content.into_bytes()];
    page.resources = fonts.into_bytes();
    let (outcome, seconds) = timed("recheck_type3_shared", || run_page(&page.bytes()));
    outcome.expect("Ok");
    assert!(seconds < 3.0);
}

/// N7: (`[999 990 ones] 0 d q`) × 120, the content Flate-compressed: the dashes in the `q` stacks
/// are within the limit, the second save is `Limit` (before the fix: 120 copies of 8 MB at 240 MB
/// unpacked and a file of hundreds of kilobytes; the memory check catches the rollback).
#[test]
#[ignore]
fn recheck_dash_saves() {
    let _serial = serial();
    let save = cat(&[b"[", &repeat("1 ", 999_990), b"] 0 d q\n"]);
    let page = flate_page(&save.repeat(120), b"<<>>");
    limit_kind(&run_page(&page.bytes()), "limit on dashes in saved states");
}

/// N7, the states of the calling streams: a chain of 120 forms, each sets a dash of 999,990 ones
/// and calls the next, the content Flate-compressed: the dashes of the states waiting for the
/// return are in the same limit, the second entry is `Limit` (without the limit: 8 MB per level
/// outside the estimate).
#[test]
#[ignore]
fn recheck_dashes_of_caller_frames() {
    let _serial = serial();
    let dash = cat(&[b"[", &repeat("1 ", 999_990), b"] 0 d "]);
    let count = 120u32;
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(b"/F0 Do", b"");
    for index in 0..count {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = cat(&[&dash, format!("/F{} Do", index + 1).as_bytes()]);
        page = page.obj(
            100 + index,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /FlateDecode",
                &ifpdf_cos::testing::zlib(&body),
            ),
        );
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    limit_kind(&run_page(&page.bytes()), "limit on dashes in saved states");
}

/// The memory check: an array of 999,999 numbers before an unknown operator, the content
/// Flate-compressed. The operands live while the operator executes and are in the estimate,
/// although there is no stack after the operator.
#[test]
#[ignore]
fn recheck_live_operands_of_one_operator() {
    let _serial = serial();
    let content = cat(&[b"[", &repeat("1 ", 999_999), b"] Xyz\n"]);
    let outcome = run_page(&flate_page(&content, b"<<>>").bytes()).expect("Ok");
    assert_eq!(outcome.spent.operators, 1);
}

/// N8: an operand next to the largest allowed array or dictionary does not reset it: `d` with an
/// array of 999,999 numbers and a phase, `BDC` with a tag and a dictionary of 999,999 pairs execute
/// without corrections (before the fix: class 2 'elements together', then G).
#[test]
#[ignore]
fn recheck_largest_operands_survive_their_neighbours() {
    let _serial = serial();
    let content = cat(&[b"[", &repeat("1 ", 999_999), b"] 0 d 0 0 m 10 10 l S\n"]);
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("d — Ok");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
    let pairs: String = (0..999_999).map(|index| format!("/k{index} 1 ")).collect();
    let content = format!("/Span <<{pairs}>> BDC EMC\n").into_bytes();
    let outcome = run_page(&Page::new(&content, b"<<>>").bytes()).expect("BDC — Ok");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
}

// B1, B2 ----

/// B1: one image with a `/Filter` of 999,990 names, `Do` × 10,000 (`run` and `inks`), and the same
/// through a form (the form `Do` × 100, in the form the image `Do` × 100): the filter features are
/// counted once per list, not a walk at every `Do` (before the fix: 20.2 s, 2 ms per operator; the
/// memory check does not catch it, the rollback is caught by time).
#[test]
#[ignore]
fn final_image_filters_per_do() {
    let _serial = serial();
    let filter = cat(&[b"[", &repeat("/AHx ", 999_990), b"]"]);
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter 9 0 R",
        b"00>",
    );
    let direct = Page::new(&repeat("/I Do\n", 10_000), b"<</XObject <</I 10 0 R>>>>")
        .obj(9, &filter)
        .obj(10, &image);
    let ((run, inks), seconds) = timed("final_image_filters_direct", || {
        both(&direct.bytes(), Limits::default())
    });
    run.expect("run — Ok");
    inks.expect("inks — Ok");
    assert!(seconds < 2.0);
    let through_form = Page::new(&repeat("/F Do\n", 100), b"<</XObject <</F 11 0 R>>>>")
        .obj(9, &filter)
        .obj(10, &image)
        .obj(
            11,
            &form(
                &repeat("/I Do\n", 100),
                Some(b"<</XObject <</I 10 0 R>>>>"),
                b"",
            ),
        );
    let (outcome, seconds) = timed("final_image_filters_form", || {
        run_page(&through_form.bytes())
    });
    outcome.expect("Ok");
    assert!(seconds < 2.0);
}

/// B2: a chain of 100 Type 3 fonts, the glyph of each opens a text object with one clip glyph (`BT
/// 7 Tr … Tj`) and shows the glyph of the next one: the piece of clip glyphs grows by an ordinary
/// `push` (before the fix: 7 MB of capacity per level, 700 MB against an estimate in megabytes; the
/// memory check catches it).
#[test]
#[ignore]
fn final_nested_clip_text_objects() {
    let _serial = serial();
    let count = 100u32;
    let mut fonts = String::from("<</Font <<");
    let mut page = Page::new(b"BT 7 Tr /T0 10 Tf (a) Tj ET", b"");
    for index in 0..count {
        fonts.push_str(&format!("/T{index} {} 0 R ", 2000 + index));
        page = page.obj(2000 + index, &type3_font(3000 + index));
        let body = if index + 1 < count {
            format!("1000 0 d0 BT 7 Tr /T{} 1 Tf (a) Tj ET", index + 1)
        } else {
            "1000 0 d0".to_string()
        };
        page = page.obj(3000 + index, &stream(b"", body.as_bytes()));
    }
    fonts.push_str(">>>>");
    page.resources = fonts.into_bytes();
    let outcome = run_page(&page.bytes()).expect("Ok");
    assert_eq!(outcome.spent.glyphs, u64::from(count));
}

// ---- images ----

/// `/Alternates` by reference of 10^5 entries without `/DefaultForPrinting true` and `Do` × 10^4:
/// the array is walked once per run, not at every `Do`. The time of 10^4 calls is of the same
/// order as that of one: a walk at every `Do` would cost 10^9 steps. The work of the walk is
/// written off in `Spent::items` once. The times are the least of `cpu_time::ROUNDS` thread-CPU
/// samples each, the two pages taking turns.
#[test]
#[ignore]
fn shared_alternates_called_many_times() {
    let _serial = serial();
    let alternates = format!(
        "[{}]",
        "<</Image 12 0 R /DefaultForPrinting false>> ".repeat(100_000)
    );
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Alternates 13 0 R",
        b"\x80",
    );
    let other = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        b"\x00",
    );
    let page = |calls: usize| {
        Page::new(&repeat("/Im1 Do ", calls), b"<</XObject <</Im1 11 0 R>>>>")
            .obj(11, &image)
            .obj(12, &other)
            .obj(13, alternates.as_bytes())
            .bytes()
    };
    let pages = [page(1), page(10_000)];
    let mut outcomes = [None, None];
    let [one, many] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let (spent, outcome) = cpu_time::spent(|| run_page(&pages[index]).expect("Ok"));
        outcomes[index] = Some(outcome);
        spent
    });
    let [Some(single), Some(outcome)] = outcomes else {
        unreachable!("every page ran")
    };
    eprintln!("1 Do — {one:?}, 10^4 Do — {many:?}");
    assert!(
        many < one * 20 + std::time::Duration::from_secs(1),
        "1 Do — {one:?}, 10^4 Do — {many:?}"
    );
    // The walk is once: the work of the elements hardly grows with the number of calls.
    assert!(
        outcome.spent.items < single.spent.items + 100_000,
        "{:?} against {:?}",
        outcome.spent,
        single.spent
    );
}

// The start of a pattern cell ----

/// The new bomb 1: 10,000 calls of one form with a pattern in its resources, each call has its
/// own colour at `Do`. The cell key is by its start, there are no colour values in it: `inks`
/// skips the repeats.
#[test]
#[ignore]
fn form_with_pattern_called_with_10000_colors() {
    let _serial = serial();
    let calls: String = (0..10_000)
        .map(|i| format!("{} 0 0 0 k /F Do\n", i as f64 / 10_000.0))
        .collect();
    let page = Page::new(calls.as_bytes(), b"<</XObject <</F 10 0 R>>>>")
        .obj(
            10,
            &form(
                b"/Pattern cs /P scn 0 0 100 100 re f",
                Some(b"<</Pattern <</P 11 0 R>>>>"),
                b"",
            ),
        )
        .obj(
            11,
            &stream(
                b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
                b"0 0 10 10 re f",
            ),
        );
    // The time of `run` and `inks` (repeat skipping) separately.
    let bytes = page.bytes();
    let doc = document(bytes.clone(), Limits::default());
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let started = std::time::Instant::now();
    let run = measured(&page, &interpreter, bytes.len(), false);
    let run_time = started.elapsed();
    let started = std::time::Instant::now();
    let inks = measured(&page, &interpreter, bytes.len(), true);
    eprintln!(
        "10 000 colours: run {run_time:?}, inks (skipping repeats) {:?}",
        started.elapsed()
    );
    let run = run.expect("run — Ok");
    let inks = inks.expect("inks — Ok");
    // The page is 20,000 operators; `inks` executes the form and the cell once, `run` every time.
    eprintln!(
        "operators: run {}, inks {}",
        run.spent.operators, inks.spent.operators
    );
    assert!(
        inks.spent.operators < 20_100 && run.spent.operators > 20_000 + 10_000 * 5,
        "inks {:?}, run {:?}",
        inks.spent,
        run.spent
    );
}

/// A chain of `k` forms: form `i` sets its pattern and calls form `i + 1`, the cell of a pattern
/// without its own colour draws with the inherited pattern colour. `cycle`: the cell sets its
/// own pattern through a form: a repair, not a limit.
fn pattern_chain(k: u32, cycle: bool) -> Vec<u8> {
    let mut page = Page::new(b"1 0 0 0 k /F Do", b"<</XObject <</F 1000 0 R>>>>");
    for i in 0..k {
        let next = if i + 1 < k {
            format!(" /XObject <</F {} 0 R /C 3000 0 R>>", 1001 + i)
        } else {
            String::new()
        };
        let body = if i + 1 < k {
            "/Pattern cs /P scn 0 0 100 100 re f /F Do"
        } else {
            "/Pattern cs /P scn 0 0 100 100 re f"
        };
        page = page.obj(
            1000 + i,
            &form(
                body.as_bytes(),
                Some(format!("<</Pattern <</P {} 0 R>>{next}>>", 2000 + i).as_bytes()),
                b"",
            ),
        );
        let cell: &[u8] = if cycle {
            b"0 0 5 5 re f /C Do"
        } else {
            b"0 0 5 5 re f"
        };
        let res = if cycle {
            format!(
                "<</Pattern <</P {} 0 R>> /XObject <</C 3000 0 R>>>>",
                2000 + i
            )
        } else {
            "<<>>".into()
        };
        page = page.obj(
            2000 + i,
            &stream(
                format!(
                    "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                     /YStep 10 /Resources {res}"
                )
                .as_bytes(),
                cell,
            ),
        );
    }
    // Form C sets the pattern of the first form (object 2000): in its cell there is a loop through
    // a form.
    page = page.obj(
        3000,
        &form(
            b"/Pattern cs /P scn 0 0 5 5 re f",
            Some(b"<</Pattern <</P 2000 0 R>>>>"),
            b"",
        ),
    );
    page.bytes()
}

/// The new bomb 2: chains of 300 and 600 forms with an inherited pattern colour; the variant with a
/// loop through a form is 100 forms: the work of `run` grows as the cube of the length (300 takes
/// about 20 s in release), the operator limit holds it. `run` at 600 hits the nesting limit; `inks`
/// skips the repeats of cells and does not go deep.
#[test]
#[ignore]
fn chains_of_inherited_pattern_colors() {
    let _serial = serial();
    for (k, cycle) in [(300, false), (100, true), (600, false)] {
        let started = std::time::Instant::now();
        let (run, inks) = both(&pattern_chain(k, cycle), Limits::default());
        eprintln!("chain {k}, cycle {cycle}: {:?}", started.elapsed());
        if k < 600 {
            assert!(run.is_ok(), "{run:?}");
        } else {
            limit_kind(&run, "nesting limit exceeded");
        }
        assert!(inks.is_ok(), "{inks:?}");
        if cycle {
            let run = run.expect("cycle — Ok");
            assert!(run.repairs.iter().any(|w| w.text.contains("pattern loop")));
        }
    }
}

/// 10,000 `Tr` 2 glyphs with a tiling pattern stroke: by the standard, a stroke cell per glyph
/// (T3). `run` and `inks` give `Ok`, 10,000 glyphs (`Sink::tiles` is `None` by default: a cell is
/// one execution, the tile limit does not trigger).
#[test]
fn ten_thousand_glyphs_with_tiling_stroke_cells() {
    let _serial = serial();
    let content = format!(
        "/Pattern CS /P SCN BT /F 10 Tf 2 Tr 10 10 Td ({}) Tj ET",
        "A".repeat(10_000)
    );
    let bytes = Page::new(
        content.as_bytes(),
        b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 \
          /LastChar 65 /Widths [500] /FontDescriptor 30 0 R>>>> /Pattern <</P 11 0 R>>>>",
    )
    .obj(
        30,
        b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] \
          /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80>>",
    )
    .obj(
        11,
        &stream(
            b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
              /YStep 10 /Resources <<>>",
            b"0 0 5 5 re f",
        ),
    )
    .bytes();
    let (run, inks) = both(&bytes, Limits::default());
    for (name, outcome) in [("run", run), ("inks", inks)] {
        let outcome = outcome.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(outcome.spent.glyphs, 10_000, "{name}");
        if name == "run" {
            // `Tr` 2 with a tiling stroke: one stroke cell per glyph, each runs `re` and `f`.
            assert!(
                outcome.spent.operators >= 2 * 10_000,
                "run: {:?}",
                outcome.spent
            );
        }
    }
}

/// A page whose `/XObject` holds 20,000 names, name i referring to object 30000 + i of one chain
/// of 20,000 links that ends at an empty form; the content calls them in order, so each `Do`
/// starts one link after the previous one. `Do` looks the name up through the model, whose
/// resource-entry read follows the chain by the document's end memo: a walk per `Do` without the
/// memo, or a memo keyed only by where a walk started, is 2 x 10^8 reads.
#[test]
fn xobject_entries_along_one_chain_are_walked_once() {
    // Its allocations would count in the peak of a measured test run beside it.
    let _serial = serial();
    const LINKS: u32 = 20_000;
    let names = (0..LINKS)
        .map(|index| format!("/N{index} {} 0 R", 30_000 + index))
        .collect::<Vec<_>>()
        .join(" ");
    let content = (0..LINKS)
        .map(|index| format!("/N{index} Do"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = BTreeMap::from([
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources << /XObject << \
                 {names} >> >> /Contents 4 0 R >>"
            )
            .into_bytes(),
        ),
        (4, stream(b"", content.as_bytes())),
        (
            50_000,
            stream(b"/Type /XObject /Subtype /Form /BBox [0 0 1 1]", b""),
        ),
    ]);
    for number in 30_000..30_000 + LINKS {
        let next = if number + 1 == 30_000 + LINKS {
            50_000
        } else {
            number + 1
        };
        objects.insert(number, format!("{next} 0 R").into_bytes());
    }
    let bytes = build(&objects, b"");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let doc = document(bytes, Limits::default());
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        let page = doc.page(1).expect("page 1").expect("page");
        let outcome = interpreter
            .run(&page, &mut NoSink)
            .map(|outcome| outcome.repairs.len());
        let _ = sender.send(outcome);
    });
    let outcome = receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the run within 5 s");
    assert_eq!(outcome.expect("the run"), 0);
}

/// Three pages whose work grew with the square of their size, each against a twin that takes the
/// cheap way through the same operators. 5,000 `Do` of missing names beside 5,000 XObjects in
/// resources direct in the page, against the same resources as an object of their own (D1); 5,000
/// `gs` of a `/BM` array of 5,000 unknown names, against one name (D2); 5,000 `sh` of a missing
/// name under 5,000 clips, against one clip (D3). Measured in the test profile: ratios 9, 39 and
/// 192 before, 1.0, 1.0 and 1.7 after.
#[test]
fn misses_blend_arrays_and_clip_chains_cost_no_square() {
    // Its allocations would count in the peak of a measured test run beside it.
    let _serial = serial();
    const N: usize = 5_000;
    let join = |count: usize, item: &dyn Fn(usize) -> String| {
        (0..count).map(item).collect::<Vec<_>>().join(" ")
    };
    let missing = join(N, &|index| format!("/M{index} Do"));
    let forms = format!(
        "<</XObject <<{}>>>>",
        join(N, &|index| format!("/F{index} 6 0 R"))
    );
    let empty = form(b"0 0 1 1 re f", None, b"");
    let direct = Page::new(missing.as_bytes(), forms.as_bytes()).obj(6, &empty);
    let own = Page::new(missing.as_bytes(), b"5 0 R")
        .obj(5, forms.as_bytes())
        .obj(6, &empty);
    let blend = |names: usize| {
        let array = join(names, &|index| format!("/N{index}"));
        Page::new(
            join(N, &|_| "/G gs".into()).as_bytes(),
            format!("<</ExtGState <</G <</BM [{array} /Multiply]>>>>>>").as_bytes(),
        )
    };
    let clips = |count: usize| {
        let chain = join(count, &|index| format!("{} 0 200 200 re W n", index % 50));
        let uses = join(N, &|_| "/Z sh".into());
        Page::new(format!("{chain} {uses}").as_bytes(), b"<<>>")
    };
    for (what, twin, page) in [
        ("misses", own, direct),
        ("blend array", blend(1), blend(N)),
        ("clip chain", clips(1), clips(N)),
    ] {
        eprintln!("{what}:");
        let docs = [twin, page].map(|page| document(page.bytes(), Limits::default()));
        cpu_time::assert_ratio_below([1, N], 3.0, |index| {
            let interpreter = Interpreter::new(&docs[index], Options::default())
                .expect("interpreter")
                .value;
            let page = docs[index].page(1).expect("page 1").expect("page");
            let (time, outcome) = cpu_time::per_run(|| (), |()| interpreter.inks(&page));
            outcome.expect("the run");
            time
        });
    }
}

/// The price of a unit of `Limits::work` for each shape of content, in ns of thread CPU time, and
/// the price of a byte of a string with escapes, which belongs to `Limits::bytes`. Prints; the
/// weights of the count rest on it. The counting allocator of this file is inside the prices.
///
#[test]
#[ignore]
fn prices_of_content() {
    let _serial = serial();
    let plain = |text: String| Page::new(text.as_bytes(), b"<<>>");
    let called = |calls: usize, body: &[u8]| {
        Page::new(&repeat("/F Do ", calls), b"<</XObject <</F 5 0 R>>>>")
            .obj(5, &form(body, Some(b"<<>>"), b""))
    };
    let ones = "1 ".repeat(1_000);
    let marks = 60;
    let closed = |rounds: usize| {
        let round = format!("{}n [{ones}] {}n ", "[ ".repeat(marks), "] ".repeat(marks));
        plain(round.repeat(rounds))
    };
    let cell = |body: &[u8]| {
        Page::new(
            &repeat("/P scn 0 0 1 1 re f ", 100_000),
            b"<</Pattern <</P 5 0 R>>>>",
        )
        .obj(
            5,
            &stream(
                b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] \
                  /XStep 1 /YStep 1 /Resources <<>>",
                body,
            ),
        )
    };
    let cell_page = |body: &[u8]| {
        let mut page = cell(body);
        page.content[0].splice(0..0, *b"/Pattern cs ");
        page
    };
    let escapes = plain(format!("({}) ", "\\050".repeat(250)).repeat(10_000));
    let rows: [(&str, Page, bool); 20] = [
        ("a number", plain("1 ".repeat(1 << 21)), false),
        ("a name", plain("/A ".repeat(1 << 21)), false),
        ("a short string", plain("(a) ".repeat(1 << 21)), false),
        (
            "an array of one number",
            plain("[1] ".repeat(1 << 21)),
            false,
        ),
        (
            "arrays of 1,000 names",
            plain(format!("[{}] ", "/A ".repeat(1_000)).repeat(2_000)),
            false,
        ),
        (
            "arrays of 1,000 numbers",
            plain(format!("[{ones}] ").repeat(2_000)),
            false,
        ),
        ("a ] with nothing open", plain("] ".repeat(1 << 21)), true),
        ("60 ] around 1,000 numbers", closed(200), true),
        (
            "an opening read as a mark, an unknown word",
            plain("[ x ".repeat(1 << 18)),
            true,
        ),
        ("an unknown word", plain("x ".repeat(1 << 19)), false),
        (
            "an operator without operands",
            plain("w ".repeat(1 << 19)),
            false,
        ),
        ("q Q", plain("q Q ".repeat(1 << 18)), false),
        ("0 g", plain("0 g ".repeat(1 << 19)), false),
        ("an empty form", called(200_000, b""), false),
        (
            "a form with a leaf of content",
            called(100_000, b"0 g 0 0 1 1 re f"),
            false,
        ),
        ("an empty cell", cell_page(b""), false),
        ("a cell with a fill", cell_page(b"0 0 1 1 re f"), false),
        (
            "a failed array",
            plain(format!("{}{}word ", "[ ".repeat(60), ones).repeat(100)),
            true,
        ),
        (
            "an inline image",
            plain("BI /W 1 /H 1 /BPC 8 /CS /G ID a EI ".repeat(1 << 16)),
            false,
        ),
        ("a string with escapes", escapes, false),
    ];
    for (name, page, gs) in rows {
        let bytes = page.bytes();
        let doc = document(bytes, Limits::default());
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(gs);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut spent = ifpdf_content::Spent::default();
        let [time] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let (time, (outcome, work)) =
                cpu_time::spent(|| interpreter.run_measured(&page, &mut NoSink));
            outcome.expect("within the limits");
            spent = work;
            time
        });
        let ns = time.as_secs_f64() * 1e9;
        eprintln!(
            "{name}: {:.1} ns a unit, {:.1} ns a byte, {} units, {:.3} s",
            ns / spent.work as f64,
            ns / spent.bytes as f64,
            spent.work,
            ns / 1e9
        );
    }
}

/// 100 groups of `/W` over one array of 100,000 numbers end at the limit of the items before the
/// copies are made: nine groups and the array take some 32 MB, all of them 160.
#[test]
fn groups_over_one_long_array_are_not_built() {
    let _serial = serial();
    let groups: String = (0..100).map(|at| format!("{} 5 0 R ", at * 600)).collect();
    let info = "<</Registry (Adobe) /Ordering (Identity) /Supplement 0>>";
    let descendant = format!(
        "<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo {info} /W [{groups}]>>"
    );
    let bytes = Page::new(b"BT /F 9 Tf <0001> Tj ET", b"<</Font <</F 6 0 R>>>>")
        .obj(5, &cat(&[b"[", &repeat("0 ", 100_000), b"]"]))
        .obj(
            6,
            b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [7 0 R]>>",
        )
        .obj(7, descendant.as_bytes())
        .bytes();
    let doc = document(bytes.clone(), Limits::default());
    let options = Options {
        limits: ifpdf_content::Limits {
            items: 1_000_000,
            ..ifpdf_content::Limits::default()
        },
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let page = doc.page(1).expect("page 1").expect("page");
    let before = CURRENT.load(std::sync::atomic::Ordering::Relaxed);
    let result = measured(&page, &interpreter, bytes.len(), false);
    let peak = PEAK.load(std::sync::atomic::Ordering::Relaxed) - before;
    assert!(peak < 64 * MIB, "{peak}");
    limit_kind(&result, "elements of read objects");
}
