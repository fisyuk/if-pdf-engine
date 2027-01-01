//! Bombs of the annotations operation: 10⁵ annotations on one page and 10⁴ pages of 10 each: the
//! time is linear (the ratio of time to N for two sizes ≤ 2.5); `/Annots` is a reference to an
//! array of 10⁶ `null`; a `/Parent` loop among popups; 0 panics. Release only, one at a time:
//! `cargo test --release -p ifpdf-content --features probes --test edit_annots_bombs -- --ignored
//! --exact <name>`; the peak memory is `/usr/bin/time -l` on the test binary with the same filter.
//!
//!
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ifpdf_content::edit::annots::{self, Annotations, Purpose, Report, Types};
use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, ErrorKind, Limits, Name, ObjId, Object,
};

/// A PDF 1.7 from the bodies of objects 1…n in order (the number = the place + 1); a body is
/// written straight into the output.
fn file(count: u32, body: impl Fn(u32, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::with_capacity(count as usize);
    for number in 1..=count {
        offsets.push(out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        body(number, &mut out);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", count + 1).as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            count + 1
        )
        .as_bytes(),
    );
    out
}

/// The dictionary of the object `id` of the document.
fn dict(doc: &Document, id: u32) -> Dict {
    match &doc
        .get(ObjId::new(id, 0))
        .expect("reading")
        .expect("object")
        .body
    {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

/// The direct `/Annots` of the page `id`.
fn annots_of(doc: &Document, id: u32) -> Vec<Object> {
    match dict(doc, id).get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        other => panic!("/Annots is a direct array: {other:?}"),
    }
}

fn limits() -> Limits {
    Limits {
        entries: 200_000,
        ..Limits::default()
    }
}

fn open(bytes: Vec<u8>, limits: &Limits) -> Document {
    Document::open(Bytes::from(bytes), limits).expect("the file opens")
}

/// A triple of annotations from the number `first`: a `Square` (`/F 4`, `/Popup` to the next), a
/// closed popup (`/Parent` to the `Square`) and a hidden `Circle` (`/F 2`).
fn triple(first: u32, number: u32, page: u32, out: &mut Vec<u8>) {
    let text = match (number - first) % 3 {
        0 => format!(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /P {page} 0 R \
             /Popup {} 0 R >>",
            number + 1
        ),
        1 => format!(
            "<< /Type /Annot /Subtype /Popup /Rect [10 0 20 10] /F 4 /Parent {} 0 R >>",
            number - 1
        ),
        _ => String::from("<< /Type /Annot /Subtype /Circle /Rect [20 0 30 10] /F 2 >>"),
    };
    out.extend_from_slice(text.as_bytes());
}

const CONTENT: &[u8] = b"<< /Length 14 >>\nstream\n0 0 10 10 re f\nendstream";

/// One page with `n` annotations (`n` a multiple of 3): 1 is the catalog, 2 the tree, 3 the page, 4
/// the content, 5… the annotations.
fn one_page(n: u32) -> Vec<u8> {
    file(4 + n, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => {
            out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                  /Annots [",
            );
            for id in 5..5 + n {
                out.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            out.extend_from_slice(b"] >>");
        }
        4 => out.extend_from_slice(CONTENT),
        _ => triple(5, number, 3, out),
    })
}

/// `pages` pages of `per` annotations each (`per` a multiple of 3): 1 is the catalog, 2 the tree, 3
/// the shared content; the page k (from 0) is the object 4 + k·(per + 1), its annotations follow
/// it.
fn many_pages(pages: u32, per: u32) -> Vec<u8> {
    let step = per + 1;
    let page_of = |k: u32| 4 + k * step;
    file(3 + pages * step, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => {
            out.extend_from_slice(b"<< /Type /Pages /Kids [");
            for k in 0..pages {
                out.extend_from_slice(format!("{} 0 R ", page_of(k)).as_bytes());
            }
            out.extend_from_slice(format!("] /Count {pages} >>").as_bytes());
        }
        3 => out.extend_from_slice(CONTENT),
        _ => {
            let k = (number - 4) / step;
            let page = page_of(k);
            if number == page {
                out.extend_from_slice(
                    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 3 0 R \
                      /Annots [",
                );
                for id in page + 1..page + step {
                    out.extend_from_slice(format!("{id} 0 R ").as_bytes());
                }
                out.extend_from_slice(b"] >>");
            } else {
                triple(page + 1, number, page, out);
            }
        }
    })
}

/// `keep: Only{Square}`, `stamp: All`, print: the popups are closed and the `Circle` is hidden: the
/// candidates are invisible, removed; each `Square` loses the key `/Popup` (T9). The model is read
/// on every page.
fn plan() -> Annotations {
    Annotations {
        keep: Types::Only([Name::new("Square")].into_iter().collect()),
        stamp: Types::All,
        purpose: Purpose::Print,
    }
}

/// The time of the operation `plan` on a small and a large input, and the outcome of each: the
/// least of `cpu_time::ROUNDS` thread-CPU samples per input, the two inputs taking turns, the
/// input opened anew for each sample, outside the measurement.
fn timed(
    inputs: [&[u8]; 2],
    plan: &Annotations,
    limits: &Limits,
) -> [(Duration, Report, Document); 2] {
    let mut last = [None, None];
    let times: [Duration; 2] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let mut doc = open(inputs[index].to_vec(), limits);
        let (spent, report) = cpu_time::spent(|| {
            annots::apply(&mut doc, plan, &EditOptions::default()).expect("operation")
        });
        last[index] = Some((report, doc));
        spent
    });
    let [small, large] = last.map(|outcome| outcome.expect("at least one round"));
    [(times[0], small.0, small.1), (times[1], large.0, large.1)]
}

