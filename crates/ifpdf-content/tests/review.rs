//! Memory by object (a shared object is one `Arc` of the parsed), the operand stack weight, the
//! repeat of `W`, segments per run, name misses, lookup among the callers, the limit of what is
//! held, shared filters, spaces of inline images, deferred Type 3 shows, dashes in `q` stacks. Each
//! test checks a relation (two paths to one object: one `Arc`; the limit boundary: `Ok`, one more
//! `Limit`) and fails at the rollback of its fix.
//!
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{Flow, Interpreter, Limits, Options, Outcome, Paint, PaintKind, Scope, Sink};
use ifpdf_model::{Error, ErrorKind};

/// The addresses of the shared parts of the state at every drawing and of the form groups at entry.
#[derive(Default)]
struct Addresses {
    blend: Vec<usize>,
    dash: Vec<usize>,
    space: Vec<usize>,
    components: Vec<usize>,
    font: Vec<usize>,
    group: Vec<usize>,
    filters: Vec<usize>,
}

fn address<T: ?Sized>(arc: &Arc<T>) -> usize {
    Arc::as_ptr(arc).cast::<u8>() as usize
}

impl Sink for Addresses {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        self.blend.push(address(&state.blend));
        self.dash.push(address(&state.line.dash));
        self.space.push(address(&state.fill.space));
        self.components.push(address(&state.fill.components));
        if let Some(font) = &state.text.font {
            self.font.push(address(font));
        }
        if let PaintKind::Image(image) = &paint.kind {
            self.filters.push(address(&image.filters));
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Form {
            group: Some(group), ..
        } = scope
            && let Some(space) = &group.space
        {
            self.group.push(address(space));
        }
        Flow::Continue
    }
}

fn options(limits: Limits) -> Options {
    Options {
        limits,
        ..Options::default()
    }
}

/// A run of the first page with an address sink.
fn addresses_with(bytes: &[u8], options: Options) -> (Result<Outcome, Error>, Addresses) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = Addresses::default();
    let outcome = interpreter.run(&page, &mut sink);
    (outcome, sink)
}

fn addresses(bytes: &[u8]) -> (Outcome, Addresses) {
    let (outcome, sink) = addresses_with(bytes, Options::default());
    (outcome.expect("a run without a refusal"), sink)
}

fn run_limits(bytes: &[u8], limits: Limits) -> Result<Outcome, Error> {
    addresses_with(bytes, options(limits)).0
}

fn all_equal(list: &[usize], expected: usize) {
    assert_eq!(list.len(), expected, "{list:?}");
    assert!(list.windows(2).all(|pair| pair[0] == pair[1]), "{list:?}");
}

fn limit(result: &Result<Outcome, Error>, text: &str) {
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

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const SEP: &[u8] = b"[/Separation /SpotA /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]";

/// Item 1: the `/BM` of one ExtGState is one `Arc` after `gs`, `q`, a repeated `gs` and `Do`.
#[test]
fn blend_is_one_arc_across_saves_gs_and_forms() {
    let page = Page::new(
        b"/G gs 0 0 1 1 re f q /G gs 0 0 1 1 re f Q /F Do",
        b"<</ExtGState <</G 20 0 R>> /XObject <</F 30 0 R>>>>",
    )
    .obj(20, b"<</BM [/Multiply /Normal]>>")
    .obj(30, &form(b"0 0 1 1 re f", Some(b"<<>>"), b""));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.blend, 3);
}

/// Item 2: an indirect font under two resource names is one parsed font.
#[test]
fn font_under_two_names_is_one_arc() {
    let page = Page::new(
        b"BT /F0 10 Tf (a) Tj /F1 10 Tf (b) Tj ET",
        b"<</Font <</F0 20 0 R /F1 20 0 R>>>>",
    )
    .obj(20, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.font, 2);
}

/// Item 3: a shared ExtGState in the own `/Resources` of two forms is one parse (one `Arc` of the
/// dash).
#[test]
fn shared_extgstate_is_parsed_once_across_contexts() {
    let body = b"/G gs 0 0 1 1 re S";
    let page = Page::new(b"/A Do /B Do", b"<</XObject <</A 30 0 R /B 31 0 R>>>>")
        .obj(20, b"<</D [[3 1] 0]>>")
        .obj(30, &form(body, Some(b"<</ExtGState <</G 20 0 R>>>>"), b""))
        .obj(31, &form(body, Some(b"<</ExtGState <</G 20 0 R>>>>"), b""));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.dash, 2);
}

