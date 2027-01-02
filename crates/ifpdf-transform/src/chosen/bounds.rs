//! What a run with a list goes over, copies and converts for what many users share: counted for n
//! and 2n, and up to a limit.
use ifpdf_content::edit::Selection;
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_model::ObjId;

use super::tests::{Counts, axial, counted_in, stream};
use super::{Outcome, RunReport};
use crate::Limits;
use crate::error::{Error, code};

/// The objects of a document of `pages`, each with its content and its resources; `rest` has the
/// numbers from 3 on.
fn document(rest: &[String], pages: &[(String, String)]) -> Vec<String> {
    let first = 3 + rest.len();
    let kids: String = (0..pages.len())
        .map(|n| format!("{} 0 R ", first + n))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!(
            "<< /Type /Pages /Count {} /MediaBox [0 0 99 99] /Kids [{kids}] >>",
            pages.len()
        ),
    ];
    objects.extend_from_slice(rest);
    objects.extend(pages.iter().map(|(contents, resources)| {
        format!("<< /Type /Page /Parent 2 0 R /Contents {contents} /Resources << {resources} >> >>")
    }));
    objects
}

/// The list of the operators where `text` stands in `content`, the stream `number`.
fn all(only: &mut Selection, number: u32, content: &str, text: &str) {
    for (offset, _) in content.match_indices(text) {
        let at = Pos {
            stream: StreamRef::Object(ObjId::new(number, 0)),
            offset: offset as u64,
        };
        only.add_operator(Span { from: at, to: at });
    }
}

/// The first of them alone.
fn first(only: &mut Selection, number: u32, content: &str, text: &str) {
    let end = content.find(text).map_or(0, |at| at + text.len());
    all(only, number, &content[..end], text);
}

struct Run {
    objects: Vec<String>,
    only: Selection,
}

impl Run {
    fn with(&self, limits: &Limits) -> (Result<RunReport, Error>, Counts) {
        counted_in(&self.objects, self.only.clone(), true, limits)
    }

    /// The counts of a run where every item is changed.
    fn changed(&self) -> Counts {
        let (report, counts) = self.with(&Limits::default());
        let report = report.unwrap();
        let changed = |item: &super::Item| item.outcome == Outcome::Changed;
        assert!(report.items.iter().all(changed), "{:?}", report.items);
        counts
    }

    /// The counts of a run that ends at the limit.
    fn stopped(&self, limits: &Limits) -> Counts {
        let (report, counts) = self.with(limits);
        let error = report.err().map(|error| error.code);
        assert_eq!(error.as_deref(), Some(code::LIMIT));
        counts
    }
}

fn work(work: u64) -> Limits {
    Limits {
        work,
        ..Limits::default()
    }
}

fn memory(memory: usize) -> Limits {
    Limits {
        memory,
        ..Limits::default()
    }
}

fn keys(count: usize, prefix: &str, value: &str) -> String {
    (0..count)
        .map(|n| format!("/{prefix}{n} {value} "))
        .collect()
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 9 9]";

/// Forms that no page runs, `resources` of each, beside a chosen `sh`.
fn unrun(forms: usize, shared: String, resources: &str) -> Run {
    let content = "/A sh";
    let mut rest = vec![stream("", content), axial(), shared];
    let form = stream(&format!("{FORM} /Resources {resources}"), "");
    rest.extend((0..forms).map(|_| form.clone()));
    let page = ("3 0 R".into(), "/Shading << /A 4 0 R >>".into());
    let mut only = Selection::default();
    all(&mut only, 3, content, "/A");
    Run {
        objects: document(&rest, &[page]),
        only,
    }
}

/// Forms have one dictionary for their resources: twice the forms and twice the entries cost twice
/// the steps, where a copy for each form costs four times.
#[test]
fn shared_resources_are_gone_over_once() {
    let gone = |n: usize| {
        let shared = format!("<< /Shading << {} >> >>", keys(n, "S", "1 0 R"));
        unrun(n, shared, "5 0 R").changed().gone
    };
    let (one, two) = (gone(100), gone(200));
    assert!(one > 0 && two < one * 3, "{one} {two}");

    // Each form has a dictionary of its own.
    let own = format!("<< /Shading << {} >> >>", keys(1000, "S", "1 0 R"));
    let run = unrun(10, "null".into(), &own);
    let limit = run.changed().steps - 5_000;
    let gone = run.stopped(&work(limit)).gone;
    assert!(gone < 8_000, "{gone}");
}