fn check(report: &Report, triples: usize) {
    assert_eq!(report.kept.get(&Name::new("Square")), Some(&triples));
    assert_eq!(report.dropped.get(&Name::new("Popup")), Some(&triples));
    assert_eq!(report.dropped.get(&Name::new("Circle")), Some(&triples));
    assert!(report.stamped.is_empty());
    assert!(report.content_removed);
}

/// The ratio of time to N for the large and the small size.
fn ratio(small: (Duration, u32), large: (Duration, u32)) -> f64 {
    let per = |(time, n): (Duration, u32)| time.as_secs_f64() / f64::from(n);
    per(large) / per(small)
}

#[test]
#[ignore = "bomb: release, one by one"]
fn many_annotations_on_one_page_linear() {
    let limits = limits();
    let (small, large) = (20_001, 100_002);
    let [(t1, report, _), (t2, large_report, doc)] =
        timed([&one_page(small), &one_page(large)], &plan(), &limits);
    check(&report, small as usize / 3);
    check(&large_report, large as usize / 3);
    // T9: the kept `Square`s have no `/Popup`, `/Annots` holds only them.
    assert_eq!(annots_of(&doc, 3).len(), large as usize / 3);
    assert!(dict(&doc, 5).get(b"Popup").is_none());
    let r = ratio((t1, small), (t2, large));
    eprintln!("one page: {small} — {t1:?}, {large} — {t2:?}, ratio {r:.2}");
    assert!(r <= 2.5, "the time is not linear: {r:.2}");
}

#[test]
#[ignore = "bomb: release, one by one"]
fn many_pages_linear() {
    let limits = limits();
    let (small, large) = (2_000, 10_000);
    let [(t1, report, _), (t2, large_report, _)] = timed(
        [&many_pages(small, 9), &many_pages(large, 9)],
        &plan(),
        &limits,
    );
    check(&report, small as usize * 3);
    check(&large_report, large as usize * 3);
    let r = ratio((t1, small), (t2, large));
    eprintln!("pages: {small} — {t1:?}, {large} — {t2:?}, ratio {r:.2}");
    assert!(r <= 2.5, "the time is not linear: {r:.2}");
}

/// `/Annots` is a reference to an array of 10⁶ `null` and a `Square` at the end: at the default
/// limits `Limit`, at raised ones the `Square` is removed, the `null`s stay, a warning
/// `annots.not_annotation`.
#[test]
#[ignore = "bomb: release, one by one"]
fn million_nulls() {
    const NULLS: usize = 1_000_000;
    let bytes = file(6, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => out.extend_from_slice(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
              /Annots 5 0 R >>",
        ),
        4 => out.extend_from_slice(CONTENT),
        5 => {
            out.push(b'[');
            for _ in 0..NULLS {
                out.extend_from_slice(b"null ");
            }
            out.extend_from_slice(b"6 0 R]");
        }
        _ => out.extend_from_slice(b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 >>"),
    });
    let drop_all = Annotations {
        keep: Types::None,
        stamp: Types::None,
        purpose: Purpose::Print,
    };
    let mut doc = open(bytes.clone(), &Limits::default());
    let start = Instant::now();
    let error =
        annots::apply(&mut doc, &drop_all, &EditOptions::default()).expect_err("the items limit");
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(doc.store().changed().next().is_none());
    eprintln!("10⁶ null, default limits: {:?}", start.elapsed());
    let raised = Limits {
        items: 2_000_000,
        value_items: 2_000_000,
        ..Limits::default()
    };
    let mut doc = open(bytes, &raised);
    let start = Instant::now();
    let report = annots::apply(&mut doc, &drop_all, &EditOptions::default()).expect("operation");
    eprintln!("10⁶ null, raised limits: {:?}", start.elapsed());
    assert_eq!(report.dropped.get(&Name::new("Square")), Some(&1));
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "annots.not_annotation")
    );
    let items = annots_of(&doc, 3);
    assert_eq!(items.len(), NULLS);
    assert!(items.iter().all(|item| *item == Object::Null));
}

