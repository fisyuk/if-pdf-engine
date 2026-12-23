//! The limits margin and `pdf.gs_limit` on the ready pages of the corpus (A4).
//!
//!
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test corpus -- --ignored --nocapture
//! ```

#[path = "synthetic/cases.rs"]
#[allow(dead_code)]
mod cases;
mod common;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::Expect;
use common::*;
use ifpdf_render::{ColorLimits, Error, Limits, Rendered, render};

/// The largest by each count and where it is.
#[derive(Default)]
struct Max {
    pixels: (u64, String),
    edges: (u64, String),
    records: (u64, String),
    work: (u64, String),
    memory: (u64, String),
    function_ops: (u64, String),
    links: (u64, String),
    decoded: (u64, String),
    color_memory: (u64, String),
    spots: (u64, String),
}

impl Max {
    fn add(&mut self, rendered: &Rendered, name: &str) {
        let put = |slot: &mut (u64, String), v: u64| {
            if v > slot.0 {
                *slot = (v, name.to_string());
            }
        };
        let spent = &rendered.spent;
        put(&mut self.pixels, spent.pixels);
        put(&mut self.edges, spent.edges as u64);
        put(&mut self.records, spent.records);
        put(&mut self.work, spent.work);
        put(&mut self.memory, spent.memory);
        put(&mut self.function_ops, spent.color.function_ops);
        put(&mut self.links, spent.color.links as u64);
        put(&mut self.decoded, spent.color.decoded);
        put(&mut self.color_memory, spent.color.memory);
        // Spot colourant planes with their own buffer (the `spots` limit): named ones and the
        // shared buffer.
        let shared = rendered.plates.shared.is_some() as u64;
        put(
            &mut self.spots,
            (rendered.plates.planes.len() as u64).saturating_sub(4) + shared,
        );
    }

    /// The table and the margin check: the default limit ≥ 100 × the largest, except `pixels` and
    /// `memory` (the page size sets them, the margin is how many times the page is repainted). The
    /// colour count: `function_ops` — ≥ 1000×; `decoded` and `cache` — ≥ 16× (one CMYK profile and
    /// its link set them); `links` and `spots` — only in the table (the justification by number).
    ///
    fn report(&self, title: &str) {
        let limits = Limits::default();
        eprintln!("{title}: count\tmaximum\tlimit\tmargin\twhere");
        let rows = [
            ("pixels", &self.pixels, limits.pixels),
            ("edges", &self.edges, limits.edges as u64),
            ("records", &self.records, limits.records),
            ("work", &self.work, limits.work),
            ("memory", &self.memory, limits.memory),
        ];
        for (what, (max, at), limit) in rows {
            let margin = limit / (*max).max(1);
            eprintln!("{title}: {what}\t{max}\t{limit}\t{margin}×\t{at}");
            if !matches!(what, "pixels" | "memory") {
                assert!(margin >= 100, "{title}: margin {what} {margin}× < 100×");
            }
        }
        let color = ColorLimits::default();
        let rows = [
            (
                "function_ops",
                &self.function_ops,
                color.function_ops,
                Some(1000),
            ),
            ("links", &self.links, color.links as u64, None),
            ("decoded", &self.decoded, color.decoded as u64, Some(16)),
            ("cache", &self.color_memory, color.cache as u64, Some(16)),
            ("spots", &self.spots, color.spots as u64, None),
        ];
        let mut short = Vec::new();
        for (what, (max, at), limit, least) in rows {
            let margin = limit / (*max).max(1);
            eprintln!("{title}: {what}\t{max}\t{limit}\t{margin}×\t{at}");
            if let Some(least) = least
                && margin < least
            {
                short.push(format!("{what} {margin}× < {least}×"));
            }
        }
        assert!(
            short.is_empty(),
            "{title}: the margin is below the threshold: {}",
            short.join(", ")
        );
    }
}

/// Synthetics at 600 ppi (pages no larger than 100 × 100 pt) or at their own resolution.
#[test]
#[ignore]
fn synthetic_spent_at_600() {
    let mut max = Max::default();
    for case in cases::all() {
        if !matches!(case.expect, Expect::Match) {
            continue;
        }
        let ppi = *case.ppis.iter().max().unwrap();
        let doc = open(&case.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(ppi);
        options.page_box = case.page_box;
        let rendered = render(&doc, &page, &options).unwrap();
        max.add(&rendered, &format!("{} {ppi}", case.name));
    }
    max.report("синтетика");
}

/// The ready pages of the corpus at 600 ppi: `Ok`, without `pdf.gs_limit`; the largest counts.
/// `NotReady` only 'Ilya' (a gs colour conversion complaint) — by a count, without an error.
#[test]
#[ignore]
fn ready_corpus_at_600() {
    let root = gsref::cli::main_checkout().expect("main copy");
    let list = root.join("corpus-private/s115/ready.tsv");
    let text = std::fs::read_to_string(&list).expect("corpus-private/s115/ready.tsv");
    let rows: Vec<(String, String, usize)> = text
        .lines()
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c[0].to_string(), c[1].to_string(), c[2].parse().unwrap())
        })
        .collect();
    let max = Mutex::new(Max::default());
    let errors = Mutex::new(Vec::new());
    let complaints = AtomicUsize::new(0);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, label, number)) = rows.get(k) else {
                        break;
                    };
                    let name = if label.is_empty() {
                        format!("строка {} стр. {number}", k + 1)
                    } else {
                        format!("{label} стр. {number}")
                    };
                    let bytes = std::fs::read(path).unwrap();
                    let doc = open(&bytes);
                    let page = doc.page(*number).unwrap().unwrap();
                    match render(&doc, &page, &common::gs_options(600)) {
                        Ok(r) => {
                            if r.warnings.iter().any(|w| w.code == "pdf.gs_limit") {
                                errors.lock().unwrap().push(format!("{name}: pdf.gs_limit"));
                            }
                            max.lock().unwrap().add(&r, &name);
                        }
                        // A gs colour conversion complaint — an A4 'we cannot', not a limit
                        // error.
                        Err(Error::NotReady(missing))
                            if missing.iter().all(|m| m.task == "Ilya") =>
                        {
                            complaints.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) => errors.lock().unwrap().push(format!("{name}: {}", e.code())),
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    eprintln!(
        "corpus: pages {}, 'we cannot' with a gs complaint {}",
        rows.len(),
        complaints.into_inner()
    );
    max.into_inner().unwrap().report("корпус");
}
