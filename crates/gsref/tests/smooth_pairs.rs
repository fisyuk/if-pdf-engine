//! 'gs against gs' pairs of one drawing, the comparison is `run::execute` with the side
//! 'original division' and a mask by its coverage. Not part of the usual run (`#[ignore]`).
//!
//!
//! The list: lines 'variant, original drawing, label, type, dpi, coverage plate' separated by tabs.
//! The side is the original drawing (the gs reference of the same recipe), the mask M is the pixels
//! where its coverage plate is non-empty; the source is `Patch` for types 6, 7 and `Shade` for 1,
//! 4, 5. The reference is the variant. The result is a TSV: label, dpi, bit depth, the result of
//! the page and for each unit with a mask — M pixels, 'smooth colour', above the threshold, over
//! the tolerance, 'edge shift', real ones, shifts, groups with a skew, page skew, 'smooth shift' on
//! the edge, 'crack', blobs of the tolerance candidates and pixels in the largest one (decision
//! (A)), the largest regions of the 'real' ones (frame, pixels, largest |Δ|).
//!
//!
//! Run: `GSREF_SMOOTH_PAIRS=<list> GSREF_SMOOTH_OUT=<result.tsv> GSREF_SMOOTH_BITS=8,16 cargo test
//! --release -p gsref --features probes --test smooth_pairs -- --ignored`. Rollbacks for the
//! measurement: `GSREF_SMOOTH_SOURCE=shade` — a source without an edge for all types; `GSREF_SMOOTH_T=<T>`,
//! `GSREF_SMOOTH_PER=<N>` and `GSREF_SMOOTH_SPOT=<N>` — the threshold, the tolerance and the
//! largest blob in the tolerance instead of decisions (B), (A) and (1). `GSREF_SMOOTH_JOBS` —
//! parallel tasks (gs and comparison), 1 by default.
mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use common::*;
use gsref::inputs::{Resolved, Row, Store};
use gsref::run::{Outcome, Plan, execute};
use gsref::side::{Refusal, Side};
use gsref::{Cache, Device, Input, Options, Recipe, Rendered, Samples, Smooth, Source, reference};

struct Pair {
    base: Input,
    source: Source,
    marker: Vec<u8>,
}

struct Base<'a> {
    cache: &'a Cache,
    pairs: BTreeMap<[u8; 32], Pair>,
}

impl Side for Base<'_> {
    fn name(&self) -> String {
        "base".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        self.render_smooth(input, page, recipe).map(|(r, _)| r)
    }

    fn render_smooth(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>), Refusal> {
        let pair = self.pairs.get(&input.sha256).expect("pair");
        let (rendered, _) = reference(self.cache, &pair.base, page, recipe).expect("reference");
        let marker = &rendered
            .plates
            .iter()
            .find(|p| p.name == pair.marker)
            .expect("coverage plate")
            .ink;
        let mut smooth = Smooth::new(rendered.width, rendered.height);
        let painted: Vec<bool> = match marker {
            Samples::U8(v) => v.iter().map(|&x| x > 0).collect(),
            Samples::U16(v) => v.iter().map(|&x| x > 0).collect(),
        };
        for (slot, painted) in smooth.sources.iter_mut().zip(painted) {
            if painted {
                *slot = Some(pair.source);
            }
        }
        Ok((rendered, Some(smooth)))
    }
}

/// The largest regions of the 'real' ones of a unit: `x0,y0..x1,y1/pixels/|Δ|` separated by `;`.
fn regions(unit: &gsref::UnitResult) -> String {
    let all: Vec<String> = unit
        .regions
        .iter()
        .map(|r| {
            let [x0, y0, x1, y1] = r.bbox;
            format!("{x0},{y0}..{x1},{y1}/{}/{}", r.area, r.max_delta)
        })
        .collect();
    all.join(";")
}

