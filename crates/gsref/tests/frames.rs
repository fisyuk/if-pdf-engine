//! Comparison with gs at 600 dpi and above: the frame `single` is chosen before gs, the 'lazy
//! arbiter', the budget and the watchdog of gs, the mark 'incomplete', per-line totals with a
//! continuation after an interruption.
mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Temp, cache, gs_ready, pdf};
use gsref::inputs::{Row, Store};
use gsref::progress::Progress;
use gsref::run::{FrameNote, Outcome, PageResult, Plan, execute};
use gsref::side::{Refusal, Side};
use gsref::{Cache, Device, Frame, Options, Recipe, Rendered, Samples, Thresholds, Verdict};

/// A side that is a copy of the reference of frame `frame` (optionally with +`plus` on Cyan; with
/// `grow` — the right edges of the fills are wider by 1 px); knows the raster size if `size`.
struct Copy<'a> {
    cache: &'a Cache,
    frame: Frame,
    plus: u8,
    grow: bool,
    size: Option<(u32, u32)>,
    renders: AtomicUsize,
}

impl<'a> Copy<'a> {
    fn new(cache: &'a Cache, frame: Frame, plus: u8, size: Option<(u32, u32)>) -> Self {
        Self {
            cache,
            frame,
            plus,
            grow: false,
            size,
            renders: AtomicUsize::new(0),
        }
    }
}

/// The right edge of every fill of a row is 1 px to the right (an edge shift of one sign).
fn grow_right(ink: &mut [u8], width: usize) {
    for row in ink.chunks_mut(width) {
        for x in (1..row.len()).rev() {
            if row[x] == 0 && row[x - 1] > 0 {
                row[x] = row[x - 1];
            }
        }
    }
}

impl Side for Copy<'_> {
    fn name(&self) -> String {
        "copy".into()
    }

    fn render(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<Rendered, Refusal> {
        self.renders.fetch_add(1, Ordering::Relaxed);
        let (mut rendered, _) =
            gsref::reference_full(self.cache, input, page, &recipe.with_frame(self.frame)).unwrap();
        if let Some(Samples::U8(cyan)) = rendered
            .plates
            .iter_mut()
            .find(|p| p.name == b"Cyan")
            .map(|p| &mut p.ink)
        {
            for v in cyan.iter_mut().filter(|v| **v > 0) {
                *v = v.saturating_add(self.plus);
            }
        }
        if self.grow {
            let width = rendered.width as usize;
            for plate in &mut rendered.plates {
                if let Samples::U8(ink) = &mut plate.ink {
                    grow_right(ink, width);
                }
            }
        }
        Ok(rendered)
    }

    fn page_pixels(&self, _: &gsref::Input, _: u32, _: &Recipe) -> Option<(u32, u32)> {
        self.size
    }
}

/// A side without gs: an empty raster.
struct Blank;

impl Side for Blank {
    fn name(&self) -> String {
        "blank".into()
    }

    fn render(&self, _: &gsref::Input, _: u32, _: &Recipe) -> Result<Rendered, Refusal> {
        Ok(Rendered {
            width: 1,
            height: 1,
            bits: gsref::Bits::Eight,
            plates: Vec::new(),
            rgb: None,
            composite: None,
        })
    }
}

struct Setup {
    temp: Temp,
    store: Store,
    rows: Vec<Row>,
    recipes: Vec<Recipe>,
    thresholds: Thresholds,
}

/// A 30 × 30 pt page with a Cyan square at 600 dpi (250 × 250 px).
fn setup(name: &str) -> Setup {
    let temp = Temp::new(name);
    let source = temp.path("src/page.pdf");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, pdf(&["0.5 0 0 0 k 5 5 10 10 re f\n"], 30, 30, &[])).unwrap();
    let store = Store::open(&temp.path("inputs")).unwrap();
    let rows = vec![Row {
        line: 1,
        path: source,
        label: Some("page".into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    }];
    Setup {
        temp,
        store,
        rows,
        recipes: vec![Recipe::new(Device::Tiffsep, 600)],
        thresholds: Thresholds::default(),
    }
}

