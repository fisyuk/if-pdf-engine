//! A4: robustness (decision 14). On any input `Ok` or `Err`, without a panic; for `Ok` every
//! `enter` is closed by `leave`.
//!
//! Catches: a panic or an unbalanced `enter`/`leave` of the interpreter on hostile content; axes:
//! token kind — the lexer and operator paths, fixed seeds — the same inputs each run.
mod common;
#[path = "robust/shared.rs"]
mod shared;

use common::cases;
use common::*;
use ifpdf_content::{Interpreter, NoSink, Options};
use shared::*;

/// The stream data of the object `object` in a file of our builder.
fn stream_range(bytes: &[u8], object: u32) -> Option<std::ops::Range<usize>> {
    let head = format!("{object} 0 obj\n");
    let start = find(bytes, head.as_bytes())?;
    let length_at = start + find(&bytes[start..], b"/Length ")? + 8;
    let digits: String = bytes[length_at..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .map(|&byte| byte as char)
        .collect();
    let length: usize = digits.parse().ok()?;
    let data = start + find(&bytes[start..], b"stream\n")? + 7;
    Some(data..data + length)
}

/// Five synthetic files from the tables: Type 3 text, forms and patterns, an inline image, DeviceN
/// with `/Colorants`, marked content with an annotation.
#[test]
fn byte_replacements_in_synthetic_content() {
    let names = [
        "t3_d0",
        "pattern_unc_colorop",
        "inline_ok",
        "v1",
        "t7c_unclosed_bdc_cs_annotation",
    ];
    let all = cases::all();
    let mut rng = Rng(SEED);
    let mut runs = 0;
    for name in names {
        let case = all
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("row {name}"));
        let range = stream_range(&case.bytes, 4).expect("content stream");
        runs += mutate(&case.bytes, &[range], &mut rng, false);
    }
    assert!(runs > 0);
}

/// The operators of Table A.1.
const OPERATORS: [&str; 73] = [
    "b", "B", "b*", "B*", "BDC", "BI", "BMC", "BT", "BX", "c", "cm", "CS", "cs", "d", "d0", "d1",
    "Do", "DP", "EI", "EMC", "ET", "EX", "f", "F", "f*", "G", "g", "gs", "h", "i", "ID", "j", "J",
    "K", "k", "l", "m", "M", "MP", "n", "q", "Q", "re", "RG", "rg", "ri", "s", "S", "SC", "sc",
    "SCN", "scn", "sh", "T*", "Tc", "Td", "TD", "Tf", "Tj", "TJ", "TL", "Tm", "Tr", "Ts", "Tw",
    "Tz", "v", "w", "W", "W*", "y", "'", "\"",
];

/// The resources whose names occur in the random streams.
fn rich_page(content: &[u8]) -> Vec<u8> {
    let a = sep("SpotA", "0 1 0 0");
    let resources = [
        b"<</ColorSpace <</CSA ".as_slice(),
        &a,
        b" /PCS [/Pattern /DeviceGray]>> /Font <</F 14 0 R /H <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /XObject <</Fm1 10 0 R /Im1 11 0 R>> /Pattern <</P1 12 0 R>> /ExtGState <</G1 <</CA 0.5 /SMask <</S /Luminosity /G 10 0 R>>>>>> /Shading <</Sh1 <</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>> /Properties <</oc1 20 0 R>>>>",
    ]
    .concat();
    Page::new(content, &resources)
        .obj(10, &form(b"0 g 0 0 1 1 re f /Fm1 Do", Some(b"<<>>"), b""))
        .obj(
            11,
            &stream(
                b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x80",
            ),
        )
        .obj(
            12,
            &stream(
                b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <</Pattern <</P1 12 0 R>>>>",
                b"/Pattern cs /P1 scn 0 0 5 5 re f",
            ),
        )
        .obj(
            14,
            b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <<>>>>",
        )
        .obj(15, &stream(b"", b"1000 0 d0 0 0 1 1 re f (A) Tj"))
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .page_extra(b" /Annots [16 0 R]")
        .obj(
            16,
            b"<</Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP <</N 10 0 R>>>>",
        )
        .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
        .bytes()
}