/// A `BI` on many pages.
fn inline(image: &str, pages: usize, space: impl Fn(usize) -> String) -> Run {
    let pages: Vec<(String, String)> = (0..pages)
        .map(|n| ("3 0 R".into(), format!("/ColorSpace << {} >>", space(n))))
        .collect();
    let mut only = Selection::default();
    all(&mut only, 3, image, "BI");
    Run {
        objects: document(&[stream("", image)], &pages),
        only,
    }
}

const SAMPLE: &str = "BI /W 1 /H 1 /BPC 8 /CS /RGB ID abc EI";

fn calibrated(n: usize) -> String {
    let gamma = 1.0 + n as f64 / 50.0;
    format!(
        "/DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [{gamma} {gamma} {gamma}] >>]"
    )
}

/// An inline image is converted once for each colour it can have, not for each page, and no more
/// once it is refused. The conversion counts before it is made.
#[test]
fn an_inline_image_is_converted_once() {
    // What a page has for `/DefaultGray` is no matter for the colours of the image.
    let gray = |_| "/DefaultGray [/CalGray << /WhitePoint [0.9505 1 1.089] >>]".to_string();
    let made = [20, 40].map(|pages| inline(SAMPLE, pages, gray).changed().made);
    assert_eq!(made, [1, 1]);
    let broken = SAMPLE.replace("/RGB", "/RGB /F /Fl");
    for (image, wanted) in [(broken.as_str(), 1), (SAMPLE, 2)] {
        let made = [20, 40].map(|pages| {
            let (report, counts) = inline(image, pages, calibrated).with(&Limits::default());
            let left = |item: &super::Item| matches!(item.outcome, Outcome::Left { .. });
            assert!(report.unwrap().items.iter().all(left));
            counts.made
        });
        assert_eq!(made, [wanted; 2], "{image}");
    }

    let large = SAMPLE.replace("/W 1 /H 1", "/W 4000 /H 4000");
    let made = inline(&large, 1, gray).stopped(&work(100_000)).made;
    assert_eq!(made, 0);
}

/// A mesh with a function, `length` bytes of it, on pages that read its colours in their own way.
fn mesh(pages: usize, length: usize, function: &str) -> Run {
    let content = "/A sh /A sh";
    let dict = format!(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 {function}"
    );
    let rest = [stream("", content), stream(&dict, &"\0".repeat(length))];
    let pages: Vec<(String, String)> = (0..pages)
        .map(|n| {
            let space = calibrated(n);
            let own = format!("/Shading << /A 4 0 R >> /ColorSpace << {space} >>");
            ("3 0 R".into(), own)
        })
        .collect();
    let mut only = Selection::default();
    first(&mut only, 3, content, "/A");
    Run {
        objects: document(&rest, &pages),
        only,
    }
}

const PARAMETRIC: &str = "/Decode [0 99 0 99 0 1] /Function << /FunctionType 2 /Domain [0 1] \
                          /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";

/// The copies of a mesh share its data, and the limit is asked before these are copied.
#[test]
fn the_data_of_a_mesh_are_copied_once() {
    let copied = |pages| mesh(pages, 6_000, PARAMETRIC).changed().copied;
    let (one, two) = (copied(4), copied(8));
    assert_eq!((one, two), (6_000, 6_000));

    let run = mesh(1, 6_000, PARAMETRIC);
    let limit = run.changed().stored - 3_000;
    let copied = run.stopped(&memory(limit)).copied;
    assert_eq!(copied, 0);
}

