//! 100 000 random text shows: 10 000 pages of 10: matrices with numbers beyond `f32` (∞ after
//! conversion), huge `Tc`, `Tw`, `Tz`, `Ts`, all `Tr`, TrueType, Type 3 and a non-embedded font.
//! Any outcome, without a panic.
//!
//!     cargo test --release -p ifpdf-render --features probes --test text_robust -- --ignored

mod common;

use common::*;
use ifpdf_render::{Options, render};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() as usize) % items.len()]
    }
}

/// Numbers without an exponent (PDF has none), big ones are reals (an integer beyond i64 is a file
/// parse error): 10⁻³⁰, 10³⁰, 3.4·10³⁸, 10³⁹, 10³⁰⁰.
const E30: &str = "1000000000000000000000000000000.0";
const E39: &str = "1000000000000000000000000000000000000000.0";
const NUMBERS: &[&str] = &[
    "0",
    "1",
    "-1",
    "0.5",
    "12",
    "-7",
    "0.000000000000000000000000000001",
    E30,
    "-1000000000000000000000000000000.0",
    "340000000000000000000000000000000000000.0",
    E39,
    "-1000000000000000000000000000000000000000.0",
    "1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000.0",
    "0.000001",
];

/// A 100 × 100 pt page: `/F0` TrueType (Liberation Sans), `/F1` Type 3, `/F2` non-embedded
/// Helvetica.
fn page(content: &str) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", content);
    pdf.resources = "/Font << /F0 5 0 R /F1 8 0 R /F2 << /Type /Font /Subtype /Type1 \
                     /BaseFont /Helvetica >> >>"
        .into();
    let ls = std::fs::read(format!(
        "{ROOT}/ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf"
    ))
    .unwrap();
    let widths = vec!["556"; 95].join(" ");
    pdf.objects.push(
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTest /Encoding /WinAnsiEncoding \
             /FirstChar 32 /LastChar 126 /Widths [{widths}] /FontDescriptor 6 0 R >>"
        )
        .into_bytes(),
    );
    pdf.objects.push(
        b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 32 /FontBBox [-200 -300 1200 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>"
            .to_vec(),
    );
    pdf.objects.push(stream("", &ls));
    pdf.objects.push(
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
           /CharProcs << /a 9 0 R /b 10 0 R >> /Encoding << /Differences [72 /a /b] >> \
           /FirstChar 72 /LastChar 73 /Widths [600 "
            .iter()
            .chain(E30.as_bytes())
            .chain(b"] >>")
            .copied()
            .collect(),
    );
    pdf.objects
        .push(stream("", b"600 0 0 0 500 700 d1 0 0 500 700 re f"));
    pdf.objects.push(stream(
        "",
        format!("{E30} 0 d0 2 Tr 0 0 {E39} 1 re B").as_bytes(),
    ));
    pdf.bytes()
}

fn show(rng: &mut Lcg) -> String {
    let n = |rng: &mut Lcg| rng.pick(NUMBERS).to_string();
    let mut s = String::from("BT ");
    s.push_str(&format!("/F{} {} Tf ", rng.next() % 3, n(rng)));
    s.push_str(&format!("{} Tr ", rng.next() % 8));
    for op in ["Tc", "Tw", "Tz", "Ts", "TL"] {
        if rng.next().is_multiple_of(3) {
            s.push_str(&format!("{} {op} ", n(rng)));
        }
    }
    let m: Vec<String> = (0..6).map(|_| n(rng)).collect();
    s.push_str(&format!("{} Tm ", m.join(" ")));
    let text = match rng.next() % 5 {
        0 => "(HIHamb) Tj ".to_string(),
        1 => format!("[(Ha) {E30} (mb) -{E39} (HI) 250] TJ "),
        2 => "(Hm) ' ".to_string(),
        3 => format!("{E30} -{E39} (HI) \" "),
        _ => format!("T* (H) Tj {E39} 0 Td (I) Tj "),
    };
    s.push_str(&text);
    s.push_str("ET ");
    if rng.next().is_multiple_of(4) {
        format!("q {} 0 0 {} 0 0 cm {s}Q ", n(rng), n(rng))
    } else {
        s
    }
}

#[test]
#[ignore]
fn random_text_shows() {
    // A page without the random parts is drawn: otherwise the check exercises nothing.
    {
        let bytes = page("BT /F0 12 Tf 10 10 Td (Hamb) Tj /F1 12 Tf (HI) Tj /F2 12 Tf (H) Tj ET");
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        if let Err(e) = render(&doc, &page, &Options::new(72)) {
            panic!("{e}");
        }
    }
    let mut rng = Lcg(0x5118_a9a9);
    let mut outcomes = std::collections::BTreeMap::new();
    for _ in 0..10_000 {
        let content: String = (0..10).map(|_| show(&mut rng)).collect();
        let bytes = page(&content);
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let key = match render(&doc, &page, &Options::new(72)) {
            Ok(_) => "Ok".to_string(),
            Err(ifpdf_render::Error::NotReady(missing)) => {
                let kinds: std::collections::BTreeSet<String> = missing
                    .iter()
                    .map(|m| format!("{}: {:?} {:?}", m.task, m.features, m.kinds))
                    .collect();
                format!("не умеем: {kinds:?}")
            }
            Err(e) => e.code().to_string(),
        };
        *outcomes.entry(key).or_insert(0u32) += 1;
    }
    eprintln!("100 000 shows (10 000 pages): {outcomes:?}");
}