/// A `/Parent` loop among popups: 5 ↔ 6, 7 is its own parent, 8 points to `Square` 9, whose
/// `/Popup` is 8. All plans are an outcome or a refusal, with no panic and no hang.
#[test]
#[ignore = "bomb: release, one by one"]
fn popup_parent_cycle() {
    let bytes = file(9, |number, out| {
        let text = match number {
            1 => String::from("<< /Type /Catalog /Pages 2 0 R >>"),
            2 => String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            3 => String::from(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                 /Annots [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R] >>",
            ),
            4 => String::from_utf8(CONTENT.to_vec()).expect("text"),
            5 => popup_text(6),
            6 => popup_text(5),
            7 => popup_text(7),
            8 => popup_text(9),
            _ => String::from(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /Popup 8 0 R \
                 /Parent 9 0 R >>",
            ),
        };
        out.extend_from_slice(text.as_bytes());
    });
    let names = |list: &[&str]| -> BTreeSet<Name> { list.iter().map(|n| Name::new(*n)).collect() };
    let start = Instant::now();
    let mut outcomes = Vec::new();
    for keep in [
        Types::None,
        Types::Only(names(&["Popup"])),
        Types::Only(names(&["Square"])),
        Types::Only(names(&["Popup", "Square"])),
    ] {
        for stamp in [Types::None, Types::All] {
            for purpose in [Purpose::Print, Purpose::View] {
                let mut doc = open(bytes.clone(), &Limits::default());
                let plan = Annotations {
                    keep: keep.clone(),
                    stamp: stamp.clone(),
                    purpose,
                };
                let result = annots::apply(&mut doc, &plan, &EditOptions::default());
                if let Err(error) = &result {
                    assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
                    assert!(doc.store().changed().next().is_none());
                }
                outcomes.push(result.is_ok());
            }
        }
    }
    assert!(outcomes.iter().any(|ok| *ok));
    let doc = open(bytes, &Limits::default());
    let page = doc.page(1).expect("page").expect("is readable");
    for purpose in [Purpose::Print, Purpose::View] {
        let _ = page.annotations_for(purpose);
    }
    eprintln!("/Parent cycle: {:?}", start.elapsed());
}

/// An open visible popup with the parent `parent`.
fn popup_text(parent: u32) -> String {
    format!(
        "<< /Type /Annot /Subtype /Popup /Rect [0 0 10 10] /F 4 /Open true /Parent {parent} 0 R >>"
    )
}

/// One page with `n` `Square` annotations (`/F 4`) with one shared appearance: 1 is the catalog, 2
/// the tree, 3 the page, 4 the content, 5 the appearance, 6… the annotations.
fn one_view(n: u32) -> Vec<u8> {
    file(5 + n, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => {
            out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                  /Annots [",
            );
            for id in 6..6 + n {
                out.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            out.extend_from_slice(b"] >>");
        }
        4 => out.extend_from_slice(CONTENT),
        5 => out.extend_from_slice(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> \
              /Length 14 >>\nstream\n0 0 10 10 re f\nendstream",
        ),
        _ => {
            let x = number % 190;
            out.extend_from_slice(
                format!(
                    "<< /Type /Annot /Subtype /Square /Rect [{x} 0 {} 10] /F 4 \
                     /AP << /N 5 0 R >> >>",
                    x + 10
                )
                .as_bytes(),
            );
        }
    })
}