fn run(s: &Setup, cache: &Cache, side: &dyn Side, progress: Option<&Progress>) -> Vec<PageResult> {
    let plan = Plan {
        cache,
        store: &s.store,
        rows: &s.rows,
        recipes: &s.recipes,
        side: Some(side),
        thresholds: &s.thresholds,
        jobs: 1,
        progress,
    };
    execute(&plan).unwrap()
}

/// At 600 dpi the reference is `single` (the key with `frame=single`); the side equals it —
/// 'match', the bands were not started. A difference with 'real' regions — the arbiter starts the
/// bands: for a small page the bands are one pass, the single-pass one is intact, the result is
/// 'divergence' against it.
#[test]
fn single_by_dpi_and_arbiter() {
    if !gs_ready("single_by_dpi_and_arbiter") {
        return;
    }
    let s = setup("single");
    let cache = cache(&s.temp, Options::default());
    let single = s.recipes[0].with_frame(Frame::Single);
    let same = Copy::new(&cache, Frame::Single, 0, None);
    let pages = run(&s, &cache, &same, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.key, single.key());
    assert_eq!(d.verdict(), Some(Verdict::Match));
    let note = d.frame.unwrap();
    assert_eq!((note.reference, note.arbiter), (Frame::Single, None));
    assert_eq!(cache.stats().gs_runs, 1);

    let plus = Copy::new(&cache, Frame::Single, 40, None);
    let pages = run(&s, &cache, &plus, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.verdict(), Some(Verdict::Divergence));
    let note = d.frame.unwrap();
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Intact));
    assert_eq!(note.reference, Frame::Single);
    assert!(!note.single_incomplete);
    // The bands are the second gs run.
    assert_eq!(cache.stats().gs_runs, 2);
    let json = gsref::report::json(&meta(&s.recipes, &s.thresholds), &pages);
    assert!(json.contains("\"arbiter\": \"intact\""), "{json}");
    assert!(!json.contains("gs_single_incomplete"));
}

fn meta<'a>(recipes: &'a [Recipe], thresholds: &'a Thresholds) -> gsref::report::Meta<'a> {
    gsref::report::Meta {
        command: "run",
        side: Some("copy".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes,
        thresholds,
        settings: serde_json::Map::new(),
    }
}

/// The estimate of the peak of single-pass gs above the budget — the reference by bands without
/// running `single`; the side equals the bands — 'checked against gs bands', not 'match'. The mark
/// 'incomplete' in the cache — also bands, counted by `gs.single_incomplete`.
#[test]
fn bands_over_budget_and_incomplete_mark() {
    if !gs_ready("bands_over_budget_and_incomplete_mark") {
        return;
    }
    let s = setup("bands");
    let cache = cache(&s.temp, Options::default());
    // The side size is 10⁵ × 10⁵ px: the estimate of 43 B/px — 4.3·10¹¹ B, more than 32 GB.
    let side = Copy::new(&cache, Frame::Bands, 0, Some((100_000, 100_000)));
    let pages = run(&s, &cache, &side, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.verdict(), Some(Verdict::Bands));
    let note = d.frame.unwrap();
    assert!(note.over_budget);
    assert_eq!(note.reference, Frame::Bands);
    // One gs run — the bands (the side took them first), the single-pass one was not started.
    assert_eq!(cache.stats().gs_runs, 1);

    let single = s.recipes[0].with_frame(Frame::Single);
    let input = s.store.resolve(&s.rows[0]).unwrap();
    let gsref::inputs::Resolved::Ready(input) = input else {
        panic!("input")
    };
    gsref::reference(&cache, &input, 1, &single).unwrap();
    cache.mark_incomplete(&input, 1, &single).unwrap();
    let pages = run(&s, &cache, &Copy::new(&cache, Frame::Bands, 0, None), None);
    let d = &pages[0].dpis[0];
    let note = d.frame.unwrap();
    assert!(note.single_incomplete && !note.over_budget);
    assert_eq!(note.reference, Frame::Bands);
    // The mark is the saved decision of the arbiter; the key is that of the bands.
    //
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Incomplete));
    assert_eq!(d.key, s.recipes[0].with_frame(Frame::Bands).key());
    assert_eq!(d.verdict(), Some(Verdict::Bands));
    let json = gsref::report::json(&meta(&s.recipes, &s.thresholds), &pages);
    assert!(json.contains("\"gs_single_incomplete\": 1"), "{json}");
}

