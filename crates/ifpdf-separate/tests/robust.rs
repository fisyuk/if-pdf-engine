//! Robustness in ordinary `cargo test` — pages of 10 × 10 pt, `ppi` ≤ 72.
//!
//! - 2,000 byte replacements (the seed is in the test) in five synthetic PDFs through the API —
//!   `Ok` or an error, no panic (an API panic fails the test).

mod util;

use util::*;

/// A 64-bit Knuth LCG.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 11
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

fn no_panic(run: &Run, what: &str) {
    if run.outcome.status == Status::Error {
        let code = error_code(run).unwrap_or_default();
        assert_ne!(code, "internal.panic", "{what}");
    }
}

const MEDIA: &str = "0 0 10 10";

fn inputs() -> Vec<Vec<u8>> {
    vec![
        pdf(&[page(
            MEDIA,
            "0.2 0.4 0.6 0.8 k 1 1 6 6 re f 0.5 g 2 2 m 9 3 l 5 9 l h f*",
        )]),
        pdf(&[page(
            MEDIA,
            "q 2 2 6 6 re W n 1 0 0 0 k 0 0 m 10 5 l 0 10 l f Q 0 0 0 1 k 1 1 2 2 re f",
        )]),
        pdf(&[page(
            MEDIA,
            "0 0 1 0 k 1 1 m 9 1 9 9 1 9 c h f 1 0 0 1 2 2 cm 0.3 g 0 0 3 3 re f",
        )]),
        pdf(&[PageSpec {
            media: MEDIA,
            resources: FONT,
            content: "0 0 0 1 k 1 1 5 5 re f BT /F1 8 Tf 1 1 Td (a) Tj ET",
        }]),
        pdf(&[
            page(MEDIA, "1 0 0 0 k 0 0 5 5 re f"),
            page("0 0 10 8", "0 1 0 0 k 5 5 5 5 re f"),
        ]),
    ]
}

/// 2,000 byte replacements: 400 for each of the five files; the tickets alternate.
#[test]
fn byte_replacements_do_not_panic() {
    let mut rng = Lcg(0x5116_a8a8);
    let engine = engine();
    let tickets = [
        sep::Options {
            ppi: 72,
            ..Default::default()
        },
        sep::Options {
            ppi: 36,
            format: sep::Format::Png,
            bits: sep::Bits::Sixteen,
            composite: false,
            ..Default::default()
        },
        sep::Options {
            ppi: 72,
            format: sep::Format::Jpeg,
            draft: true,
            ..Default::default()
        },
        sep::Options {
            ppi: 50,
            draft: true,
            page_box: ifpdf_model::BoxKind::Crop,
            ..Default::default()
        },
    ];
    let mut outcomes = [0usize; 3];
    for (k, input) in inputs().iter().enumerate() {
        for n in 0..400 {
            let mut bytes = input.clone();
            let at = rng.below(bytes.len() as u64) as usize;
            bytes[at] = rng.below(256) as u8;
            let ticket = rng.pick(&tickets).clone();
            let run = run(&engine, ticket, &bytes);
            no_panic(&run, &format!("file {k}, replacement {n} at {at}"));
            outcomes[match run.outcome.status {
                Status::Ok => 0,
                Status::Warning => 1,
                Status::Error => 2,
            }] += 1;
        }
    }
    eprintln!(
        "A8: byte replacements — ok {}, warning {}, error {}",
        outcomes[0], outcomes[1], outcomes[2]
    );
    assert_eq!(outcomes.iter().sum::<usize>(), 2_000);
}
