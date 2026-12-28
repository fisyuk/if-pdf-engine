//! File names (R5) and the API option check — relations without gs.
//!

mod util;

use ifpdf_host::{NAME_MAX_BYTES, check_output_name};
use ifpdf_separate::names::{composite, decode_ink, ink, process, spot};
use util::*;

/// Without regard to the case of ASCII and Unicode — as on a case-insensitive volume.
fn folded(name: &str) -> String {
    name.to_lowercase()
}

/// Names without regard to case are distinct and each passes `output.name`.
fn distinct(names: &[String]) {
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        check_output_name(name).unwrap_or_else(|e| panic!("{name:?}: {e}"));
        assert!(
            seen.insert(folded(name)),
            "a repeat without regard to case: {name:?}"
        );
    }
}

/// `Die`/`DIE` and `cyan` with `Cyan` — different names, also without regard to case.
#[test]
fn case_variants_are_distinct() {
    let names = vec![
        process("p", 1, "Cyan", "tif"),
        spot("p", 1, 1, &ink(b"cyan"), "tif"),
        spot("p", 1, 2, &ink(b"Die"), "tif"),
        spot("p", 1, 3, &ink(b"DIE"), "tif"),
        composite("p", 1),
    ];
    distinct(&names);
    assert_eq!(names[0], "p1(Cyan).tif");
    assert_eq!(names[2], "p1s2(Die).tif");
    assert_eq!(names[4], "p1.tif");
}

/// The R5 write and its inverse: the characters written as `%XX`, Cyrillic, non-UTF-8 bytes.
#[test]
fn ink_record_round_trips() {
    let cases: [(&[u8], &str); 12] = [
        (b"100%", "100%25"),
        (b"a~b", "a%7Eb"),
        (b"a/b", "a%2Fb"),
        (b"a:b", "a%3Ab"),
        (b"\"q\"", "%22q%22"),
        (b"a\\b", "a%5Cb"),
        (b"bell\x07", "bell%07"),
        ("Лак".as_bytes(), "Лак"),
        (b"*?<>|", "%2A%3F%3C%3E%7C"),
        // U+0085 (C1) — `%XX` of its UTF-8 bytes.
        ("a\u{85}b".as_bytes(), "a%C2%85b"),
        // Not UTF-8: every byte ≥ 0x80 — `%XX`.
        (b"Pantone \xA9 1", "Pantone %A9 1"),
        (b"\xD0\xE0\x7F", "%D0%E0%7F"),
    ];
    for (name, want) in cases {
        let record = ink(name);
        assert_eq!(record, want, "{name:?}");
        assert_eq!(decode_ink(&record).as_deref(), Some(name), "{record}");
        let file = spot("p", 1, 1, &record, "tif");
        check_output_name(&file).unwrap_or_else(|e| panic!("{file:?}: {e}"));
    }
    // `~` in a write — only the truncation mark.
    assert_eq!(decode_ink("a~"), None);
}

/// An ink of 1,000 bytes — a name ≤ 255 bytes with `~`, also with a `prefix` of 64 bytes; the
/// truncation — at a character boundary or `%XX`.
#[test]
fn long_ink_is_cut_with_tilde() {
    let long_ascii = "A".repeat(1_000);
    let long_cyr = "Ж".repeat(500);
    let long_escaped = "%".repeat(400);
    let prefix64 = "x".repeat(64);
    for prefix in ["p", prefix64.as_str()] {
        for (k, name) in [&long_ascii, &long_cyr, &long_escaped]
            .into_iter()
            .enumerate()
        {
            for page in [1u32, 12, 123, 4_000_000_000] {
                let record = ink(name.as_bytes());
                let file = spot(prefix, page, 60 + k, &record, "png");
                assert!(file.len() <= NAME_MAX_BYTES, "{}", file.len());
                assert!(file.ends_with("~).png"), "{file}");
                check_output_name(&file).unwrap();
                let head = format!("{prefix}{page}s{}(", 60 + k);
                let cut = &file[head.len()..file.len() - "~).png".len()];
                assert!(record.starts_with(cut));
                // The boundary: a truncated write — whole tokens, parsing does not break.
                let decoded = decode_ink(cut).expect("whole tokens");
                assert!(name.as_bytes().starts_with(&decoded));
                // One more token does not fit.
                let next = record[cut.len()..].chars().next().unwrap();
                let token = if next == '%' { 3 } else { next.len_utf8() };
                assert!(file.len() + token > NAME_MAX_BYTES, "{file}");
            }
        }
    }
    // A name of exactly 255 bytes — without truncation.
    let head = "p1s1(".len() + ").tif".len();
    let exact = "B".repeat(NAME_MAX_BYTES - head);
    let file = spot("p", 1, 1, &exact, "tif");
    assert_eq!(file.len(), NAME_MAX_BYTES);
    assert!(!file.contains('~'));
}

/// 60 spot inks with a common name start — 64 different plate names (with the process ones).
#[test]
fn sixty_spots_with_common_head_are_distinct() {
    let head = "Pantone Reflex Blue C extended ".repeat(10);
    let mut names: Vec<String> = ["Cyan", "Magenta", "Yellow", "Black"]
        .iter()
        .map(|p| process("p", 1, p, "tif"))
        .collect();
    for k in 1..=60 {
        let name = format!("{head}{k}");
        names.push(spot("p", 1, k, &ink(name.as_bytes()), "tif"));
    }
    assert_eq!(names.len(), 64);
    distinct(&names);
    // The truncation is the same for all, what differs is the number `s<k>`.
    assert!(names[4..].iter().all(|n| n.contains('~')));
}

