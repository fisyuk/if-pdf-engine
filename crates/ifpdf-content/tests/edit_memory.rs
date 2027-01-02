//! The memory of the edits of files whose pages share much: the bytes for each pair of a page and
//! an item of what the pages share, and for each token of a stream.
#[allow(dead_code)]
#[path = "bombs/memory.rs"]
mod memory;

use std::sync::atomic::Ordering;

use ifpdf_content::edit::annots::{self, Annotations, Purpose, Types, unlink};
use ifpdf_content::edit::{Rewrite, Scope, plan_pages};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_model::{Bytes, Document, EditOptions, Limits, ObjId};

use memory::{CURRENT, PEAK, SUM, serial};

/// `count` texts of `text(k)`.
fn each(count: usize, text: impl Fn(usize) -> String) -> String {
    (0..count).map(text).collect()
}

fn stream(dict: &str, data: &str) -> String {
    format!(
        "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// A document of the objects `objects`, numbered from 3, and of the pages with the entries `pages`;
/// `root` are entries of the catalog.
fn document(root: &str, objects: &[String], pages: &[String], limits: &Limits) -> Document {
    let first = 3 + objects.len();
    let kids = each(pages.len(), |k| format!("{} 0 R ", first + k));
    let mut all = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {root} >>"),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
    ];
    all.extend_from_slice(objects);
    all.extend(
        pages.iter().map(|entries| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] {entries} >>")
        }),
    );
    let numbered: Vec<(u32, u16, &[u8])> = (1..)
        .zip(&all)
        .map(|(number, body)| (number, 0, body.as_bytes()))
        .collect();
    let bytes = ifpdf_cos::testing::flat("1.7", &numbered);
    Document::open(Bytes::from(bytes), limits).expect("the input opens")
}

/// The bytes that `run` has at its peak, and all that it allocates.
fn spent(doc: &Document, run: impl Fn(&Document)) -> [i64; 2] {
    let (before, sum) = (CURRENT.load(Ordering::Relaxed), SUM.load(Ordering::Relaxed));
    PEAK.store(before, Ordering::Relaxed);
    run(doc);
    let peak = PEAK.load(Ordering::Relaxed) - before;
    [peak as i64, (SUM.load(Ordering::Relaxed) - sum) as i64]
}

/// The bytes for each pair of the file `file(p, n)`, at the peak and in all: what grows by `p` or by
/// `n` alone falls out.
fn pair(file: impl Fn(usize, usize) -> Document, run: impl Fn(&Document)) -> [f64; 2] {
    const P: usize = 100;
    // Twice as many are under the 1,024 items of a large object (`Store::heavy`), which a question
    // does not read again.
    const N: usize = 500;
    let bytes = |p, n| spent(&file(p, n), &run);
    let (both, first, second, one) = (
        bytes(2 * P, 2 * N),
        bytes(2 * P, N),
        bytes(P, 2 * N),
        bytes(P, N),
    );
    [0, 1].map(|at| (both[at] - first[at] - second[at] + one[at]) as f64 / (P * N) as f64)
}

/// The rows of a test: all of them are measured before it fails.
#[derive(Default)]
struct Rows(Vec<String>);

impl Rows {
    fn under(&mut self, most: f64, label: &str, bytes: f64) {
        if bytes >= most {
            self.0.push(format!("{label}: {bytes:.1}"));
        }
    }

    fn pass(self) {
        assert!(self.0.is_empty(), "bytes for each: {:?}", self.0);
    }
}

/// An edit of the first byte of the first part of the page 1.
fn first_token(id: u32) -> Rewrite {
    let at = |offset| Pos {
        stream: StreamRef::Contents {
            part: 0,
            id: ObjId::new(id, 0),
        },
        offset,
    };
    let mut rewrite = Rewrite::new();
    let span = Span {
        from: at(0),
        to: at(1),
    };
    rewrite.replace(Scope::Object, span, b"b".to_vec());
    rewrite
}

fn prepared(rewrite: Rewrite, doc: &Document) {
    let prepared = rewrite.prepare(doc).expect("the edit");
    assert!(!prepared.is_empty());
}

/// What the pages share is kept and read once.
#[test]
fn an_index_has_no_bytes_for_each_page_and_item() {
    let _serial = serial();
    let mut rows = Rows::default();
    let limits = Limits::default();
    let contents = |p: usize, n: usize| {
        let mut objects = vec![format!("[{}]", each(n, |k| format!("{} 0 R ", 4 + k)))];
        objects.extend(vec![stream("", "a"); n]);
        document("", &objects, &vec!["/Contents 3 0 R".into(); p], &limits)
    };
    let [peak, sum] = pair(contents, |doc| prepared(first_token(4), doc));
    rows.under(2.0, "/Contents, peak", peak);
    rows.under(2.0, "/Contents, sum", sum);
    let forms = |p: usize, n: usize| {
        let mut objects = vec![
            stream("", "a"),
            format!("<< {} >>", each(n, |k| format!("/X{k} {} 0 R ", 5 + k))),
        ];
        objects.extend(vec![stream("/Subtype /Form /BBox [0 0 9 9]", ""); n]);
        let page = "/Contents 3 0 R /Resources << /XObject 4 0 R >>";
        document("", &objects, &vec![page.into(); p], &limits)
    };
    let [peak, _] = pair(forms, |doc| prepared(first_token(3), doc));
    rows.under(2.0, "/XObject, peak", peak);
    rows.pass();
}