/// Item 3: a space by reference under two names is one parse; a direct entry of a shared
/// `/Resources` dictionary of two forms is also one (the context is per dictionary, not per form).
#[test]
fn shared_space_is_parsed_once() {
    let page = Page::new(
        b"/A cs 1 scn 0 0 1 1 re f /B cs 1 scn 0 0 1 1 re f",
        b"<</ColorSpace <</A 20 0 R /B 20 0 R>>>>",
    )
    .obj(20, SEP);
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.space, 2);

    let resources = cat(&[b"<</ColorSpace <</S ", SEP, b">>>>"]);
    let body = b"/S cs 1 scn 0 0 1 1 re f";
    let page = Page::new(b"/A Do /B Do", b"<</XObject <</A 30 0 R /B 31 0 R>>>>")
        .obj(21, &resources)
        .obj(30, &form(body, None, b" /Resources 21 0 R"))
        .obj(31, &form(body, None, b" /Resources 21 0 R"));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.space, 2);
}

/// Item 3: a form group with a direct `/CS` is parsed once per form, not per `Do`.
#[test]
fn form_group_is_parsed_once() {
    let group = cat(&[b" /Group <</S /Transparency /CS ", SEP, b">>"]);
    let page = Page::new(b"/F Do /F Do", b"<</XObject <</F 30 0 R>>>>")
        .obj(30, &form(b"0 0 1 1 re f", Some(b"<<>>"), &group));
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.group, 2);
}

/// Item 4: the initial colour of DeviceN is one `Arc` per space, not a copy per `cs`.
#[test]
fn device_n_initial_color_is_shared() {
    let devn = b"[/DeviceN [/X /Y /Z] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]";
    let page = Page::new(
        b"/N cs 0 0 1 1 re f /N cs 0 0 1 1 re f",
        b"<</ColorSpace <</N 20 0 R>>>>",
    )
    .obj(20, devn);
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.components, 2);
}

/// Item 4: the DeviceN spot colourants are counted at parse time: the `/Colorants` keys, then the
/// array names, without repeats; a repeated name is class 2, as before.
#[test]
fn device_n_spots_keep_order_and_dedupe() {
    let devn = b"[/DeviceN [/X /Cyan /Y /X] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>> <</Colorants <</Y 21 0 R>>>>]";
    let page = Page::new(b"/N cs", b"<</ColorSpace <</N 20 0 R>>>>")
        .obj(20, devn)
        .obj(21, &sep("Y", "0 0 1 0"));
    let (outcome, _) = addresses(&page.bytes());
    assert_eq!(spots(&outcome), ["Y", "X"]);
    assert!(has(&outcome, "pdf.content", "repeated colourant name"));
}

/// A page: `count` arrays of `numbers` numbers, `scalars` numbers, then `tail`.
fn stack(count: usize, numbers: usize, scalars: usize, tail: &[u8]) -> Vec<u8> {
    let array = format!("[{}] ", "0 ".repeat(numbers));
    let content = cat(&[
        array.repeat(count).as_bytes(),
        "0 ".repeat(scalars).as_bytes(),
        tail,
    ]);
    Page::new(&content, b"<<>>").bytes()
}

/// Item 5: the operand stack weight is within `operands.value_items` and 128 (re-check, N8): beyond
/// it the older ones are discarded (class 2); exactly the limit is without discarding.
#[test]
fn operand_stack_weight_is_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // An array of 99 numbers weighs 100 (there is no more than one operand): two arrays and 28
    // numbers is exactly the limit 100 + 128.
    let fits = run_limits(&stack(2, 99, 28, b"n"), limits).expect("within the limit");
    assert!(
        !has(&fits, "pdf.content", "elements together"),
        "{:?}",
        fits.warnings
    );
    let over = run_limits(&stack(2, 99, 29, b"n"), limits).expect("beyond the weight — class 2");
    assert!(
        has(&over, "pdf.content", "elements together"),
        "{:?}",
        over.warnings
    );
}

