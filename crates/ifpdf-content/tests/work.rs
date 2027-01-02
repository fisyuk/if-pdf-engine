//! The count of the interpreter's work, `Limits::work`: every shape of a content stream pays for
//! what it costs, and the cancel flag is polled by it.
mod common;

use common::{Page, form, open};
use ifpdf_content::{Interpreter, Limits, NoSink, Options, Spent};
use ifpdf_host::Cancel;
use ifpdf_model::{Error, ErrorKind};

/// The work of a region entered; a page is one.
const REGION: u64 = 32;
/// The work of a note.
const NOTE: u64 = 4;

/// A run of the first page with `limits`, under the gs reading if `gs`, with the flag `cancel`.
fn run(page: &Page, limits: Limits, gs: bool, cancel: &Cancel) -> (Result<(), Error>, Spent) {
    let doc = open(&page.bytes());
    let options = Options {
        limits,
        ..Options::default()
    };
    let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    interpreter.set_gs_reading(gs);
    interpreter.set_cancel(cancel.clone());
    let page = doc.page(1).expect("page 1").expect("page");
    let (outcome, spent) = interpreter.run_measured(&page, &mut NoSink);
    (outcome.map(|_| ()), spent)
}

/// The work of `page` beyond that of an empty one. The run passes with exactly this work as its
/// limit, and one unit less refuses it.
fn work(page: &Page, gs: bool) -> u64 {
    let free = Cancel::new();
    let (outcome, spent) = run(page, Limits::default(), gs, &free);
    outcome.expect("within the default limits");
    let at = |work: u64| {
        let limits = Limits {
            work,
            ..Limits::default()
        };
        run(page, limits, gs, &free).0
    };
    at(spent.work).expect("at the limit");
    let error = at(spent.work - 1).expect_err("one unit over the limit");
    assert_eq!(error.kind, ErrorKind::Limit, "{error:?}");
    assert_eq!(error.message, "page work limit exceeded");
    spent.work - REGION
}

fn content(text: &str) -> Page {
    Page::new(text.as_bytes(), b"<<>>")
}

/// T5: the work is the sum of its parts, for each shape no other count sees at its price.
#[test]
fn work_is_the_sum_of_its_parts() {
    let n = 1_000;
    let ones = "1 ".repeat(n as usize);
    assert_eq!(work(&content(""), false), 0);
    // A number is a token. An array of them is a token and its elements. Operands at the end of
    // the page have no operator, which is a note.
    assert_eq!(work(&content(&ones), false), n + NOTE);
    assert_eq!(work(&content(&format!("[{ones}]")), false), 1 + n + NOTE);
    // A name is a token with memory of its own.
    let names = "/A ".repeat(n as usize);
    assert_eq!(work(&content(&names), false), 2 * n + NOTE);
    // A closing bracket with nothing open is neither an operand nor an operator, but a token and a
    // note.
    let closers = "] ".repeat(n as usize);
    assert_eq!(work(&content(&closers), true), n * (1 + NOTE));
    // An inline image: its operator, the four entries of its dictionary and what it costs by itself.
    let image = "BI /W 1 /H 1 /BPC 8 /CS /G ID a EI ";
    let twice = work(&content(&image.repeat(2)), false);
    assert_eq!(twice, 2 * (1 + 3 + 4 + 32));
    // Against the same operators in the page, a form called costs its region and the name, the
    // token and the operator of the call, each time.
    let body = "q 0 g Q ";
    let calls = 50;
    let called = Page::new(
        "/F Do ".repeat(calls).as_bytes(),
        b"<</XObject <</F 5 0 R>>>>",
    )
    .obj(5, &form(body.as_bytes(), Some(b"<<>>"), b""));
    let written = work(&content(&body.repeat(calls)), false);
    assert_eq!(
        work(&called, false),
        written + calls as u64 * (REGION + 2 + 1 + 3)
    );
    // Marks opened before one array: each `]` that closes one walks the array again.
    let marks = 60;
    let closed = |array: &str| {
        let text = format!("{}n {array} {}", "[ ".repeat(marks), "] ".repeat(marks));
        work(&content(&text), true)
    };
    let walks = closed(&format!("[{ones}]")) - closed("[]") - n;
    assert!(walks >= marks as u64 * n / 8, "{walks}");
}

/// T6: a failed operand is charged by the bytes its parser read, not by the step of the position:
/// each of the nested brackets before a word that is no value reads up to it, and is then a mark.
#[test]
fn a_failed_operand_pays_for_what_it_read() {
    let (brackets, numbers) = (32, 1_000);
    let text = format!("{}{}word", "[ ".repeat(brackets), "1 ".repeat(numbers));
    let spent = work(&content(&text), true);
    assert!(spent >= (brackets * numbers) as u64, "{spent}");
}

/// T7: a stream of operands without an operator sees the cancel flag, within two polls.
#[test]
fn operands_see_the_cancel_flag() {
    let cancel = Cancel::new();
    cancel.cancel();
    let page = content(&"1 ".repeat(100_000));
    let (outcome, spent) = run(&page, Limits::default(), false, &cancel);
    let error = outcome.expect_err("cancelled");
    assert_eq!(error.message, "the run is cancelled");
    assert!(spent.work <= 2 * 4_096, "{}", spent.work);
}

/// In the count of inks a form called under a colour with nested patterns pays for each start its
/// key goes through, at every call, though it repeats.
#[test]
fn a_repeat_pays_for_the_starts_of_nested_patterns() {
    /// The work of one start.
    const START: u64 = 3;
    let cell = common::stream(
        b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 /Resources <<>>",
        b"0 0 5 5 re f",
    );
    // Each level sets a pattern, whose start is the state its stream began with, and calls the next;
    // the last one calls the form.
    let per_call = |levels: u32| {
        let spent = |calls: usize| {
            let level = |at: u32| {
                let set = if levels == 0 {
                    "0 g"
                } else {
                    "/Pattern cs /P scn"
                };
                let (next, times) = if at < levels {
                    (10 + at, 1)
                } else {
                    (5, calls)
                };
                let resources = format!("<</Pattern <</P 6 0 R>> /XObject <</F {next} 0 R>>>>");
                (format!("{set} {}", "/F Do ".repeat(times)), resources)
            };
            let (content, resources) = level(1.min(levels));
            let mut page = Page::new(content.as_bytes(), resources.as_bytes())
                .obj(5, &form(b"n", Some(b"<<>>"), b""))
                .obj(6, &cell);
            for at in 2..=levels {
                let (content, resources) = level(at);
                let body = form(content.as_bytes(), Some(resources.as_bytes()), b"");
                page = page.obj(9 + at, &body);
            }
            let doc = open(&page.bytes());
            let interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            let page = doc.page(1).expect("page 1").expect("page");
            let (outcome, spent) = interpreter.inks_measured(&page);
            outcome.expect("run");
            spent.work
        };
        (spent(20) - spent(10)) / 10
    };
    // The name, the token and the operator.
    assert_eq!(per_call(0), 2 + 1 + 3);
    for levels in [1, 3] {
        assert_eq!(per_call(levels), per_call(0) + START * u64::from(levels));
    }
}
