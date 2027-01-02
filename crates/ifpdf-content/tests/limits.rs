//! The join of `/Contents` parts with repeats, the number of different warnings, the lexer bytes
//! and the glyphs with region repeats. The limits are small so that the boundary is checked
//! exactly: the limit value is `Ok`, one more is `Limit`.
mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use common::*;
use ifpdf_content::{ColorSpace, Interpreter, Limits, Options, Outcome};
use ifpdf_model::{Error, ErrorKind};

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
/// reading), not set by hand: 10⁵ widths cost not less than 10⁵ × `size_of::<(f64, f32)>()` bytes,
/// and a `held` limit between half and the full weight is `Limit`.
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

/// Each OCMD pays for the array its reading walks, behind a link object of its own too, at `/OCGs`
/// and at `/VE`.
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

/// The spaces of a run over one name object that byte 0 cuts share one ink, a `/Colorants` key
/// too, with and without the gs reading; the copy is charged to `held`.
#[test]
fn a_cut_name_is_one_ink() {
    let names = |cut: &str| {
        let name = format!("/{}{cut}x", "a".repeat(10_000));
        let tint = "/DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>";
        let resources = format!(
            "<</ColorSpace <</A [/Separation 5 0 R {tint}] /B [/Separation 5 0 R {tint}] /N [/DeviceN [5 0 R] {tint} 6 0 R] /M [/DeviceN [5 0 R] {tint} 6 0 R]>>>>"
        );
        let content: String = (["A", "B", "N", "M"].iter())
            .map(|space| format!("/{space} cs 1 scn 0 0 1 1 re f\n"))
            .collect();
        Page::new(content.as_bytes(), resources.as_bytes())
            .obj(5, name.as_bytes())
            .obj(
                6,
                format!("<</Colorants <</b{cut}y [/Separation /b {tint}]>>>>").as_bytes(),
            )
            .bytes()
    };
    let (cut, whole) = (names("#00"), names("0"));
    for gs in [false, true] {
        let run = |bytes: &[u8], held: usize| {
            let doc = open(bytes);
            let limits = Limits {
                held,
                ..Limits::default()
            };
            let mut interpreter = Interpreter::new(&doc, options(limits))
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(gs);
            let page = doc.page(1).expect("page").expect("page 1");
            let spaces = Rc::new(RefCell::new(Vec::new()));
            let seen = spaces.clone();
            let mut sink = quiet();
            sink.check = Some(Box::new(move |paint| {
                seen.borrow_mut().push(paint.state.fill.space.clone());
            }));
            let outcome = interpreter.run(&page, &mut sink)?;
            Ok::<_, ifpdf_model::Error>((outcome.spent.held, spaces.take()))
        };
        let (_, spaces) = run(&cut, Limits::default().held).expect("run");
        let [
            ColorSpace::Separation { name: first, .. },
            ColorSpace::Separation { name: second, .. },
            ColorSpace::DeviceN {
                names: third,
                colorants: key,
                ..
            },
            ColorSpace::DeviceN {
                names: fourth,
                colorants: again,
                ..
            },
        ] = [0, 1, 2, 3].map(|at| &*spaces[at])
        else {
            panic!("the spaces: {spaces:?}");
        };
        assert_eq!(first.as_bytes(), "a".repeat(10_000).as_bytes());
        for other in [second, &third[0], &fourth[0]] {
            assert!(first.shares(other), "gs reading {gs}");
        }
        assert_eq!(key[0].as_bytes(), b"b");
        assert!(key[0].shares(&again[0]), "the key, gs reading {gs}");

        let (held, _) = run(&whole, Limits::default().held).expect("run");
        run(&whole, held).expect("an uncut name takes no copy");
        let error = run(&cut, held).expect_err("the copy is charged");
        assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    }
}

