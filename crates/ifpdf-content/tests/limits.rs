//! The limits of the security review of S1-12: the join of `/Contents` parts with repeats, the
//! number of different warnings, the lexer bytes and the glyphs with region repeats. The limits are
//! small so that the boundary is checked exactly: the limit value is `Ok`, one more is `Limit`.
mod common;

use std::collections::BTreeMap;

use common::*;
use ifpdf_content::{Limits, Options};
use ifpdf_model::ErrorKind;

fn options(limits: Limits) -> Options {
    Options {
        limits,
        ..Options::default()
    }
}

fn quiet() -> Recorder {
    Recorder {
        quiet: true,
        ..Recorder::default()
    }
}

/// A page whose `/Contents` is `times` references to one stream `part`.
fn repeated_parts(part: &[u8], times: usize) -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    let refs = vec!["5 0 R"; times].join(" ");
    objects.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents [{refs}]>>"
        )
        .into_bytes(),
    );
    objects.insert(5, stream(b"", part));
    build(&objects, b"")
}

/// The repeats of one part are unpacked once, but the join grows with each: its length with the
/// repeats (the part and an LF for each repeat) is within `decoded`.
#[test]
fn repeated_contents_parts_count_against_decoded() {
    let mut part = b"%".to_vec();
    part.extend(std::iter::repeat_n(b'x', 998));
    part.push(b'\n');
    let limits = Limits {
        decoded: 9 * (part.len() + 1),
        ..Limits::default()
    };
    let fits = run_with(&repeated_parts(&part, 9), options(limits), &mut quiet())
        .expect("nine repeats — within the limit");
    assert_eq!(
        fits.spent.decoded,
        part.len(),
        "the part is decompressed once"
    );
    let error = run_with(&repeated_parts(&part, 10), options(limits), &mut quiet())
        .expect_err("ten repeats — beyond the merge limit");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("joining"), "{error:?}");
}

/// N different names of unknown operators give not more than `Limits::warnings` entries and one
/// summary per code with the count of the rest.
#[test]
fn distinct_warnings_are_capped() {
    let names: Vec<String> = (0..300).map(|index| format!("x{index}")).collect();
    let content = names.join(" ");
    let page = Page::new(content.as_bytes(), b"<<>>");
    let limits = Limits {
        warnings: 100,
        ..Limits::default()
    };
    let outcome = run_with(&page.bytes(), options(limits), &mut quiet()).expect("run");
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert_eq!(outcome.repairs.len(), 101, "100 entries and one summary");
    for (repair, name) in outcome.repairs.iter().zip(&names).take(100) {
        assert!(
            repair.text.contains(&format!("unknown operator {name}:")),
            "{repair:?}"
        );
    }
    let summary = outcome.repairs.last().expect("summary");
    assert_eq!(summary.code, "pdf.gs_repair");
    assert!(summary.text.ends_with(": 200"), "{summary:?}");
    // Without the limit the same 300 entries.
    let all = run_with(&page.bytes(), Options::default(), &mut quiet()).expect("run");
    assert_eq!(all.repairs.len(), 300);
}

/// A form where a comment and an inline image with a filter (the `EI` search goes through the data)
/// is called `calls` times.
fn form_called(calls: usize) -> (Vec<u8>, usize, usize) {
    let mut body = b"%".to_vec();
    body.extend(std::iter::repeat_n(b'x', 500));
    body.extend_from_slice(
        b"\nq 20 0 0 20 0 0 cm BI /W 2 /H 2 /BPC 8 /CS /G /F /AHx ID 00ff80c0> EI Q\n",
    );
    let content = vec!["/F Do"; calls].join(" ");
    let page = Page::new(content.as_bytes(), b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(&body, Some(b"<<>>"), b""));
    (page.bytes(), content.len(), body.len())
}

/// `spent.bytes` is all the bytes of the streams as many times as they are executed: a page once, a
/// form at every `Do`.
#[test]
fn lexed_bytes_count_every_form_call() {
    let (bytes, page, form) = form_called(3);
    let (outcome, _) = run(&bytes);
    assert_eq!(outcome.spent.bytes, (page + 3 * form) as u64);
    let exact = Limits {
        bytes: (page + 3 * form) as u64,
        ..Limits::default()
    };
    run_with(&bytes, options(exact), &mut quiet()).expect("exactly the limit — Ok");
    let less = Limits {
        bytes: exact.bytes - 1,
        ..Limits::default()
    };
    let error = run_with(&bytes, options(less), &mut quiet()).expect_err("one byte less");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("lexer byte"), "{error:?}");
}