/// A mesh that is converted anew for each way to read its colours counts each time.
#[test]
fn a_mesh_counts_for_each_conversion() {
    let plain = "/Decode [0 99 0 99 0 1 0 1 0 1]";
    let run = |pages, length| mesh(pages, length, plain).changed();
    let (small, large) = (run(4, 18), run(4, 60_012));
    assert!(large.steps - small.steps >= 4 * 60_012 / 64);
    let opened = mesh(8, 60_012, plain)
        .stopped(&work(small.steps + 4_000))
        .opened;
    assert!(opened < 4, "{opened}");
}

/// Paths that clip, each in a colour of its own, in a setting with `filling` between its operands
/// that one more path keeps.
fn repeated(items: usize, number: &str, filling: &str) -> Run {
    let item = "1 1 2 2 re W f ";
    let content = format!(
        "{number}{filling} 0 0 rg {}1 1 3 3 re f",
        item.repeat(items)
    );
    let mut only = Selection::default();
    all(&mut only, 3, &content, "f ");
    Run {
        objects: document(&[stream("", &content)], &[("3 0 R".into(), String::new())]),
        only,
    }
}

/// What stands between the operands of a setting is not written behind each item it serves, nor in
/// front of each `sc` in its space.
#[test]
fn a_repeated_colour_has_no_filling() {
    let setting = |n: usize| repeated(n, "1", &"%\n".repeat(n * 50)).changed().copied;
    let space = |n: usize| {
        let pair = "1 0 0 sc 1 1 2 2 re f 0 1 0 sc 1 1 3 3 re B ";
        let content = format!("/DeviceRGB{}cs {}", "%\n".repeat(n * 50), pair.repeat(n));
        let mut only = Selection::default();
        all(&mut only, 3, &content, "f ");
        let page = ("3 0 R".into(), String::new());
        let objects = document(&[stream("", &content)], &[page]);
        Run { objects, only }.changed().copied
    };
    for (name, copied) in [("rg", &setting as &dyn Fn(usize) -> usize), ("cs", &space)] {
        let (one, two) = (copied(50), copied(100));
        assert!(one > 0 && two < one * 3, "{name}: {one} {two}");
    }

    let long = format!("1.{}", "0".repeat(10_000));
    let copied = repeated(100, &long, "").stopped(&memory(400_000)).copied;
    assert!(copied < 400_000, "{copied}");
}

/// A stream on `pages` with resources of their own: a path in an uncoloured pattern, which needs a
/// name for its space, and an `sh`, which needs one for a copy. `spaces` and `shadings`: the two
/// dictionaries.
fn named(pages: usize, spaces: &str, shadings: &str, shared: &[String]) -> Run {
    let content = "/P cs 1 0 0 /U scn 1 1 2 2 re f /A sh /A sh";
    let tiling = "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 9 9] /XStep \
                  99 /YStep 99 /Resources << >>";
    let mut rest = vec![stream("", content), stream(tiling, "1 1 2 2 re f"), axial()];
    rest.extend_from_slice(shared);
    let own = format!("/Pattern << /U 4 0 R >> /ColorSpace {spaces} /Shading {shadings}");
    let pages = vec![("3 0 R".to_string(), own); pages];
    let mut only = Selection::default();
    all(&mut only, 3, content, "f ");
    first(&mut only, 3, content, "/A");
    Run {
        objects: document(&rest, &pages),
        only,
    }
}

/// The names of a dictionary that many pages have are read once, and those of each page's own up to
/// the limit.
#[test]
fn names_are_read_once() {
    const PATTERN: &str = "/P [/Pattern /DeviceRGB]";
    let spaces = |count| format!("<< {PATTERN} {} >>", keys(count, "C", "/DeviceRGB"));
    let shadings = |count| format!("<< /A 5 0 R {} >>", keys(count, "S", "5 0 R"));
    let shared = |n: usize| named(n, "6 0 R", "7 0 R", &[spaces(n * 10), shadings(n * 10)]);
    let (one, two) = (shared(20).changed().gone, shared(40).changed().gone);
    assert!(one > 0 && two < one * 3, "{one} {two}");

    for (name, run) in [
        ("spaces", named(6, &spaces(5_000), &shadings(1), &[])),
        ("shadings", named(6, &spaces(1), &shadings(5_000), &[])),
    ] {
        let counts = run.changed();
        let gone = run.stopped(&work(counts.steps - 12_000)).gone;
        assert!(gone < counts.gone - 5_000, "{name}: {} {gone}", counts.gone);
    }
}