/// A random token: a number, a name, a string, an array, a dictionary, an operator or garbage.
fn token(rng: &mut Rng, out: &mut Vec<u8>) {
    const NAMES: [&str; 14] = [
        "/CSA", "/PCS", "/F", "/H", "/Fm1", "/Im1", "/P1", "/G1", "/Sh1", "/oc1", "/OC",
        "/Pattern", "/DeviceN", "/X",
    ];
    match rng.below(12) {
        0..=2 => out.extend_from_slice(format!("{}", (rng.next() % 2001) as i64 - 1000).as_bytes()),
        3 => out.extend_from_slice(format!("{}.{}", rng.below(100), rng.below(1000)).as_bytes()),
        4 => out.extend_from_slice(NAMES[rng.below(NAMES.len())].as_bytes()),
        5 => out.extend_from_slice(b"(A\\)B)"),
        6 => out.extend_from_slice(b"<4142>"),
        7 => out.extend_from_slice(b"[(A) -500 (A)]"),
        8 => out.extend_from_slice(b"<</MCID 0>>"),
        9 => out.extend_from_slice(match rng.below(6) {
            0 => b"[".as_slice(),
            1 => b"]",
            2 => b"<<",
            3 => b">>",
            4 => b"(",
            _ => b"%c\n",
        }),
        10 => out.extend_from_slice(b"BI /W 1 /H 1 /BPC 8 /CS /G ID \x80 EI"),
        _ => out.extend_from_slice(OPERATORS[rng.below(OPERATORS.len())].as_bytes()),
    }
    out.push(b' ');
}

/// 100,000 random streams of tokens and operators.
///
/// Count: the seed is fixed, so every run feeds the same streams and a repeat after the first
/// green run catches nothing new; a debug run takes the first 10 000 of the sequence, a release
/// run all 100 000.
#[test]
fn random_token_streams() {
    let mut rng = Rng(SEED ^ 0xa4);
    let streams = if cfg!(debug_assertions) {
        10_000
    } else {
        100_000
    };
    for _ in 0..streams {
        let count = 1 + rng.below(40);
        let mut content = Vec::new();
        for _ in 0..count {
            token(&mut rng, &mut content);
        }
        let bytes = rich_page(&content);
        let doc = open(&bytes);
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        let page = doc.page(1).expect("page 1").expect("page");
        let mut sink = Recorder {
            quiet: true,
            ..Recorder::default()
        };
        if interpreter.run(&page, &mut sink).is_ok() {
            assert_eq!(
                sink.depth,
                0,
                "enter without leave: {}",
                String::from_utf8_lossy(&content)
            );
        }
        let _ = interpreter.inks(&page);
        let _ = interpreter.run(&page, &mut NoSink);
    }
}

/// All operators of Table A.1 with wrong operands and without them, inside and outside `BT`.
#[test]
fn all_operators_with_wrong_operands() {
    let mut content = Vec::new();
    for wrong in ["", "/X (s) [1] <<>> ", "1 2 3 4 5 6 7 8 9 ", "true null "] {
        for inside in [false, true] {
            if inside {
                content.extend_from_slice(b"BT ");
            }
            for operator in OPERATORS {
                content.extend_from_slice(wrong.as_bytes());
                content.extend_from_slice(operator.as_bytes());
                content.push(b'\n');
            }
            if inside {
                content.extend_from_slice(b"ET\n");
            }
        }
    }
    let bytes = rich_page(&content);
    exercise(&bytes, false);
    let (outcome, _) = run(&bytes);
    assert!(!outcome.repairs.is_empty(), "wrong operands — repairs");
}

/// Huge text positions: the glyph origin in 24.8 is saturated, and the assembly of the Type 3
/// glyph CTM from it does not overflow, neither at `Tm` 10³⁵, nor at −10³⁵, nor at a huge scale.
/// The number is a real: an integer outside i64 is not an operand.
#[test]
fn huge_text_positions() {
    let huge = "1".to_string() + &"0".repeat(35) + ".0";
    for tm in [
        format!("1 0 0 1 {huge} 10 Tm"),
        format!("1 0 0 1 -{huge} -{huge} Tm"),
        format!("{huge} 0 0 {huge} 0 0 Tm"),
        format!("1 0 0 1 10 {huge} Tm 0 -{huge} Td"),
    ] {
        let content = format!("BT /F 12 Tf {tm} (A) Tj [(A) -{huge} (A)] TJ ET");
        let bytes = rich_page(content.as_bytes());
        exercise(&bytes, true);
    }
}