/// `spent.glyphs` are the glyphs shown, hidden ones and those in form repeats included.
#[test]
fn glyphs_count_hidden_and_repeated() {
    let font = b"/Font <</F1 <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>";
    let resources = [
        b"<<".as_slice(),
        font,
        b" /XObject <</F 10 0 R>> /Properties <</oc1 20 0 R>>>>",
    ]
    .concat();
    let form_resources = [b"<<".as_slice(), font, b">>"].concat();
    let page = Page::new(
        b"/F Do /F Do /OC /oc1 BDC BT /F1 10 Tf 10 10 Td (xyz) Tj ET EMC",
        &resources,
    )
    .obj(
        10,
        &form(
            b"BT /F1 10 Tf 10 10 Td (abcde) Tj [(ab) 5 (c)] TJ ET",
            Some(&form_resources),
            b"",
        ),
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>");
    let bytes = page.bytes();
    let (outcome, _) = run(&bytes);
    assert_eq!(outcome.spent.glyphs, 2 * (5 + 3) + 3);
    let exact = Limits {
        glyphs: 19,
        ..Limits::default()
    };
    run_with(&bytes, options(exact), &mut quiet()).expect("exactly the limit — Ok");
    let less = Limits {
        glyphs: 18,
        ..Limits::default()
    };
    let error = run_with(&bytes, options(less), &mut quiet()).expect_err("one glyph less");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("glyph limit"), "{error:?}");
}

/// A page with a Type0 `Identity-H`, the descendant has `/W [1 [n numbers]]`.
fn wide_w(n: usize) -> Vec<u8> {
    let widths = vec!["500"; n].join(" ");
    let font = format!(
        "<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /W [1 [{widths}]]>>]>>"
    );
    Page::new(
        b"BT /F 10 Tf <0001> Tj ET",
        format!("<</Font <</F {font}>>>>").as_bytes(),
    )
    .bytes()
}

/// The weight of the `/W` index in `held` is by the element size (the number is exact and by the gs
/// reading), not set by hand (security review of S1-18): 10⁵ widths cost not less than 10⁵ ×
/// `size_of::<(f64, f32)>()` bytes, and a `held` limit between half and the full weight is `Limit`.
#[test]
fn cid_widths_weigh_by_element_size() {
    let n = 100_000;
    let element = std::mem::size_of::<(f64, f32)>();
    let base = run_with(&wide_w(1), Options::default(), &mut quiet()).unwrap();
    let full = run_with(&wide_w(n + 1), Options::default(), &mut quiet()).unwrap();
    let grown = full.spent.held - base.spent.held;
    assert!(grown >= n * element, "{grown} < {n} × {element}");
    let limits = Limits {
        held: base.spent.held + n * element * 3 / 4,
        ..Limits::default()
    };
    let error = run_with(&wide_w(n + 1), options(limits), &mut quiet())
        .expect_err("the weight of /W beyond the held limit");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
}

/// S1-315, T9: each OCMD pays for the array its reading walks, behind a link object of its own too,
/// at `/OCGs` and at `/VE`.
#[test]
fn membership_walks_are_charged() {
    let spent = |key: &str, count: u32| {
        let mut properties = String::new();
        let mut content = String::new();
        let mut page = Page::new(b"", b"");
        for at in 0..count {
            properties.push_str(&format!("/m{at} {} 0 R ", 100 + at));
            content.push_str(&format!("/OC /m{at} BDC EMC "));
            let ocmd = format!("<</Type /OCMD /{key} {} 0 R>>", 200 + at);
            page = page.obj(100 + at, ocmd.as_bytes());
            page = page.obj(200 + at, b"30 0 R");
        }
        page.content = vec![content.into_bytes()];
        page.resources = format!("<</Properties <<{properties}>>>>").into_bytes();
        let operator = if key == "VE" { "/Or " } else { "" };
        let array = format!("[{operator}{}]", "20 0 R ".repeat(1000));
        let page = page
            .obj(20, b"<</Type /OCG /Name (L)>>")
            .obj(30, array.as_bytes())
            .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <<>>>>");
        run(&page.bytes()).0.spent.items
    };
    for key in ["OCGs", "VE"] {
        let (one, ten) = (spent(key, 1), spent(key, 10));
        assert!(ten >= one + 9 * 1000, "/{key}: {one}, {ten}");
    }
}
