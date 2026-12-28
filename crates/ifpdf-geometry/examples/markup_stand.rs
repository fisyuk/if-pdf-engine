//! The boxes of `markup_on_screen` on files.
//!
//! `markup_stand <list> [<threads>]`: `<list>` holds lines `<key>\t<file>`. Every page with a markup
//! annotation that `MarkupOnScreen` draws is rendered at 72 ppi with the comments and without them.
//! A line for each such page: its key, the answer (`boxes` or the reason of `page`), the samples that
//! differ outside the boxes, the share of the page inside them. No name and no text of a file.
//!
//! `markup_stand --work <file>`: the work of the call's run on page 1.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_content::compositor::content_composes;
use ifpdf_content::{Flow, Interpreter, Omitted, Operator, Outcome, Paint, Scope, Sink};
use ifpdf_geometry::{AnnotationChoice, MarkupArea, Options, markup_on_screen};
use ifpdf_model::{Bytes, Document, Limits, Page};
use ifpdf_render::{Plates, Samples, render};

struct Nothing;

impl Sink for Nothing {
    fn omitted(&mut self, _: Omitted) {}
    fn operator(&mut self, _: &Operator<'_>) -> Flow {
        Flow::Continue
    }
    fn paint(&mut self, _: &Paint<'_>) -> Flow {
        Flow::Continue
    }
    fn enter(&mut self, _: &Scope<'_>) -> Flow {
        Flow::Continue
    }
}

fn open(file: &Path) -> Option<Document> {
    let bytes = std::fs::read(file).ok()?;
    Document::open(Bytes::from(bytes), &Limits::default()).ok()
}

/// The run of the call, for its reason and its work.
fn comments(doc: &Document, page: &Page<'_>) -> Result<Outcome, ifpdf_model::Error> {
    let options = ifpdf_content::Options {
        annotations: AnnotationChoice::MarkupOnScreen,
        ..Default::default()
    };
    let mut run = Interpreter::with_layers(doc, doc.layers_ignored(), options);
    run.set_gs_reading(true);
    run.set_viewer_appearances(true);
    run.markup(page, &mut Nothing)
}