/// N8: an operand after the largest allowed array does not reset it: `d` with an array of
/// `value_items` elements executes.
#[test]
fn largest_operand_survives_the_next_one() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    let content = format!("[{}] 0 d 0 0 m 1 1 l S", "1 ".repeat(99));
    let page = Page::new(content.as_bytes(), b"<<>>").bytes();
    let outcome = run_limits(&page, limits).expect("Ok");
    assert!(outcome.repairs.is_empty(), "{:?}", outcome.repairs);
    assert!(
        !has(&outcome, "pdf.content", "elements together"),
        "{:?}",
        outcome.warnings
    );
}

/// Item 6: a repeat of `W` in one path is a segment: the segment limit holds them too.
#[test]
fn repeated_w_counts_as_segments() {
    let limits = Limits {
        segments: 10,
        ..Limits::default()
    };
    let page = |count: usize| Page::new(format!("{}n", "W ".repeat(count)).as_bytes(), b"<<>>");
    // The first `W` is not a repeat: 11 `W` is 10 segments.
    run_limits(&page(11).bytes(), limits).expect("10 repeats — within the limit");
    limit(&run_limits(&page(12).bytes(), limits), "segment limit");
}

/// A page with an open path of `outer` segments and a soft mask whose group builds a path of
/// `inner` segments (the group also has a clip by BBox, one segment).
fn nested_paths(outer: usize, inner: usize) -> Vec<u8> {
    let path = |count: usize| format!("0 0 m {}", "h ".repeat(count - 1));
    let content = format!("{}/G gs n", path(outer));
    let mask = format!("{}n", path(inner));
    Page::new(content.as_bytes(), b"<</ExtGState <</G 20 0 R>>>>")
        .obj(20, b"<</SMask <</S /Luminosity /G 30 0 R>>>>")
        .obj(
            30,
            &form(
                mask.as_bytes(),
                Some(b"<<>>"),
                b" /Group <</S /Transparency>>",
            ),
        )
        .bytes()
}

/// Item 8: the segments of the open paths of all regions are in one limit per run.
#[test]
fn segments_are_counted_per_run() {
    let limits = Limits {
        segments: 20,
        ..Limits::default()
    };
    // 10 segments of the page, 9 of the group path and 1 BBox of the group is exactly the limit.
    let fits = run_limits(&nested_paths(10, 9), limits).expect("20 — within the limit");
    assert_eq!(fits.spent.segments, 20);
    limit(&run_limits(&nested_paths(10, 10), limits), "segment limit");
}

/// A page: `count` different missing `cs` names.
fn missing(count: usize) -> Vec<u8> {
    let content: String = (0..count).map(|index| format!("/N{index} cs ")).collect();
    Page::new(content.as_bytes(), b"<</ColorSpace <</A /DeviceGray>>>>").bytes()
}

/// Item 7: a name miss is not remembered: what is held does not grow with the number of different
/// missing names.
#[test]
fn missing_names_are_not_remembered() {
    let (few, _) = addresses(&missing(10));
    let (many, _) = addresses(&missing(1000));
    assert_eq!(few.spent.held, many.spent.held);
}