/// The stand path with the bands reference holds the sign test — a side 'bands + right edges 1 px
/// wider' (a shift of one sign) gives 'divergence', not 'checked against gs bands'; the same side
/// without the shift gives 'checked'.
#[test]
fn bands_reference_keeps_sign_test() {
    if !gs_ready("bands_reference_keeps_sign_test") {
        return;
    }
    let s = setup("sign");
    let cache = cache(&s.temp, Options::default());
    let mut grown = Copy::new(&cache, Frame::Bands, 0, Some((100_000, 100_000)));
    grown.grow = true;
    let pages = run(&s, &cache, &grown, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.frame.unwrap().reference, Frame::Bands);
    let Outcome::Compared(compared) = &d.outcome else {
        panic!("{:?}", d.outcome)
    };
    let unit = compared.units.iter().find(|u| u.diff > 0).unwrap();
    assert_eq!((unit.real, unit.shift), (0, unit.diff));
    assert_eq!(d.verdict(), Some(Verdict::Divergence));
    let same = Copy::new(&cache, Frame::Bands, 0, Some((100_000, 100_000)));
    let pages = run(&s, &cache, &same, None);
    assert_eq!(pages[0].dpis[0].verdict(), Some(Verdict::Bands));
}

/// Watchdog: gs above the budget is killed; the single-pass one — the mark `gs.memory` with the
/// budget and a switch to the bands, the bands are killed too — the result is `gs.memory`, there is
/// no record of them. A run with a larger budget builds the single-pass one anew.
///
#[test]
fn watchdog_kills_gs_over_budget() {
    if !gs_ready("watchdog_kills_gs_over_budget") {
        return;
    }
    let s = setup("watch");
    let cache = cache(
        &s.temp,
        Options {
            gs_memory: 1,
            ..Options::default()
        },
    );
    let pages = run(&s, &cache, &Blank, None);
    let d = &pages[0].dpis[0];
    assert_eq!(d.outcome, Outcome::NoReference("gs.memory"));
    let input = match s.store.resolve(&s.rows[0]).unwrap() {
        gsref::inputs::Resolved::Ready(input) => input,
        _ => panic!("input"),
    };
    let single = s.recipes[0].with_frame(Frame::Single);
    let index = cache.entry_dir(&input, 1, &single).join("index.txt");
    let text = std::fs::read_to_string(&index).unwrap();
    assert!(text.contains("result=gs.memory\n"), "{text}");
    assert!(text.contains("incomplete=1\nbudget=1\n"), "{text}");
    let bands = s.recipes[0].with_frame(Frame::Bands);
    assert!(!cache.entry_dir(&input, 1, &bands).exists());
    assert_eq!(std::fs::read_dir(cache.pid_dir()).unwrap().count(), 0);
    // The same budget — the mark: the single-pass one is not started, the bands are started again.
    let runs = cache.stats().gs_runs;
    let pages = run(&s, &cache, &Blank, None);
    assert_eq!(pages[0].dpis[0].outcome, Outcome::NoReference("gs.memory"));
    assert_eq!(cache.stats().gs_runs, runs + 1);
    drop(cache);
    let cache = common::cache(&s.temp, Options::default());
    let pages = run(&s, &cache, &Blank, None);
    let note = pages[0].dpis[0].frame.unwrap();
    assert_ne!(note.arbiter, Some(gsref::arbiter::Decision::Memory));
    let text = std::fs::read_to_string(&index).unwrap();
    assert!(text.contains("result=ok\n"), "{text}");
}