fn reason(doc: &Document, page: &Page<'_>) -> &'static str {
    match comments(doc, page) {
        Err(_) => "page: error",
        Ok(_) if doc.gs_stop() => "page: c, the stop variant",
        Ok(run) if !run.inks.spots.is_empty() => "page: b, a spot colourant",
        Ok(run) if content_composes(&run.features) => "page: a, composed by the comment",
        Ok(_) => "page: no bounds",
    }
}

fn plates(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
) -> Result<Plates, String> {
    let mut options = ifpdf_render::Options::new(72);
    options.annotations = annotations;
    let done = render(doc, page, &options).map_err(|error| error.code().to_owned())?;
    Ok(done.plates)
}

/// The samples outside `boxes` that differ, and the share of the pixels inside.
fn outside(page: &Page<'_>, with: &Plates, without: &Plates, boxes: &[[f64; 4]]) -> (usize, f64) {
    let (width, height) = (with.width as usize, with.height as usize);
    let media = page.media_box();
    let (w, h) = (media.right - media.left, media.top - media.bottom);
    // Unrotated, from the upper left corner, as parts of the page.
    let turned = |[x, y]: [f64; 2]| {
        let (x, y) = ((x - media.left) / w, (media.top - y) / h);
        let (x, y) = match page.rotate().rem_euclid(360) {
            90 => (1.0 - y, x),
            180 => (1.0 - x, 1.0 - y),
            270 => (y, 1.0 - x),
            _ => (x, y),
        };
        [x * width as f64, y * height as f64]
    };
    let mut inside = vec![false; width * height];
    for [x0, y0, x1, y1] in boxes {
        let (a, b) = (turned([*x0, *y0]), turned([*x1, *y1]));
        let from = |a: f64, b: f64| (a.min(b).floor() - 2.0).max(0.0) as usize;
        let to = |a: f64, b: f64, end: usize| ((a.max(b).ceil() + 2.0).max(0.0) as usize).min(end);
        for y in from(a[1], b[1])..to(a[1], b[1], height) {
            for x in from(a[0], b[0])..to(a[0], b[0], width) {
                inside[y * width + x] = true;
            }
        }
    }
    let mut count = 0;
    for (a, b) in with.planes.iter().zip(&without.planes) {
        if let (Samples::U8(a), Samples::U8(b)) = (&a.samples, &b.samples) {
            let differs = a.iter().zip(b.iter()).zip(&inside);
            count += differs
                .filter(|((a, b), inside)| a != b && !**inside)
                .count();
        }
    }
    if with.planes.len() != without.planes.len() {
        count = usize::MAX;
    }
    let share = inside.iter().filter(|inside| **inside).count() as f64;
    (count, share / (width * height).max(1) as f64)
}

/// The lines of one file: the page, the answer and what is measured.
fn file(key: &str, path: &Path) -> Vec<(String, &'static str, usize, f64)> {
    let mut lines = Vec::new();
    let Some(doc) = open(path) else { return lines };
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let choice = AnnotationChoice::MarkupOnScreen;
        let Ok((list, _)) = page.annotations_chosen(choice) else {
            lines.push((format!("{key}:{number}"), "refused: the list", 0, 0.0));
            continue;
        };
        if !list.value.iter().any(|a| a.is_markup() && a.shown()) {
            continue;
        }
        let place = format!("{key}:{number}");
        let line = match markup_on_screen(&doc, &page, &Options::default()) {
            Err(_) => (place, "refused: the call", 0, 0.0),
            Ok(MarkupArea::Boxes(boxes)) => {
                let without = plates(&doc, &page, AnnotationChoice::WithoutMarkup);
                match (plates(&doc, &page, choice), without) {
                    (Ok(with), Ok(without)) => {
                        let (count, share) = outside(&page, &with, &without, &boxes);
                        (place, "boxes", count, share)
                    }
                    (Err(_), Err(_)) => (place, "boxes, neither render", 0, 0.0),
                    _ => (place, "boxes, one render", 0, 0.0),
                }
            }
            Ok(_) => (place, reason(&doc, &page), 0, 0.0),
        };
        lines.push(line);
    }
    lines
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, path] = &args[..]
        && flag == "--work"
    {
        let doc = open(Path::new(path)).expect("a document");
        let page = doc.page(1).expect("page 1").expect("page 1");
        let start = std::time::Instant::now();
        let area = markup_on_screen(&doc, &page, &Options::default()).expect("an area");
        let took = start.elapsed();
        let spent = comments(&doc, &page).expect("a run").spent;
        let whole = Interpreter::with_layers(&doc, doc.layers_ignored(), Default::default())
            .inks(&page)
            .expect("a run")
            .spent;
        println!("{area:?} in {took:?}");
        println!(
            "the call: {} operators, {} bytes",
            spent.operators, spent.bytes
        );
        println!(
            "the page: {} operators, {} bytes",
            whole.operators, whole.bytes
        );
        return;
    }
    let list = std::fs::read_to_string(args.first().expect("a list")).expect("a list");
    let threads = args.get(1).map_or(4, |n| n.parse().expect("threads"));
    let rows: Vec<(&str, &str)> = list.lines().filter_map(|l| l.split_once('\t')).collect();
    let (next, out) = (AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some((key, path)) = rows.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let lines = file(key, Path::new(path));
                    out.lock().expect("lines").insert((*key).to_owned(), lines);
                }
            });
        }
    });
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut wrong, mut shares) = (0, Vec::new());
    for (place, answer, differs, share) in out.into_inner().expect("lines").into_values().flatten()
    {
        *count.entry(answer).or_default() += 1;
        if answer == "boxes" {
            shares.push(share);
            wrong += usize::from(differs > 0);
        }
        println!("{place}\t{answer}\t{differs}\t{share:.4}");
    }
    shares.sort_by(f64::total_cmp);
    let at = |part: f64| shares.get((shares.len() as f64 * part) as usize).copied();
    println!("# files {}, pages by answer {count:?}", rows.len());
    println!("# pages that differ outside the boxes: {wrong}");
    println!(
        "# share of the page inside: median {:?}, 90 % {:?}",
        at(0.5),
        at(0.9)
    );
}