/// A chain of `length` forms without `/Resources` (all take the page resources); the last asks for
/// `names` missing names.
fn callers(length: usize, names: usize) -> Vec<u8> {
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(b"/F0 Do", b"");
    for index in 0..length {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = if index + 1 < length {
            format!("/F{} Do", index + 1)
        } else {
            (0..names).map(|name| format!("/M{name} cs ")).collect()
        };
        page = page.obj(100 + index as u32, &form(body.as_bytes(), None, b""));
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    page.bytes()
}

/// Item 11: the lookup of a name among the calling streams counts every frame passed, even when
/// their contexts coincide.
#[test]
fn every_caller_frame_counts_as_operator() {
    let (length, names) = (50, 10);
    let (outcome, _) = addresses(&callers(length, names));
    // The stream operators: the `Do` of the page and forms, the `cs` of the last form.
    let own = (length + names) as u64;
    // Below the top frame there are `length` frames (the page and the forms except the last).
    let walked = (length * names) as u64;
    assert_eq!(outcome.spent.operators, own + walked, "{:?}", outcome.spent);
}

/// The general rule: what the run holds is within the limit `held`, inclusive.
#[test]
fn held_limit_is_inclusive() {
    let page = Page::new(
        b"/A cs /B cs /G gs BT /F 1 Tf ET",
        b"<</ColorSpace <</A 20 0 R /B 21 0 R>> /ExtGState <</G <</LW 2>>>> /Font <</F 22 0 R>>>>",
    )
    .obj(20, SEP)
    .obj(21, &sep("SpotB", "1 0 0 0"))
    .obj(22, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    let bytes = page.bytes();
    let (outcome, _) = addresses(&bytes);
    let held = outcome.spent.held;
    assert!(held > 0);
    let exact = Limits {
        held,
        ..Limits::default()
    };
    run_limits(&bytes, exact).expect("exactly the limit — Ok");
    let below = Limits {
        held: held - 1,
        ..Limits::default()
    };
    limit(&run_limits(&bytes, below), "retained-memory limit");
}

/// The general rule: the repeat skipping keys of `inks` are in the count of what is held (there are
/// as many as there are different region entries).
#[test]
fn inks_scope_keys_are_held() {
    let page = Page::new(
        b"/F Do 0 0 0 1 k /F Do 1 g /F Do",
        b"<</XObject <</F 30 0 R>>>>",
    )
    .obj(30, &form(b"0 0 1 1 re f", Some(b"<<>>"), b""));
    let bytes = page.bytes();
    let (run, _) = addresses(&bytes);
    let inks = inks(&bytes).expect("inks — Ok");
    assert!(
        inks.spent.held > run.spent.held,
        "{:?} {:?}",
        inks.spent,
        run.spent
    );
}

/// N1: a shared `/Filter` object of two images is one filter list per run.
#[test]
fn shared_filter_list_is_one_arc() {
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter 9 0 R",
        b"00>",
    );
    let page = Page::new(b"/A Do /B Do", b"<</XObject <</A 30 0 R /B 31 0 R>>>>")
        .obj(9, b"[/AHx]")
        .obj(30, &image)
        .obj(31, &image);
    let (_, sink) = addresses(&page.bytes());
    all_equal(&sink.filters, 2);
}

/// A page: `count` inline images of DeviceN of 9 different names (above the registration memory
/// threshold), the space is in the `BI` dictionary. The same names are declared in the
/// `/ColorSpace` of the page: the page capacity holds all the spot colourants.
fn inline_device_n(count: usize) -> Vec<u8> {
    let names: String = (0..9).map(|index| format!("/A{index} ")).collect();
    let space = format!(
        "[/DeviceN [{names}] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>]"
    );
    let image = format!("BI /W 1 /H 1 /BPC 8 /CS {space} ID {} EI\n", "0".repeat(9));
    Page::new(
        image.repeat(count).as_bytes(),
        format!("<</ColorSpace <</CS0 {space}>>>>").as_bytes(),
    )
    .bytes()
}

/// N2: a space from the dictionary of an inline image is new at every `BI`, the registration memory
/// does not hold it: what is held does not grow with the number of images.
#[test]
fn inline_image_spaces_are_not_remembered() {
    let (few, _) = addresses(&inline_device_n(10));
    let (many, _) = addresses(&inline_device_n(100));
    assert_eq!(spots(&few).len(), 9, "{:?} {:?}", few.warnings, few.repairs);
    assert_eq!(few.spent.held, many.spent.held);
}

/// A chain of `count` Type 3 fonts: the glyph of font `i` shows the glyph of font `i + 1` through a
/// `TJ` with an array of 100 elements (a string and 99 numbers).
fn type3_chain(count: usize) -> Vec<u8> {
    let mut fonts = String::from("<</Font <<");
    let mut page = Page::new(b"BT /T0 10 Tf (a) Tj ET", b"");
    for index in 0..count {
        let font = 200 + index as u32;
        let glyph = 300 + index as u32;
        fonts.push_str(&format!("/T{index} {font} 0 R "));
        page = page.obj(
            font,
            format!(
                "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a {glyph} 0 R>> /Encoding <</Type /Encoding /Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [1000]>>"
            )
            .as_bytes(),
        );
        let body = if index + 1 < count {
            format!(
                "1000 0 d0 BT /T{} 1 Tf [(a) {}] TJ ET",
                index + 1,
                "0 ".repeat(99)
            )
        } else {
            "1000 0 d0".to_string()
        };
        page = page.obj(glyph, &stream(b"", body.as_bytes()));
    }
    fonts.push_str(">>>>");
    page.resources = fonts.into_bytes();
    page.bytes()
}

/// N3: the operands of the deferred shows of nested Type 3 glyphs are within `operands.value_items`
/// and 128 per run.
#[test]
fn deferred_type3_shows_are_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // Deferred: `(a)` of the page (1) and the `TJ` of two glyphs (100 each): 201 is within the
    // limit 228.
    run_limits(&type3_chain(3), limits).expect("three fonts — within the limit");
    // The third glyph defers 100 more: 301 is over.
    limit(
        &run_limits(&type3_chain(4), limits),
        "nested Type 3 glyph showing",
    );
}

