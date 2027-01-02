//! The operator scanner: the stream end classes are the same as the interpreter's; inline
//! images; 'whether the stream touches the state at the top level'; the resource operand
//! names.
mod common;

use common::{Event, Page, Recorder, has, open, run};
use ifpdf_content::edit::{NameUse, OpTarget, Rewrite, Scan, Scope, operators, scan, scan_buffer};
use ifpdf_content::{Interpreter, Options, Outcome, Pos, Span, StreamRef};
use ifpdf_model::{Category, Dict, EditOptions, ErrorKind, Name, ObjId};

fn scanned(page: &Page) -> Scan {
    let doc = open(&page.bytes());
    let first = doc.page(1).unwrap().unwrap();
    scan(&doc, &first).unwrap()
}

/// The outcome of page 1 under the gs reading.
fn run_gs(bytes: &[u8]) -> Outcome {
    let doc = open(bytes);
    let read = Interpreter::new(&doc, Options::default()).expect("interpreter");
    let mut interpreter = read.value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let outcome = interpreter.run(&page, &mut Recorder::default());
    outcome.expect("a run without a refusal")
}

fn names(scan: &Scan) -> Vec<(Category, String)> {
    scan.names
        .iter()
        .map(|used| {
            (
                used.category,
                String::from_utf8(used.name.as_bytes().to_vec()).unwrap(),
            )
        })
        .collect()
}