/// A parse of a DeviceN is charged the elements of its lists past those a legal file holds, each
/// time. Three spaces over one shared list are parsed at `cs` and in the look-through of the
/// capacity: with the object itself, seven times.
#[test]
fn the_lists_of_a_device_n_are_charged_at_each_parse() {
    // The list of `count` elements, and the space over it.
    type Row = (usize, &'static str, fn(usize) -> String);
    let keys = |count: usize| {
        let keys: String = (0..count).map(|key| format!("/K{key} 0 ")).collect();
        format!("<<{keys}>>")
    };
    let rows: [Row; 3] = [
        (
            4,
            "[/DeviceN [/X /Y] /DeviceGray 6 0 R <</Process <</ColorSpace /DeviceCMYK /Components 5 0 R>>>>]",
            |count| format!("[{}]", "0 ".repeat(count)),
        ),
        (
            64,
            "[/DeviceN [/X /Y] /DeviceGray 6 0 R <</Colorants 5 0 R>>]",
            keys,
        ),
        (64, "[/DeviceN 5 0 R /DeviceGray 6 0 R]", |count| {
            format!("[{}]", "/X ".repeat(count))
        }),
    ];
    for (free, space, list) in rows {
        for gs in [false, true] {
            let items = |count: usize| {
                let resources = format!("<</ColorSpace <</A {space} /B {space} /C {space}>>>>");
                let bytes = Page::new(
                    b"/A cs 0 0 1 1 re f /B cs 0 0 1 1 re f /C cs 0 0 1 1 re f",
                    resources.as_bytes(),
                )
                .obj(5, list(count).as_bytes())
                .obj(6, b"<</FunctionType 4 /Domain [0 1] /Range [0 1] /Length 2>>stream\n{}\nendstream")
                .bytes();
                let doc = open(&bytes);
                let mut interpreter = Interpreter::new(&doc, Options::default())
                    .expect("interpreter")
                    .value;
                interpreter.set_gs_reading(gs);
                let page = doc.page(1).expect("page").expect("page 1");
                let outcome = interpreter.run(&page, &mut quiet()).expect("run");
                outcome.spent.items
            };
            let legal = items(free);
            assert_eq!(items(1000) - legal, 7 * (1000 - free), "{space}, gs {gs}");
            assert_eq!(legal - items(1), free - 1, "{space}, gs {gs}");
        }
    }
}

/// The outcome of a page under the gs reading, whose names inside a colour space are looked up in
/// the resources of the stream that sets it, with [`Limits::held`] of `held`.
fn gs_run(bytes: &[u8], held: usize, sink: &mut Recorder) -> Result<Outcome, Error> {
    let doc = open(bytes);
    let limits = Limits {
        held,
        ..Limits::default()
    };
    let mut interpreter = Interpreter::new(&doc, options(limits))?.value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page").expect("page 1");
    interpreter.run(&page, sink)
}

/// `forms` forms whose content begins with `set`. `/W` is the DeviceN of object 5, `/V` that of
/// object 7, and the alternate of both is the resource name `/X`:
/// in form n the object `alternate(n)`, one of the CalGray spaces 100, 101, ... with the gamma
/// 1.100, 1.101, ...
fn alternates(forms: u32, set: &str, alternate: fn(u32) -> u32) -> Vec<u8> {
    let names: String = (0..64).map(|at| format!("/S{at} ")).collect();
    let listed: String = (0..forms)
        .map(|at| format!("/F{at} {} 0 R ", 1000 + at))
        .collect();
    let content: String = (0..forms).map(|at| format!("/F{at} Do ")).collect();
    let drawn = format!("{set} 0 0 9 9 re f");
    let mut page = Page::new(
        content.as_bytes(),
        format!("<</XObject <<{listed}>>>>").as_bytes(),
    )
    .obj(5, format!("[/DeviceN [{names}] /X 6 0 R]").as_bytes())
    .obj(7, format!("[/DeviceN [{names}] /X 6 0 R]").as_bytes())
    .obj(6, b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>");
    for at in 0..forms {
        let own = 100 + alternate(at);
        let resources = format!("<</ColorSpace <</W 5 0 R /V 7 0 R /X {own} 0 R>>>>");
        page = page
            .obj(
                own,
                format!("[/CalGray <</WhitePoint [0.95 1 1.09] /Gamma 1.{own}>>]").as_bytes(),
            )
            .obj(
                1000 + at,
                &form(drawn.as_bytes(), Some(resources.as_bytes()), b""),
            );
    }
    page.bytes()
}

/// A room of `held` for 30 forms of [`alternates`], the registration of the inks and ten parses of
/// the space.
fn room_of_ten() -> usize {
    let held = |forms, set| {
        gs_run(
            &alternates(forms, set, |at| at),
            Limits::default().held,
            &mut quiet(),
        )
        .expect("run")
        .spent
        .held
    };
    let one = held(1, "/W cs");
    let parse = held(1, "/W cs /V cs") - one;
    held(30, "/DeviceGray cs") + one - held(1, "/DeviceGray cs") + 9 * parse
}

/// Every parse of a space stays charged to `held`, as the registration and the graphics states
/// hold it, also where the next form parses the space anew.
#[test]
fn a_parse_of_a_space_stays_charged() {
    let error = gs_run(
        &alternates(30, "/W cs", |at| at),
        room_of_ten(),
        &mut quiet(),
    )
    .expect_err("30 parses in the room of 10");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert!(error.message.contains("retained-memory"), "{error:?}");
}

/// Forms that go between two alternates parse the space twice, and each paints in its own.
///
#[test]
fn a_space_between_two_alternates_is_parsed_twice() {
    let found = Rc::new(RefCell::new(Vec::new()));
    let seen = found.clone();
    let mut sink = quiet();
    sink.check = Some(Box::new(move |paint| {
        let ColorSpace::DeviceN { alternate, .. } = &*paint.state.fill.space else {
            panic!("the space: {:?}", paint.state.fill.space);
        };
        seen.borrow_mut().push(alternate.clone());
    }));
    gs_run(
        &alternates(30, "/W cs", |at| at % 2),
        room_of_ten(),
        &mut sink,
    )
    .expect("two parses in the room of 10");
    let found = found.take();
    assert_eq!(found.len(), 30);
    assert!(!found[0].same(&found[1]));
    for (at, alternate) in found.iter().enumerate() {
        assert!(alternate.same(&found[at % 2]), "form {at}: {alternate:?}");
    }
}

/// A parse that looks up 100,000 names is kept and dropped without recursion, and what the store
/// takes for each name is charged beside the parse.
#[test]
fn a_space_of_many_names_is_stored_flat() {
    let count = 100_000;
    let entries: String = (0..count).map(|at| format!("/c{at} /X ")).collect();
    let space = format!("[/DeviceN [/Spot] /X 6 0 R <</Colorants <<{entries} /z /Z>>>>]");
    // Two forms that set the space, each with its own objects for `/X` and `/Z`.
    let file = |objects: [[u32; 2]; 2]| {
        let mut page = Page::new(b"/F0 Do /F1 Do", b"<</XObject <</F0 10 0 R /F1 11 0 R>>>>")
            .obj(5, space.as_bytes())
            .obj(6, b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>")
            .obj(7, b"[/DeviceGray]")
            .obj(8, b"[/DeviceGray]");
        for (at, [x, z]) in (10..).zip(objects) {
            let resources = format!("<</ColorSpace <</W 5 0 R /X {x} 0 R /Z {z} 0 R>>>>");
            page = page.obj(
                at,
                &form(b"/W cs 0 0 9 9 re f", Some(resources.as_bytes()), b""),
            );
        }
        page.bytes()
    };
    let room = Limits::default().held;
    // Apart in the last name alone: two parses, and one path of names.
    let shared = gs_run(&file([[7, 7], [7, 8]]), room, &mut quiet()).expect("run");
    let apart = file([[7, 7], [8, 7]]);
    gs_run(&apart, room, &mut quiet()).expect("within the default limits");
    let error = gs_run(&apart, shared.spent.held + count, &mut quiet())
        .expect_err("no room for the second path");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
}

/// A page that shows a glyph in each of `count` Type 0 fonts in `encoding`. The fonts stand over
/// descendants of their own with `extra`, or with `shared` over one.
fn cid_fonts(count: usize, encoding: &str, extra: &str, shared: bool) -> Page {
    let info = "<</Registry (Adobe) /Ordering (Identity) /Supplement 0>>";
    let descendant = format!(
        "<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo {info} {extra}>>"
    );
    let mut page = shown(count);
    for at in 0..count {
        let under = if shared { 20 } else { 20 + at };
        let font = format!(
            "<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /{encoding} /DescendantFonts [{under} 0 R]>>"
        );
        page = page.obj(10 + at as u32, font.as_bytes());
        page = page.obj(under as u32, descendant.as_bytes());
    }
    page
}

/// A page that shows text in each of the `count` fonts 10, 11, ...
fn shown(count: usize) -> Page {
    let listed: String = (0..count)
        .map(|at| format!("/F{at} {} 0 R ", 10 + at))
        .collect();
    let content: String = (0..count)
        .map(|at| format!("BT /F{at} 9 Tf <0001> Tj ET "))
        .collect();
    Page::new(
        content.as_bytes(),
        format!("<</Font <<{listed}>>>>").as_bytes(),
    )
}

/// A page with `count` resources `value` of `category`, used in turn by `each`, where `#` is the
/// number.
fn used(count: usize, category: &str, value: &str, each: &str) -> Page {
    let listed: String = (0..count).map(|at| format!("/R{at} {value} ")).collect();
    let content: String = (0..count)
        .map(|at| each.replace('#', &format!("R{at}")))
        .collect();
    Page::new(
        content.as_bytes(),
        format!("<</{category} <<{listed}>>>>").as_bytes(),
    )
}

/// `count` images with the entries `extra`, each drawn once.
fn images(count: usize, extra: &str) -> Page {
    let listed: String = (0..count)
        .map(|at| format!("/R{at} {} 0 R ", 10 + at))
        .collect();
    let content: String = (0..count).map(|at| format!("/R{at} Do ")).collect();
    let resources = format!("<</XObject <<{listed}>>>>");
    let mut page = Page::new(content.as_bytes(), resources.as_bytes());
    let keys = format!(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {extra}"
    );
    for at in 0..count {
        page = page.obj(10 + at as u32, &stream(keys.as_bytes(), b"a"));
    }
    page
}

/// `Spent::items` of a run of `page`.
fn items_of(page: &Page, gs: bool) -> usize {
    let doc = open(&page.bytes());
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page").expect("page 1");
    let outcome = interpreter.run(&page, &mut quiet()).expect("run");
    outcome.spent.items
}

/// A list that several holders share is charged whole at each walk after the first, at every place
/// that goes through one, the same under both readings. A page reads the list as an object once,
/// 1,000 elements or 64, so `walks` walks of `lists` lists part the two pages by `lists × (walks ×
/// 1,000 − 64)`.
#[test]
fn a_shared_list_is_charged_at_each_walk_after_the_first() {
    struct Row {
        name: &'static str,
        lists: usize,
        /// The walks of a page with one holder and with two.
        walks: [usize; 2],
        page: Box<dyn Fn(usize, usize) -> Page>,
    }
    let zeros = |count: usize| format!("[{}]", "0 ".repeat(count));
    let names = |count: usize| format!("[{}]", "/Multiply ".repeat(count));
    let row = |name, walks, page: Box<dyn Fn(usize, usize) -> Page>| Row {
        name,
        lists: 1,
        walks,
        page,
    };
    // A dictionary of `count` entries that begins with `first`, one entry.
    let keys = |first: &str, count: usize| {
        let keys: String = (1..count).map(|key| format!("/K{key} 0 ")).collect();
        format!("<<{first} {keys}>>")
    };
    let tint = b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>";
    // A DeviceN whose `/Process` is in the CalRGB of the dictionary `cal`.
    let process = |cal: &str| {
        format!(
            "[/DeviceN [/X /Y] /DeviceGray 6 0 R <</Subtype /NChannel /Process <</ColorSpace [/CalRGB {cal}] /Components [/R /G /B]>>>>]"
        )
    };
    let once = [1, 2];
    let mut rows = vec![
        row(
            "/Widths",
            once,
            Box::new(move |holders, count| {
                let mut page = shown(holders).obj(5, zeros(count).as_bytes());
                for at in 0..holders {
                    page = page.obj(
                        10 + at as u32,
                        b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 0 /LastChar 9 /Widths 5 0 R>>",
                    );
                }
                page
            }),
        ),
        row(
            "the outer /W",
            once,
            Box::new(move |holders, count| {
                cid_fonts(holders, "Identity-H", "/W 5 0 R", false).obj(5, zeros(count).as_bytes())
            }),
        ),
        row(
            "the outer /W2",
            once,
            Box::new(move |holders, count| {
                cid_fonts(holders, "Identity-V", "/W2 5 0 R", false).obj(5, zeros(count).as_bytes())
            }),
        ),
        row(
            "a direct group of names in /W",
            once,
            Box::new(move |holders, count| {
                let extra = format!("/W [0 {}]", names(count));
                cid_fonts(holders, "Identity-H", &extra, true)
            }),
        ),
        row(
            "a direct group with a negative CID in /W",
            once,
            Box::new(move |holders, count| {
                let extra = format!("/W [-1 {}]", zeros(count));
                cid_fonts(holders, "Identity-H", &extra, true)
            }),
        ),
        row(
            "a direct group before a fault in /W2",
            once,
            Box::new(move |holders, count| {
                let extra = format!("/W2 [0 {} /x]", zeros(count));
                cid_fonts(holders, "Identity-V", &extra, true)
            }),
        ),
        row(
            "/DW2",
            once,
            Box::new(move |holders, count| {
                cid_fonts(holders, "Identity-V", "/DW2 5 0 R", false)
                    .obj(5, zeros(count).as_bytes())
            }),
        ),
        row(
            "/D",
            once,
            Box::new(move |holders, count| {
                used(holders, "ExtGState", "<</D [5 0 R 0]>>", "/# gs ")
                    .obj(5, format!("[{}]", "1 ".repeat(count)).as_bytes())
            }),
        ),
        row(
            "/HT",
            once,
            Box::new(move |holders, count| {
                used(holders, "ExtGState", "<</HT 5 0 R>>", "/# gs ")
                    .obj(5, keys("/HalftoneType 5", count).as_bytes())
            }),
        ),
        row(
            "/BM",
            once,
            Box::new(move |holders, count| {
                used(holders, "ExtGState", "<</BM 5 0 R>>", "/# gs ")
                    .obj(5, names(count).as_bytes())
            }),
        ),
        row(
            "/Decode",
            once,
            Box::new(move |holders, count| {
                images(holders, "/Decode 5 0 R").obj(5, zeros(count).as_bytes())
            }),
        ),
        row(
            "/Mask",
            once,
            Box::new(move |holders, count| {
                images(holders, "/Mask 5 0 R").obj(5, zeros(count).as_bytes())
            }),
        ),
        row(
            "the /ExtGState of a shading pattern",
            once,
            Box::new(move |holders, count| {
                let shading =
                    "<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 9 9] /Function 6 0 R>>";
                let pattern = format!("<</PatternType 2 /Shading {shading} /ExtGState 5 0 R>>");
                used(
                    holders,
                    "Pattern",
                    &pattern,
                    "/Pattern cs /# scn 0 0 9 9 re f ",
                )
                .obj(5, keys("/K0 0", count).as_bytes())
                .obj(6, tint)
            }),
        ),
        // Each of the Separations is parsed at `cs` and, as the first registers, again in the
        // look-through of the capacity.
        row(
            "a device space with further members",
            [2, 4],
            Box::new(move |holders, count| {
                let members = format!("[/DeviceGray {}]", "0 ".repeat(count - 1));
                used(
                    holders,
                    "ColorSpace",
                    "[/Separation /X 5 0 R 6 0 R]",
                    "/# cs 0 0 9 9 re f ",
                )
                .obj(5, members.as_bytes())
                .obj(6, tint)
            }),
        ),
        // A `/WhitePoint` that is no three numbers refuses the DeviceN: nothing registers, and the
        // only parse is that at `cs`.
        row(
            "/WhitePoint",
            once,
            Box::new(move |holders, count| {
                let space = process("<</WhitePoint 5 0 R>>");
                used(holders, "ColorSpace", &space, "/# cs 0 0 9 9 re f ")
                    .obj(5, zeros(count).as_bytes())
                    .obj(6, tint)
            }),
        ),
        // T4: a direct list has no number, and its place is known by the path.
        row(
            "a direct /WhitePoint of a shared dictionary",
            once,
            Box::new(move |holders, count| {
                used(
                    holders,
                    "ColorSpace",
                    &process("7 0 R"),
                    "/# cs 0 0 9 9 re f ",
                )
                .obj(6, tint)
                .obj(7, format!("<</WhitePoint {}>>", zeros(count)).as_bytes())
            }),
        ),
    ];
    // T4: two lists of one object are two places.
    rows.push(Row {
        name: "two direct groups of one /W",
        lists: 2,
        walks: once,
        page: Box::new(move |holders, count| {
            let extra = format!("/W [0 {0} 2000 {0}]", zeros(count));
            cid_fonts(holders, "Identity-H", &extra, true)
        }),
    });
    let mut wrong = Vec::new();
    for row in &rows {
        for (holders, walks) in (1..).zip(row.walks) {
            for gs in [false, true] {
                let of = |count| items_of(&(row.page)(holders, count), gs);
                let (got, want) = (of(1000) - of(64), row.lists * (walks * 1000 - 64));
                if got != want {
                    wrong.push(format!(
                        "{}, holders {holders}, gs {gs}: {got}, not {want}",
                        row.name
                    ));
                }
            }
        }
    }
    // The long and the short key of an image are compared at all levels and by the bytes.
    let nested = format!("[{}]", zeros(1000));
    let string = format!("({})", "a".repeat(64_000));
    for value in [nested, string] {
        for gs in [false, true] {
            let of = |count| {
                let page = images(count, "/Decode 5 0 R /D 6 0 R")
                    .obj(5, value.as_bytes())
                    .obj(6, value.as_bytes());
                items_of(&page, gs)
            };
            let second = of(2) - of(1);
            if second < 1000 {
                wrong.push(format!("/D beside /Decode, gs {gs}: {second}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A group of `/W` or `/W2` over an array of its own is charged at any length before it is built,
/// as each keeps a copy of the numbers.
#[test]
fn groups_over_one_array_are_charged_at_any_length() {
    for (key, encoding, length) in [
        ("W", "Identity-H", 1000),
        ("W2", "Identity-V", 1000),
        ("W", "Identity-H", 10),
    ] {
        // Without the elements of the outer array.
        let items = |groups: usize| {
            let outer: String = (0..groups)
                .map(|at| format!("{} 5 0 R ", at * 1000))
                .collect();
            let page = cid_fonts(1, encoding, &format!("/{key} [{outer}]"), false)
                .obj(5, format!("[{}]", "0 ".repeat(length)).as_bytes());
            items_of(&page, false) - 2 * groups
        };
        assert_eq!(items(5) - items(1), 4 * length, "/{key} over {length}");
    }
}