/// A page: `count` times a dash of `numbers` ones and `q`, then `tail`.
fn dash_saves(count: usize, numbers: usize, tail: &str) -> Vec<u8> {
    let save = format!("[{}] 0 d q ", "1 ".repeat(numbers));
    let content = format!("{}{tail}", save.repeat(count));
    Page::new(content.as_bytes(), b"<<>>").bytes()
}

/// N7: the dashes in the `q` stacks are within `operands.value_items` and 128 numbers per run; a
/// dash shared with the previous save is not counted again.
#[test]
fn dashes_in_save_stacks_are_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // 4 × 50 = 200 is within the limit 228; 5 × 50 = 250 is over.
    run_limits(&dash_saves(4, 50, ""), limits).expect("200 numbers — within the limit");
    limit(
        &run_limits(&dash_saves(5, 50, ""), limits),
        "dashes in saved states",
    );
    // One dash of 99 numbers under ten `q` is 99: no copies.
    run_limits(&dash_saves(1, 99, &"q ".repeat(9)), limits).expect("a shared dash");
}

/// A chain of streams: the page and the forms `F0`…`F(count − 2)` set their own dash of `numbers`
/// ones and call the next form; the last form is a leaf.
fn dash_chain(count: usize, numbers: usize) -> Vec<u8> {
    let dash = format!("[{}] 0 d ", "1 ".repeat(numbers));
    let mut xobjects = String::from("<</XObject <<");
    let mut page = Page::new(format!("{dash}/F0 Do").as_bytes(), b"");
    for index in 0..count - 1 {
        xobjects.push_str(&format!("/F{index} {} 0 R ", 100 + index));
        let body = if index + 2 < count {
            format!("{dash}/F{} Do", index + 1)
        } else {
            "0 0 m n".to_string()
        };
        page = page.obj(100 + index as u32, &form(body.as_bytes(), None, b""));
    }
    xobjects.push_str(">>>>");
    page.resources = xobjects.into_bytes();
    page.bytes()
}

/// N7: the state of the calling stream waits for the return, as a copy of `q` does: its dash is
/// within the same limit.
#[test]
fn dashes_of_caller_frames_are_bounded() {
    let mut limits = Limits::default();
    limits.operands.value_items = 100;
    // Under the leaf 4 dashes of 50 wait: 200, within 228; 5 is 250, over.
    run_limits(&dash_chain(5, 50), limits).expect("200 numbers — within the limit");
    limit(
        &run_limits(&dash_chain(6, 50), limits),
        "dashes in saved states",
    );
}

/// To N5: clip nodes without segments are within the segment limit as a separate count. A node
/// without segments is set only by an implicit `ET` at a `Tr` 7 → 0 change without glyphs (as gs
/// does); an ordinary text clip without glyphs sets no node (ISO 32000-1 §9.3.6).
#[test]
fn clip_nodes_without_segments_are_bounded() {
    let limits = Limits {
        segments: 10,
        ..Limits::default()
    };
    let page =
        |count: usize| Page::new("BT 7 Tr 0 Tr ET ".repeat(count).as_bytes(), b"<<>>").bytes();
    let fits = run_limits(&page(10), limits).expect("10 nodes — within the limit");
    assert_eq!(fits.spent.segments, 0);
    limit(&run_limits(&page(11), limits), "clip node");
    let plain = Page::new("BT 7 Tr ET ".repeat(11).as_bytes(), b"<<>>").bytes();
    let fits = run_limits(&plain, limits).expect("no glyphs — no nodes");
    assert_eq!(fits.spent.segments, 0);
}