/// P2, 'Bombs': 10⁵ annotations with one appearance on a page: all are flattened, in the page
/// resources there is one appearance entry, the flattening part ≤ 10⁵ · 64 bytes, the time is
/// linear.
#[test]
#[ignore = "bomb: release, one by one"]
fn many_stamps_of_one_view_linear() {
    let limits = limits();
    let plan = Annotations {
        keep: Types::None,
        stamp: Types::All,
        purpose: Purpose::Print,
    };
    let (small, large) = (20_000, 100_000);
    let [(t1, report, _), (t2, large_report, doc)] =
        timed([&one_view(small), &one_view(large)], &plan, &limits);
    for (report, n) in [(&report, small), (&large_report, large)] {
        assert_eq!(
            report.stamped.get(&Name::new("Square")),
            Some(&(n as usize))
        );
    }
    let page = dict(&doc, 3);
    let Some(Object::Dict(resources)) = page.get(b"Resources") else {
        panic!("/Resources: {page:?}");
    };
    let Some(Object::Dict(xobjects)) = resources.get(b"XObject") else {
        panic!("/XObject: {resources:?}");
    };
    assert_eq!(xobjects.len(), 1, "one appearance entry");
    let Some(Object::Array(parts)) = page.get(b"Contents") else {
        panic!("/Contents");
    };
    let last = parts
        .last()
        .and_then(Object::as_ref_id)
        .expect("flattening part");
    let Body::Stream(stream) = &doc.get(last).expect("part").expect("present").body else {
        panic!("the part is not a stream");
    };
    let mut work = ifpdf_model::filter::Work::new(1 << 30);
    let mut size = 0usize;
    doc.decode(stream, 1 << 30, &mut work, |chunk| size += chunk.len())
        .expect("decompression");
    assert!(size <= large as usize * 64, "flattening part: {size} bytes");
    let r = ratio((t1, small), (t2, large));
    eprintln!(
        "one appearance: {small} — {t1:?}, {large} — {t2:?}, ratio {r:.2}, part {size} bytes"
    );
    assert!(r <= 2.5, "the time is not linear: {r:.2}");
}

/// One page: `n` annotations alternating `Square` (stays) and `Stamp` (is flattened, shared
/// appearance 5); the `/Rect`s do not intersect; `views`: each `Stamp` has its own appearance
/// (objects after the annotations). 1 is the catalog, 2 the tree, 3 the page, 4 the content, 5 the
/// appearance, 6… the annotations.
fn alternating(n: u32, views: bool) -> Vec<u8> {
    let extra = if views { n } else { 0 };
    file(5 + n + extra, |number, out| match number {
        1 => out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>"),
        2 => out.extend_from_slice(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        3 => {
            out.extend_from_slice(
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                  /Annots [",
            );
            for id in 6..6 + n {
                out.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            out.extend_from_slice(b"] >>");
        }
        4 => out.extend_from_slice(CONTENT),
        _ if number == 5 || number >= 6 + n => out.extend_from_slice(
            b"<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >> \
              /Length 14 >>\nstream\n0 0 10 10 re f\nendstream",
        ),
        _ => {
            let at = number - 6;
            let x = f64::from(at) * 2.0;
            let (subtype, view) = if at % 2 == 0 {
                ("Square", 5)
            } else if views {
                ("Stamp", 6 + n + at)
            } else {
                ("Stamp", 5)
            };
            out.extend_from_slice(
                format!(
                    "<< /Type /Annot /Subtype /{subtype} /Rect [{x} 0 {} 1] /F 4 \
                     /AP << /N {view} 0 R >> >>",
                    x + 1.0
                )
                .as_bytes(),
            );
        }
    })
}

/// The operation time on `alternating` for two sizes; the ratio to N.
fn alternating_ratio(views: bool, small: u32, large: u32) -> f64 {
    let limits = limits();
    let [(t1, report, _), (t2, large_report, _)] = timed(
        [&alternating(small, views), &alternating(large, views)],
        &plan(),
        &limits,
    );
    for (report, n) in [(&report, small), (&large_report, large)] {
        assert_eq!(
            report.stamped.get(&Name::new("Stamp")),
            Some(&(n as usize / 2))
        );
        assert_eq!(
            report.kept.get(&Name::new("Square")),
            Some(&(n as usize / 2))
        );
        assert!(report.warnings.iter().all(|w| w.code != "annots.order"));
    }
    let r = ratio((t1, small), (t2, large));
    eprintln!("views {views}: {small} — {t1:?}, {large} — {t2:?}, ratio {r:.2}");
    r
}

/// The kept and flattened ones alternate, the `/Rect`s do not intersect (`annots.order`
/// checks every pair): the time is linear.
#[test]
#[ignore = "bomb: release, one by one"]
fn order_check_linear() {
    let r = alternating_ratio(false, 20_000, 100_000);
    assert!(r <= 2.5, "the time is not linear: {r:.2}");
}

/// Each flattened one has its own appearance (`add_resource` for each): the time is linear (the
/// sizes are within the number of xref entries of `limits()`).
#[test]
#[ignore = "bomb: release, one by one"]
fn many_views_linear() {
    let r = alternating_ratio(true, 10_000, 50_000);
    assert!(r <= 2.5, "the time is not linear: {r:.2}");
}