/// Per-line totals: a run writes a line per task; a continuation takes it and does not draw the
/// side again; the result is the same. A foreign header is an error.
#[test]
fn progress_resumes() {
    if !gs_ready("progress_resumes") {
        return;
    }
    let s = setup("progress");
    let cache = cache(&s.temp, Options::default());
    let dir = s.temp.path("report");
    std::fs::create_dir_all(&dir).unwrap();
    let header = serde_json::json!({"format": "x", "recipes": [s.recipes[0].canonical()]});
    let plus = Copy::new(&cache, Frame::Single, 40, None);
    let progress = Progress::open(&dir, &header, false).unwrap();
    let first = run(&s, &cache, &plus, Some(&progress));
    assert_eq!(plus.renders.load(Ordering::Relaxed), 1);
    drop(progress);

    let again = Copy::new(&cache, Frame::Single, 40, None);
    let progress = Progress::open(&dir, &header, true).unwrap();
    assert_eq!(progress.len(), 1);
    let second = run(&s, &cache, &again, Some(&progress));
    assert_eq!(again.renders.load(Ordering::Relaxed), 0);
    assert_eq!(first, second);
    let other = serde_json::json!({"format": "y"});
    assert!(Progress::open(&dir, &other, true).is_err());
    let _ = FrameNote::verdict;
}

/// The high-resolution cache (R8 (z)): the records of the `single` frame are in their own root, PSD
/// — raw; beyond the limit the oldest by access mark is evicted; `--no-cache` writes no records.
#[test]
fn hi_cache_root() {
    if !gs_ready("hi_cache_root") {
        return;
    }
    let s = setup("hi");
    let input = match s.store.resolve(&s.rows[0]).unwrap() {
        gsref::inputs::Resolved::Ready(input) => input,
        _ => panic!("input"),
    };
    let hi = s.temp.path("hi");
    let options = |max: u64, no_cache: bool| Options {
        hi_root: Some(hi.clone()),
        cache_max: max,
        no_cache,
        ..Options::default()
    };
    let big = cache(&s.temp, options(u64::MAX, false));
    let at = |dpi: u32, device: Device| Recipe::new(device, dpi).with_frame(Frame::Single);
    // PSD is earlier (an older mark), then TIFF.
    gsref::reference(&big, &input, 1, &at(600, Device::Psdcmyk16)).unwrap();
    let psd = big.entry_dir(&input, 1, &at(600, Device::Psdcmyk16));
    assert!(psd.join("p1.psd").is_file());
    assert!(!psd.join("p1.psd.gz").exists());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    gsref::reference(&big, &input, 1, &at(600, Device::Tiffsep)).unwrap();
    let first = big.entry_dir(&input, 1, &at(600, Device::Tiffsep));
    let hi = std::fs::canonicalize(&hi).unwrap();
    assert!(first.starts_with(&hi), "{}", first.display());
    // The earlier recipe is in the common root.
    assert!(
        !big.entry_dir(&input, 1, &Recipe::new(Device::Tiffsep, 600))
            .starts_with(&hi)
    );
    let size = |dir: &std::path::Path| -> u64 {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().metadata().unwrap().len())
            .sum()
    };
    // The limit is less than two records: the new TIFF (smaller than PSD) evicts the oldest — PSD.
    let limit = size(&first) + size(&psd) - 1;
    drop(big);
    let small = cache(&s.temp, options(limit, false));
    gsref::reference(&small, &input, 1, &at(601, Device::Tiffsep)).unwrap();
    let third = small.entry_dir(&input, 1, &at(601, Device::Tiffsep));
    assert!(third.is_dir() && first.is_dir());
    assert!(!psd.exists());
    drop(small);
    let none = cache(&s.temp, options(u64::MAX, true));
    gsref::reference(&none, &input, 1, &at(602, Device::Tiffsep)).unwrap();
    assert!(
        !none
            .entry_dir(&input, 1, &at(602, Device::Tiffsep))
            .exists()
    );
}