/// The API checks the options itself (principle 7): each error has its own code, before the sink
/// — there are no files in the sink; options without errors pass.
#[test]
fn api_checks_options() {
    let one = pdf(&[page("0 0 10 10", "0 0 0 1 k 0 0 5 5 re f")]);
    let check = |options: sep::Options, pdf: &[u8]| {
        let sink = Memory::default();
        let run = run_with(&engine(), &options, pdf, &sink, Default::default());
        if run.outcome.status == Status::Error {
            assert!(sink.files().is_empty(), "{options:?}");
        }
        (error_code(&run), error_text(&run))
    };
    let code = |options: sep::Options| check(options, &one).0;
    let at = |ppi: u32| sep::Options {
        ppi,
        ..Default::default()
    };
    let sep_code = Some("separate.ticket".to_string());
    for bad in [
        at(0),
        at(65_536),
        sep::Options {
            bits: sep::Bits::Sixteen,
            format: sep::Format::Jpeg,
            composite: false,
            ..at(72)
        },
        sep::Options {
            format: sep::Format::Jpeg,
            quality: 0,
            ..at(72)
        },
        sep::Options {
            format: sep::Format::Jpeg,
            quality: 101,
            ..at(72)
        },
        sep::Options {
            bits: sep::Bits::Sixteen,
            composite: true,
            ..at(72)
        },
        sep::Options {
            prefix: String::new(),
            ..at(72)
        },
        sep::Options {
            prefix: "a/b".into(),
            ..at(72)
        },
        sep::Options {
            prefix: "com".into(),
            ..at(72)
        },
        sep::Options {
            prefix: "x".repeat(65),
            ..at(72)
        },
    ] {
        assert_eq!(code(bad.clone()), sep_code, "{bad:?}");
    }
    let page_code = Some("separate.page".to_string());
    for pages in [vec![], vec![0], vec![1, 1], vec![2]] {
        let bad = sep::Options {
            pages: Some(pages),
            ..at(72)
        };
        assert_eq!(code(bad.clone()), page_code, "{bad:?}");
    }
    for good in [
        at(72),
        sep::Options {
            bits: sep::Bits::Sixteen,
            composite: false,
            ..at(72)
        },
        sep::Options {
            format: sep::Format::Jpeg,
            quality: 1,
            ..at(72)
        },
        sep::Options {
            prefix: "x".repeat(64),
            page_box: ifpdf_model::BoxKind::Trim,
            annotations: ifpdf_model::AnnotationChoice::None,
            ..at(72)
        },
        sep::Options {
            pages: Some(vec![1]),
            draft: true,
            ..at(72)
        },
    ] {
        assert_eq!(code(good.clone()), None, "{good:?}");
    }
    // A 0 × 0 raster (10 pt at 1 ppi) — `separate.size` before the render, with a hint, on the
    // 8-bit plates, the 1-bit plates and the 1-bit composite (gs draws no page under one pixel,
    // measure `p3d_tiny`), no file.
    let onebit = [
        sep::Options {
            composite: false,
            onebit: Some(sep::OneBit::Plates {
                compression: sep::OneBitCompression::None,
                screens: sep::Screens::new([1.0; 2]).unwrap(),
            }),
            ..at(1)
        },
        sep::Options {
            plates: false,
            onebit: Some(sep::OneBit::Composite {
                compression: sep::OneBitCompression::None,
                feature: false,
            }),
            ..at(1)
        },
    ];
    for options in [at(1)].into_iter().chain(onebit) {
        assert_eq!(
            check(options.clone(), &pdf(&[page("0 0 10 10", "")])),
            (
                Some("separate.size".to_string()),
                "page 1: raster 0 × 0 is empty; exclude the page with the pages field".to_string()
            ),
            "{options:?}"
        );
    }
}

/// A Separation with an empty name — its own plate (scene 9), the spot ink file
/// `<P><N>s<k>().tif`: the plate 255, M is empty (in gs — the alternate M 255).
///
#[test]
fn empty_ink_name_plate_file() {
    let content = "/X cs 1 scn 0 0 72 72 re f";
    let resources = "/ColorSpace << /X [/Separation / /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >>";
    let pdf = pdf(&[PageSpec {
        media: "0 0 72 72",
        resources,
        content,
    }]);
    let options = sep::Options {
        ppi: 72,
        ..Default::default()
    };
    let prefix = options.prefix.clone();
    let run = run(&engine(), options, &pdf);
    // The warning is the Ts5 entry (the standard and gs diverge), not a refusal.
    assert_eq!(run.outcome.status, Status::Warning, "{}", error_text(&run));
    assert!(
        run.outcome
            .messages
            .iter()
            .any(|m| m.text.contains(ifpdf_render::NAMES_BY_STANDARD)),
        "{:?}",
        run.outcome.messages
    );
    assert_eq!(ink(b""), "");
    let file = spot(&prefix, 1, 1, &ink(b""), "tif");
    assert_eq!(file, format!("{prefix}1s1().tif"));
    check_output_name(&file).unwrap_or_else(|e| panic!("{file:?}: {e}"));
    let files = names(&run);
    assert!(files.contains(&file), "{files:?}");
    assert_eq!(
        files
            .iter()
            .filter(|f| f.starts_with(&format!("{prefix}1s")))
            .count(),
        1,
        "{files:?}"
    );
    // Tone 1 is its own plate entirely; the alternate (M) is not painted.
    let area = 72 * 72;
    assert_eq!(
        tiff_ink(&output(&run, &file).bytes),
        Ink::U8(vec![255; area])
    );
    let magenta = process(&prefix, 1, "Magenta", "tif");
    assert_eq!(
        tiff_ink(&output(&run, &magenta).bytes),
        Ink::U8(vec![0; area])
    );
}