/// An `sh` in n streams, each on a page where it finds a shading to copy, and all on one page where
/// it stays: there each new name gets the shading written in the dictionary, and that counts first.
#[test]
fn a_shading_under_many_names_counts_for_each() {
    let run = |n: usize, entries: usize| {
        let content = "/A sh /A sh";
        let mut rest = vec![axial()];
        rest.extend((0..n).map(|_| stream("", content)));
        let mut pages: Vec<(String, String)> = (0..n)
            .map(|k| (format!("{} 0 R", 4 + k), "/Shading << /A 3 0 R >>".into()))
            .collect();
        let parts: String = (0..n).map(|k| format!("{} 0 R ", 4 + k)).collect();
        let more = keys(entries, "More", "0");
        let stays = axial()
            .replace("/DeviceRGB", "/DeviceCMYK")
            .replace("/C0 [1 0 0] /C1 [0 0 1]", "/C0 [1 0 0 0] /C1 [0 0 1 0]");
        let stays = stays.replacen("<<", &format!("<< {more}"), 1);
        pages.push((format!("[{parts}]"), format!("/Shading << /A {stays} >>")));
        let mut only = Selection::default();
        (0..n).for_each(|k| first(&mut only, 4 + k as u32, content, "/A"));
        Run {
            objects: document(&rest, &pages),
            only,
        }
    };
    let (small, large) = (run(10, 1).changed(), run(10, 1_000).changed());
    assert!(large.stored - small.stored >= 10 * 1_000 * 20);
    let weighed = run(10, 1_000)
        .stopped(&memory(small.stored + 100_000))
        .weighed;
    assert!(weighed < 10, "{weighed}");
}

/// Images with a colour key get new masks: each finds its image at once.
#[test]
fn a_new_mask_finds_its_image() {
    let searched = |n: usize| {
        let content: String = (0..n).map(|k| format!("/I{k} Do ")).collect();
        let names: String = (0..n).map(|k| format!("/I{k} {} 0 R ", 4 + k)).collect();
        let image = stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Mask [0 0 0 0 0 0]",
            "abc",
        );
        let mut rest = vec![stream("", &content)];
        rest.extend((0..n).map(|_| image.clone()));
        let page = ("3 0 R".into(), format!("/XObject << {names} >>"));
        let mut only = Selection::default();
        (0..n).for_each(|k| only.add_object(ObjId::new(4 + k as u32, 0)));
        let objects = document(&rest, &[page]);
        Run { objects, only }.changed().searched
    };
    let (one, two) = (searched(50), searched(100));
    assert!(one > 0 && two < one * 3, "{one} {two}");
}

/// What a setting needs is looked for among what it needed before, which counts: here a pattern with
/// colours of its own, another one on each page.
#[test]
fn a_search_of_the_colours_of_a_setting_counts() {
    let run = |n: usize| {
        let content = "/Pattern cs /U scn 1 1 2 2 re f";
        let tiling = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] \
                      /XStep 99 /YStep 99 /Resources << >>";
        let mut rest = vec![stream("", content)];
        rest.extend((0..n).map(|_| stream(tiling, "1 1 2 2 re f")));
        let pages: Vec<(String, String)> = (0..n)
            .map(|k| ("3 0 R".into(), format!("/Pattern << /U {} 0 R >>", 4 + k)))
            .collect();
        let mut only = Selection::default();
        all(&mut only, 3, &format!("{content} "), "f ");
        Run {
            objects: document(&rest, &pages),
            only,
        }
    };
    let searches = |n: usize| (n * (n - 1) / 2) as u64;
    let (one, two) = (
        run(100).with(&Limits::default()).1.steps,
        run(200).with(&Limits::default()).1.steps,
    );
    assert!(two - one >= searches(200) - searches(100), "{one} {two}");
}