/// The stream end class in the scanner and in the interpreter (`run.rs`, `finish`): the scanner
/// flag is raised if and only if the interpreter writes a warning of the class.
#[test]
fn end_classes_match_the_interpreter() {
    type Flag = fn(&Scan) -> bool;
    let classes: [(&str, Flag, &str); 8] = [
        (
            "operands without an operator",
            |s| s.operands,
            "operands without an operator at the end of the stream",
        ),
        (
            "unclosed path",
            |s| s.path,
            "unclosed path at the end of the stream",
        ),
        ("BX without EX", |s| s.compat > 0, "BX without EX"),
        (
            "BMC without EMC",
            |s| s.marks > 0,
            "BMC/BDC without EMC at the end of the page content",
        ),
        (
            "BT без ET",
            |s| s.text,
            "BT without ET at the end of the page content",
        ),
        (
            "q without Q",
            |s| s.depth > 0,
            "q without Q at the end of the page content",
        ),
        (
            "truncated string",
            |s| s.broken,
            "unclosed string at the end of the stream",
        ),
        ("extra Q", |s| s.lowest < 0, "Q without q: skipped"),
    ];
    let inputs: [(&str, &[u8]); 9] = [
        ("чисто", b"q 0 g 0 0 10 10 re f Q"),
        ("операнды", b"0 g 1 0 0"),
        ("путь", b"0 0 m 10 10 l"),
        ("BX", b"BX 0 g"),
        ("BMC", b"/Tag BMC 0 g"),
        ("BT", b"BT /F1 12 Tf"),
        ("q", b"q q 0 g Q"),
        ("строка", b"BT (abc"),
        ("extra Q", b"q Q Q 0 g"),
    ];
    let resources = b"<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    for (label, content) in inputs {
        let page = Page::new(content, resources);
        let scan = scanned(&page);
        let (outcome, _) = run(&page.bytes());
        for (class, flag, text) in &classes {
            let code_hit =
                has(&outcome, "pdf.content", text) || has(&outcome, "pdf.gs_repair", text);
            assert_eq!(
                flag(&scan),
                code_hit,
                "input '{label}', class '{class}': scanner {:?}, interpreter {:?}",
                scan,
                outcome
                    .warnings
                    .iter()
                    .chain(&outcome.repairs)
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// An inline image without a filter with a named `/CS` from the resources (3 components): the end
/// of the data is by length, `EI` inside the data does not cut it off, as in the interpreter.
#[test]
fn inline_image_by_components() {
    let resources = b"<< /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> \
        /ExtGState << /GS1 << /LW 2 >> >> >>";
    // 2 × 1 pixels of RGB with 8 bits: 6 bytes, among them ' EI '.
    let content = b"q 2 0 0 1 0 0 cm BI /W 2 /H 1 /CS /CS0 /BPC 8 ID a EI z EI Q /GS1 gs";
    let page = Page::new(content, resources);
    let scan = scanned(&page);
    assert!(scan.unknown.is_empty(), "{scan:?}");
    assert!(!scan.broken && !scan.operands);
    assert_eq!(
        names(&scan),
        [
            (Category::ColorSpace, "CS0".to_string()),
            (Category::ExtGState, "GS1".to_string())
        ]
    );
    assert!(scan.touches, "gs at the top level");
    let (outcome, _) = run(&page.bytes());
    assert!(
        !has(&outcome, "pdf.gs_repair", "") && !has(&outcome, "pdf.content", ""),
        "{:?}",
        outcome.warnings
    );
    // The space is unknown (not in the resources): the end is searched by `EI`: the data is cut at
    // the first ' EI ', the tail `z` is an unknown operator.
    let page = Page::new(content, b"<< /ExtGState << /GS1 << /LW 2 >> >> >>");
    let scan = scanned(&page);
    assert_eq!(scan.unknown.len(), 1, "{scan:?}");
    // With a filter, by `inline_end` without a length.
    let content = b"BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 61> EI 0 g";
    let scan = scanned(&Page::new(content, b"<< >>"));
    assert!(scan.unknown.is_empty() && !scan.broken, "{scan:?}");
    assert!(scan.touches);
    // Without `EI` and with nothing but white-space after the data: cut off.
    let scan = scanned(&Page::new(b"BI /W 1 /H 1 /CS /G /BPC 8 ID a\n", b"<< >>"));
    assert!(scan.broken);
}

/// The top level (R10): state operators outside `q` 'touch', inside `q … Q` do not.
#[test]
fn top_level_state() {
    let touching: [&[u8]; 6] = [
        b"2 0 0 2 0 0 cm",
        b"BT /F1 12 Tf ET",
        b"BT 0 -14 TD ET",
        b"BT 1 2 (x) \" ET",
        b"0 0 10 10 re W n",
        b"q Q 1 0 0 RG",
    ];
    let quiet: [&[u8]; 4] = [
        b"q 2 0 0 2 0 0 cm /F1 12 Tf 0 0 10 10 re W n 1 w Q",
        b"BT 0 0 Td (x) Tj ET",
        b"0 0 10 10 re f",
        b"",
    ];
    let resources = b"<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    for content in touching {
        let scan = scanned(&Page::new(content, resources));
        assert!(scan.touches, "{}", String::from_utf8_lossy(content));
    }
    for content in quiet {
        let scan = scanned(&Page::new(content, resources));
        assert!(!scan.touches, "{}", String::from_utf8_lossy(content));
    }
}

/// The operand names by category; `#xx` is expanded; the device names and `Pattern` at `cs` are not
/// resources; the second operand of `BDC` is a `Properties` name.
#[test]
fn resource_names_by_category() {
    let content = b"/F#31 12 Tf /F1 10 Tf /X1 Do /GS1 gs /CS1 cs /DeviceRGB CS /Pattern cs \
        /P1 scn 0.5 /P2 SCN /Sh1 sh /OC /MC0 BDC EMC /Span << /A 1 >> BDC EMC /OC /MC1 DP \
        BI /W 1 /H 1 /CS /CS2 /BPC 8 /F /AHx ID 00> EI BI /W 1 /H 1 /CS /RGB /BPC 8 /F /AHx ID 000000> EI";
    let scan = scanned(&Page::new(content, b"<< >>"));
    let expected: Vec<(Category, String)> = [
        (Category::Font, "F1"),
        (Category::XObject, "X1"),
        (Category::ExtGState, "GS1"),
        (Category::ColorSpace, "CS1"),
        (Category::Pattern, "P1"),
        (Category::Pattern, "P2"),
        (Category::Shading, "Sh1"),
        (Category::Properties, "MC0"),
        (Category::Properties, "MC1"),
        (Category::ColorSpace, "CS2"),
    ]
    .into_iter()
    .map(|(category, name)| (category, name.to_string()))
    .collect();
    assert_eq!(names(&scan), expected);
    assert!(scan.unknown.is_empty());
    // The place is from the first operand to the end of the operator.
    let first = &scan.names[0];
    assert_eq!(first.span.from.offset, 0);
    assert_eq!(first.span.to.offset, b"/F#31 12 Tf".len() as u64);
}

/// An unknown operator outside `BX … EX` goes to `unknown`, inside it does not; the places of the
/// `/Contents` parts are by parts.
#[test]
fn unknown_operators_and_parts() {
    let page = Page::parts(&[b"0 g foo", b"BX bar EX 1 g baz"], b"<< >>");
    let scan = scanned(&page);
    assert_eq!(scan.unknown.len(), 2);
    let second = scan.unknown[1];
    assert_eq!(second.from.stream.id().num, 41);
    assert_eq!(second.from.offset, b"BX bar EX 1 g ".len() as u64);
}

/// A page and a buffer of the same bytes give the same answers in every field, but for the stream
/// of the places; a name that is used again is listed by its first place.
#[test]
fn a_buffer_scans_as_a_page() {
    let place = |content: &str, word: &str, stream| {
        let from = content.find(word).unwrap() as u64;
        let at = |offset| Pos { stream, offset };
        Span {
            from: at(from),
            to: at(from + word.len() as u64),
        }
    };
    let check = |content: &str, expected: &dyn Fn(StreamRef) -> Scan| {
        let page = Page::new(content.as_bytes(), b"<< >>");
        let doc = open(&page.bytes());
        let found = scanned(&page);
        let stream = found.unknown[0].from.stream;
        assert!(matches!(stream, StreamRef::Contents { part: 0, .. }));
        assert_eq!(found, expected(stream), "page: {content}");
        let found = scan_buffer(&doc, content.as_bytes(), &Dict::default());
        let stream = StreamRef::Object(ObjId::new(0, 0));
        assert_eq!(found, expected(stream), "buffer: {content}");
    };
    let content = "Q EMC EX ET foo q q Q /GS1 gs 1 w /GS1 gs BT /P BMC /P BMC BX bar 0 0 m 7 % end";
    check(content, &|stream| Scan {
        depth: 1,
        lowest: -1,
        text: true,
        text_unbalanced: true,
        marks: 2,
        lowest_marks: -1,
        compat: 1,
        extra_ex: true,
        path: true,
        operands: true,
        broken: false,
        touches: false,
        names: vec![NameUse {
            category: Category::ExtGState,
            name: Name::new(b"GS1".to_vec()),
            span: place(content, "/GS1 gs", stream),
        }],
        unknown: vec![place(content, "foo", stream)],
        comment: true,
    });
    let content = "1 w foo (cut";
    check(content, &|stream| Scan {
        broken: true,
        touches: true,
        unknown: vec![place(content, "foo", stream)],
        ..Scan::default()
    });
}

/// The first 1,024 unknown operators are listed; what stands after them still counts for the rest.
#[test]
fn unknown_operators_are_listed_up_to_their_number() {
    let content = format!("{}q", "foo ".repeat(1_025));
    let found = scanned(&Page::new(content.as_bytes(), b"<< >>"));
    assert_eq!(found.unknown.len(), 1_024);
    assert_eq!(found.unknown[1_023].from.offset, 4 * 1_023);
    assert_eq!(found.depth, 1);
}

/// The data length of an inline image is the interpreter's count: an unusual bit depth, zero, huge
/// sizes: the data boundary is the same as the interpreter's (it writes 'unknown operator z' if it
/// cuts the data at the first ' EI '), without a panic.
#[test]
fn inline_length_matches_the_interpreter() {
    let dicts: [&str; 10] = [
        "/W 2 /H 1 /CS /RGB /BPC 8",
        "/W 2 /H 1 /CS /RGB /BPC 3",
        "/W 2 /H 1 /CS /RGB /BPC 0",
        "/W 2 /H 1 /CS /RGB /BPC 16",
        "/W 2 /H 1 /CS /RGB /BPC 8.5",
        "/W 6 /H 1 /CS /G /BPC 8",
        "/W 100000000000000 /H 100000000000000 /CS /CMYK /BPC 16",
        "/W 2 /H 1 /IM true",
        "/W 48 /H 1 /IM true /BPC 1",
        // `/L` holds at the second `EI`; the stray `]` is passed over by the gs reading only.
        "/W 2 /H 1 /CS /RGB /BPC 8 ] /F /RL /L 6",
    ];
    for dict in dicts {
        let content = format!("BI {dict} ID a EI z EI 0 g");
        let page = Page::new(content.as_bytes(), b"<< >>");
        let scan = scanned(&page);
        let outcome = if dict.contains(']') {
            run_gs(&page.bytes())
        } else {
            run(&page.bytes()).0
        };
        let split = has(&outcome, "pdf.content", "unknown operator z")
            || has(&outcome, "pdf.gs_repair", "unknown operator z")
            || has(&outcome, "pdf.gs_reading", "unknown operator z");
        assert_eq!(
            !scan.unknown.is_empty(),
            split,
            "{dict}: scanner {:?}, interpreter {:?}",
            scan.unknown,
            outcome
                .warnings
                .iter()
                .chain(&outcome.repairs)
                .collect::<Vec<_>>()
        );
    }
}

/// An unfiltered inline image of 12 W·H bytes whose `EI` is not at them: the scanner resumes where
/// the interpreter resumes, so the name and the operator inside the image bytes are neither a
/// resource use nor an operator for either, and what follows is content for both. An operator glued
/// to `EI` is no part of the span of the image: the next operator for both.
///
#[test]
fn inline_read_past_ei_resumes_with_the_interpreter() {
    let cases: [(&str, &str, &str, bool); 4] = [
        // The first `EI` before the W·H bytes, after them, after a `BI`, glued to `Q`.
        ("a EI /A gs x z", "W·H bytes taken past EI", "z", false),
        (
            "abc /A gs kl /A gs x EI z",
            "8 bytes after its W·H bytes skipped",
            "z",
            false,
        ),
        (
            "abc /A gs kl x BI /W 1 /H 1 /CS /G /BPC 8 ID c EI z",
            "content read on after its W·H bytes",
            "xz",
            false,
        ),
        (
            "abc /A gs klEIQ z",
            "inline image ended by EIQ: read as EI Q",
            "z",
            false,
        ),
    ];
    for (data, note, expected, broken) in cases {
        let content = format!("BI /W 2 /H 1 /CS /RGB /BPC 16 ID {data}");
        let page = Page::new(content.as_bytes(), b"<< >>");
        let scan = scanned(&page);
        let (outcome, _) = run(&page.bytes());
        let said = |text: &str| {
            let mut notes = outcome.warnings.iter().chain(&outcome.repairs);
            notes.any(|warning| warning.text.contains(text))
        };
        assert!(said(note), "{data}: {:?}", outcome.repairs);
        let unknown = |name: &char| said(&format!("unknown operator {name}"));
        assert_eq!(
            ['x', 'z'].iter().filter(|n| unknown(n)).collect::<String>(),
            expected,
            "{data}: interpreter"
        );
        assert_eq!(scan.broken, broken, "{data}");
        if !broken {
            assert!(names(&scan).is_empty(), "{data}: {:?}", names(&scan));
            let bytes = content.as_bytes();
            let at = |span: &ifpdf_content::Span| char::from(bytes[span.from.offset as usize]);
            assert_eq!(
                scan.unknown.iter().map(at).collect::<String>(),
                expected,
                "{data}: scanner"
            );
        }
    }
}

/// The end of a stream in a comment without a line end (ISO 32000-2, 7.2.4): `Scan::comment`; a comment closed
/// by a line end and a `%` in a string do not. For a page, by the last part (the parts are joined
/// by LF).
#[test]
fn trailing_comment() {
    let cases: [(&[&[u8]], bool); 6] = [
        (&[b"0 g % comment"], true),
        (&[b"0 g % comment\n"], false),
        (&[b"0 g % one\r% two"], true),
        (&[b"(%) Tj"], false),
        (&[b"0 g % comment", b"1 g"], false),
        (&[b"0 g", b"1 g %"], true),
    ];
    for (parts, comment) in cases {
        let scan = scanned(&Page::parts(parts, b"<< >>"));
        assert_eq!(scan.comment, comment, "{parts:?}");
    }
}

/// An integer beyond 64 bits, which the interpreter reads as a real, does not end the scan: the
/// operators after it are read. A reference beyond the gs range, where the interpreter drops the
/// operands before it, ends it.
#[test]
fn integer_beyond_64_bits_does_not_end_the_scan() {
    let long = "9".repeat(39);
    for (operand, broken) in [(long.clone(), false), (format!("{long} 0 R"), true)] {
        let content = format!("q {operand} w /Im Do");
        let page = Page::new(content.as_bytes(), b"<<>>");
        let scan = scanned(&page);
        assert_eq!(scan.broken, broken, "{scan:?}");
        let used = [(Category::XObject, "Im".to_string())];
        assert_eq!(names(&scan), used[usize::from(broken)..], "{scan:?}");
    }
}

/// The end of an inline image is one place for the interpreter and for the editor, whatever the
/// interpreter makes of its dictionary: a stray `]` is refused by the plain reading and passed over
/// by the gs one, with `/L` over an inner `EI` and without a filter; coded data with an inner `EI`
/// and with bytes after their end; an operator glued to that `EI`. So an edit after the image is
/// accepted.
#[test]
fn the_editor_ends_an_image_where_the_interpreter_does() {
    let images: [(&str, &[u8], &str); 6] = [
        (
            "/W 5 /H 1 /CS /G /BPC 8 ] /F /RL /L 7",
            b"\x04a EI \x80",
            "",
        ),
        ("/W 5 /H 1 /CS /G /BPC 8 /F /RL", b"\x04a EI \x80", ""),
        ("/W 2 /H 1 /CS /G /BPC 8 /F /RL", b"\x01ab\x80xyz", ""),
        (
            "/W 18 /H 1 /CS /CS0 /BPC 8 ]",
            b"ab EI 1 0 0 rg cdefghijklmnopqrstuvwxyzabcdefghijklmno",
            "",
        ),
        ("/W 2 /H 1 /CS /G /BPC 8 /F /RL", b"\x01ab\x80", "q"),
        ("/W 2 /H 1 /CS /G /BPC 8 ] /F /RL", b"\x01ab\x80", "q"),
    ];
    let resources = b"<< /ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >> >>";
    for (keys, data, glued) in images {
        let tail = format!(" EI{glued} 0 0 1 rg");
        let content = [b"BI ", keys.as_bytes(), b" ID ", data, tail.as_bytes()].concat();
        let colour = (content.len() - b"0 0 1 rg".len()) as u64;
        let after = colour - 1 - glued.len() as u64;
        let bytes = Page::new(&content, resources).bytes();
        let mut doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let records = operators(&doc, OpTarget::Page(&page)).unwrap();
        let named: Vec<_> = records.iter().map(|op| op.name.as_slice()).collect();
        let expected: &[&[u8]] = match glued {
            "" => &[b"BI", b"rg"],
            _ => &[b"BI", b"q", b"rg"],
        };
        assert_eq!(named, expected, "{keys}");
        assert_eq!(records[0].span.to.offset, after, "{keys}: editor");
        for gs in [false, true] {
            let mut interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
            interpreter.set_gs_reading(gs);
            let mut sink = Recorder::default();
            interpreter.run(&page, &mut sink).unwrap();
            let ran: Vec<_> = (sink.events.iter())
                .filter_map(|event| match event {
                    Event::Operator { name, span, .. } => Some((name.as_slice(), *span)),
                    _ => None,
                })
                .collect();
            let (last, before) = ran.split_last().unwrap();
            assert_eq!(
                (last.0, last.1.from.offset),
                (&b"rg"[..], colour),
                "{keys}, gs {gs}"
            );
            // The plain reading refuses the image with the stray `]` and tells no `BI`.
            for (name, span) in before {
                let end = if *name == b"BI" { after } else { colour - 1 };
                assert_eq!(span.to.offset, end, "{keys}, gs {gs}");
            }
            let ran = before.iter().filter(|(name, _)| *name == b"q").count();
            assert_eq!(ran, glued.len(), "{keys}, gs {gs}");
        }
        drop(page);
        let mut rewrite = Rewrite::new();
        let at = records[records.len() - 1].span.from;
        rewrite.insert(Scope::Page(1), at, b"0 g ".to_vec());
        rewrite
            .apply(&mut doc, &EditOptions::default())
            .expect(keys);
    }
}

/// A space over 10^6 `/Components` costs the scan its steps once where an object holds it,
/// and at each image where the resources do: 1,000 images end with `Limit`.
#[test]
fn a_heavy_space_of_inline_images_has_a_count() {
    // Nine bytes of data for three components; by another size the image ends at the first `EI`, and
    // `cde` is an unknown operator.
    let content = "BI /W 3 /H 1 /CS /S /BPC 8 ID ab EI cde EI\n".repeat(1_000);
    let components = |count: usize| format!("[{}]", "0 ".repeat(count));
    let space = |components: &str| {
        format!(
            "[/DeviceN [/A /B /C] /DeviceGray 6 0 R << /Process << /ColorSpace /DeviceCMYK /Components {components} >> >>]"
        )
    };
    let page = |resources: &str| {
        let function = "<< /FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1] /Length 9 >>\nstream\n{pop pop}\nendstream";
        Page::new(
            content.as_bytes(),
            format!("<</ColorSpace <</S {resources}>>>>").as_bytes(),
        )
        .obj(5, space("7 0 R").as_bytes())
        .obj(6, function.as_bytes())
        .obj(7, components(999_999).as_bytes())
    };
    let found = scanned(&page("5 0 R"));
    assert!(!found.broken && found.unknown.is_empty(), "{found:?}");
    // The whole space is in the resources: no object is read for it, its elements alone count. The
    // page object is one of 10^6 items at most.
    let doc = open(&page(&space(&components(990_000))).bytes());
    let first = doc.page(1).unwrap().unwrap();
    let error = scan(&doc, &first).expect_err("the steps of the call");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    let text = "colour spaces of inline images";
    assert!(error.message.contains(text), "{error:?}");
}