#[test]
#[ignore]
fn smooth_pairs() {
    if !gs_ready("smooth_pairs") {
        return;
    }
    let list = PathBuf::from(std::env::var_os("GSREF_SMOOTH_PAIRS").expect("GSREF_SMOOTH_PAIRS"));
    let out = PathBuf::from(std::env::var_os("GSREF_SMOOTH_OUT").expect("GSREF_SMOOTH_OUT"));
    let bits = std::env::var("GSREF_SMOOTH_BITS").unwrap_or_else(|_| "8".into());
    // A task is a gs process and a comparison; by default one (the load rule of 2026-11-29: gs —
    // one process at a time).
    let jobs = std::env::var("GSREF_SMOOTH_JOBS").map_or(1, |j| j.parse().unwrap());
    let temp = Temp::new("smooth-pairs");
    let store = Store::open(&temp.path("inputs")).unwrap();
    let cache = cache(&temp, Options::default());
    let resolve = |path: &str, label: &str| -> Input {
        let row = Row {
            line: 1,
            path: path.into(),
            label: Some(label.to_string()),
            pages: vec![1],
            tags: Vec::new(),
            sha256: None,
        };
        match store.resolve(&row).unwrap() {
            Resolved::Ready(input) => input,
            Resolved::Changed { .. } => unreachable!(),
        }
    };
    let mut by_dpi: BTreeMap<u32, Vec<Row>> = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    for (k, line) in fs::read_to_string(&list).unwrap().lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let [variant, base, label, kind, dpi, marker] = f[..] else {
            panic!("line {}: {line}", k + 1)
        };
        let input = resolve(variant, label);
        let base = resolve(base, &format!("{label}/base"));
        let source = match std::env::var("GSREF_SMOOTH_SOURCE").as_deref() {
            Ok("shade") => Source::Shade,
            _ if matches!(kind, "6" | "7") => Source::Patch,
            _ => Source::Shade,
        };
        pairs.insert(
            input.sha256,
            Pair {
                base,
                source,
                marker: marker.as_bytes().to_vec(),
            },
        );
        by_dpi.entry(dpi.parse().unwrap()).or_default().push(Row {
            line: k + 1,
            path: variant.into(),
            label: Some(label.to_string()),
            pages: vec![1],
            tags: Vec::new(),
            sha256: Some(input.sha256),
        });
    }
    let side = Base {
        cache: &cache,
        pairs,
    };
    let mut thresholds = gsref::Thresholds::default();
    if let Ok(t) = std::env::var("GSREF_SMOOTH_T") {
        thresholds.smooth_shade = gsref::Levels::of_eight(t.parse().unwrap());
    }
    if let Ok(per) = std::env::var("GSREF_SMOOTH_PER") {
        thresholds.smooth_shade_per = per.parse().unwrap();
    }
    if let Ok(spot) = std::env::var("GSREF_SMOOTH_SPOT") {
        thresholds.smooth_shade_spot = spot.parse().unwrap();
    }
    let mut text = String::from(
        "label\tdpi\tbits\tverdict\tunit\tmask\tsmooth\tabove\tover\tedge_shift\tmax_delta\tat_max\treal\tshift\tbiased_groups\tpage_bias\tedge_smooth\tedge_crack\tspots\tspot_max\tregions\n",
    );
    for (dpi, rows) in &by_dpi {
        for b in bits.split(',') {
            let device = if b == "16" {
                Device::Psdcmyk16
            } else {
                Device::Tiffsep
            };
            let recipes = [Recipe::new(device, *dpi)];
            let plan = Plan {
                cache: &cache,
                store: &store,
                rows,
                recipes: &recipes,
                side: Some(&side),
                thresholds: &thresholds,
                jobs,
                progress: None,
            };
            for page in execute(&plan).unwrap() {
                let d = &page.dpis[0];
                let verdict = d.verdict().map_or("—", |v| v.code());
                let Outcome::Compared(results) = &d.outcome else {
                    let _ = writeln!(text, "{}\t{dpi}\t{b}\t{verdict}", page.name);
                    continue;
                };
                for unit in results.units.iter().filter(|u| !u.smooth.is_empty()) {
                    for s in &unit.smooth {
                        let _ = writeln!(
                            text,
                            "{}\t{dpi}\t{b}\t{verdict}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                            page.name,
                            String::from_utf8_lossy(&unit.name),
                            s.mask,
                            s.smooth,
                            s.above,
                            u8::from(s.over),
                            s.edge_shift,
                            s.max_delta,
                            s.at_max,
                            unit.real,
                            unit.shift,
                            unit.biased_groups.len(),
                            u8::from(unit.page_bias),
                            s.edge_smooth,
                            s.edge_crack,
                            s.spots,
                            s.spot_max,
                            regions(unit),
                        );
                    }
                }
            }
        }
    }
    fs::write(&out, text).unwrap();
}