fn flattened(plan: &Annotations, doc: &Document) {
    annots::prepare(doc, plan, &EditOptions::default()).expect("the edit");
}

/// A question for a name or for a presence copies no object.
#[test]
fn a_question_of_an_annotation_copies_nothing() {
    let _serial = serial();
    let mut rows = Rows::default();
    let limits = Limits::default();
    let typed = |p: usize, n: usize| {
        let numbers = format!("[{}]", "0 ".repeat(n));
        let annot = "<< /Type /Annot /Subtype 3 0 R /Rect [0 0 9 9] >> ";
        document(
            "",
            &[numbers],
            &[format!("/Annots [{}]", annot.repeat(p))],
            &limits,
        )
    };
    let none = Annotations {
        keep: Types::None,
        stamp: Types::None,
        purpose: Purpose::Print,
    };
    let [_, sum] = pair(typed, |doc| flattened(&none, doc));
    rows.under(2.0, "/Subtype", sum);
    // T10: two arrays that take turns in a cache which holds neither beside the other.
    let turns = |p: usize| {
        let numbers = |n: usize| format!("[{}]", "0 ".repeat(n));
        let annot = |k| format!("<< /Type /Annot /Subtype {k} 0 R /Rect [0 0 9 9] >> ");
        let annots = (annot(3) + &annot(4)).repeat(p / 2);
        let limits = Limits {
            cache_items: 2_000,
            ..Limits::default()
        };
        let objects = [numbers(1_500), numbers(3_000)];
        document("", &objects, &[format!("/Annots [{annots}]")], &limits)
    };
    let [one, two] = [100, 200].map(|p| spent(&turns(p), |doc| flattened(&none, doc))[1]);
    let each = (two - one) as f64 / (100.0 * (1_500.0 + 3_000.0) / 2.0);
    rows.under(2.0, "/Subtype, two in turn", each);
    let named = |p: usize, n: usize| {
        let look = "/Subtype /Form /BBox [0 0 9 9] /Resources << /ExtGState 4 0 R >>";
        let objects = [
            stream(look, &"/a gs ".repeat(p)),
            format!("<< /a << /LW 1 >> /z [{}] >>", "0 ".repeat(n)),
        ];
        let annot = "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [0 0 9 9] /AP << /N 3 0 R >> >>";
        let root = "/AcroForm << /DR << /ExtGState << /b << >> >> >> >>";
        document(root, &objects, &[format!("/Annots [{annot}]")], &limits)
    };
    let all = Annotations {
        stamp: Types::All,
        ..none.clone()
    };
    let [_, sum] = pair(named, |doc| flattened(&all, doc));
    rows.under(2.0, "/DR", sum);
    rows.pass();
}

/// An array is read once, however many pages or fields have it.
///
#[test]
fn unlink_reads_a_shared_array_once() {
    let _serial = serial();
    let mut rows = Rows::default();
    let limits = Limits::default();
    let annots = |p: usize, n: usize| {
        let mut objects = vec![
            "<< /Type /Annot /Subtype /Popup /Rect [0 0 9 9] >>".to_string(),
            format!("[3 0 R {}]", each(n, |k| format!("{} 0 R ", 5 + k))),
        ];
        objects.extend(vec!["<< /Type /Annot /Subtype /Link >>".to_string(); n]);
        document("", &objects, &vec!["/Annots 4 0 R".into(); p], &limits)
    };
    let gone = |doc: &Document| {
        unlink(doc, &[(1, ObjId::new(3, 0))]).expect("the links");
    };
    let [peak, sum] = pair(annots, gone);
    rows.under(2.0, "/Annots, peak", peak);
    rows.under(2.0, "/Annots, sum", sum);
    let kids = |p: usize, n: usize| {
        let mut objects = vec![
            "<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] >>".to_string(),
            format!("[{}]", "null ".repeat(n)),
        ];
        objects.extend(vec!["<< /Kids 4 0 R >>".to_string(); p]);
        let fields = each(p, |k| format!("{} 0 R ", 5 + k));
        let root = format!("/AcroForm << /Fields [3 0 R {fields}] >>");
        document(&root, &objects, &["/Annots [3 0 R]".into()], &limits)
    };
    let [_, sum] = pair(kids, gone);
    rows.under(2.0, "/Kids", sum);
    rows.pass();
}

/// The bytes at the peak for each token of a stream, of a plan and of an edit.
#[test]
fn a_token_is_not_kept() {
    const N: usize = 50_000;
    let _serial = serial();
    let mut rows = Rows::default();
    let file = |n: usize| {
        let content = stream("", &"a ".repeat(n));
        document(
            "",
            &[content],
            &["/Contents 3 0 R".into()],
            &Limits::default(),
        )
    };
    let bytes = |run: &dyn Fn(&Document)| {
        let [one, two] = [N, 2 * N].map(|n| spent(&file(n), run)[0]);
        (two - one) as f64 / N as f64
    };
    let plan = bytes(&|doc| {
        plan_pages(doc, &[1], true, true).expect("the plan");
    });
    let edit = bytes(&|doc| prepared(first_token(3), doc));
    rows.under(12.0, "a plan", plan);
    rows.under(12.0, "an edit", edit);
    rows.pass();
}
