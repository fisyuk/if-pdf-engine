//! The stand by bands: a streaming copy side gives the results of the whole path
//! (`--whole`) on the flows of `tests/frames.rs` (C16), and the budget and the spool stop
//! a page with their codes (C17).
mod common;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use common::{Temp, cache, gs_ready, pdf};
use gsref::inputs::{Resolved, Row, Store};
use gsref::run::{Outcome, PageResult, Plan, Stream, Times, execute_with};
use gsref::side::{ByStandard, Mode, Refusal, Side, Sink, Stopped, StreamEnd, push_whole};
use gsref::{
    Cache, Device, Frame, Media, Options, Recipe, Rendered, Samples, Smooth, Thresholds, Verdict,
};

/// A copy of the cached reference of frame `frame`, with the changes of `tests/frames.rs`,
/// a mask over a rectangle, and a stream of random passes.
struct Copy<'a> {
    cache: &'a Cache,
    frame: Frame,
    /// Added to the ink of Cyan.
    plus: u8,
    /// Right edges of fills 1 px wider.
    grow: bool,
    /// Every sample ±1.
    jitter: bool,
    size: Option<(u32, u32)>,
    /// The "by standard" count; the gs mode renders without `plus`.
    by_standard: u64,
    media: Option<Media>,
    /// `psdcmyk16` free slots: two unnamed copies of a shared buffer with ink (`true`) or
    /// blank; the whole path adds them only with ink.
    free: Option<bool>,
    /// Streams in standard and gs mode.
    streams: AtomicUsize,
    /// Rows pushed by the streams.
    pushed: AtomicU64,
    seed: AtomicU64,
}

impl<'a> Copy<'a> {
    fn new(cache: &'a Cache, frame: Frame) -> Self {
        Self {
            cache,
            frame,
            plus: 0,
            grow: false,
            jitter: false,
            size: None,
            by_standard: 0,
            media: None,
            free: None,
            streams: AtomicUsize::new(0),
            pushed: AtomicU64::new(0),
            seed: AtomicU64::new(7),
        }
    }

    fn make(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
        plus: u8,
        stream: bool,
    ) -> Rendered {
        let (mut r, _) =
            gsref::reference_full(self.cache, input, page, &recipe.with_frame(self.frame)).unwrap();
        let width = r.width as usize;
        for plate in &mut r.plates {
            if let Samples::U8(ink) = &mut plate.ink {
                if plate.name == b"Cyan" {
                    for v in ink.iter_mut().filter(|v| **v > 0) {
                        *v = v.saturating_add(plus);
                    }
                }
                if self.grow {
                    for row in ink.chunks_mut(width) {
                        for x in (1..row.len()).rev() {
                            if row[x] == 0 && row[x - 1] > 0 {
                                row[x] = row[x - 1];
                            }
                        }
                    }
                }
            }
            if self.jitter {
                match &mut plate.ink {
                    Samples::U8(ink) => ink
                        .iter_mut()
                        .for_each(|v| *v = if *v < 255 { *v + 1 } else { 254 }),
                    Samples::U16(ink) => ink
                        .iter_mut()
                        .for_each(|v| *v = if *v < 65535 { *v + 1 } else { 65534 }),
                }
            }
        }
        if let Some(ink) = self.free
            && (ink || stream)
        {
            let shared = match (ink, r.plates.first()) {
                (true, Some(first)) => first.ink.clone(),
                _ => Samples::blank(r.bits, (r.width * r.height) as usize),
            };
            for _ in 0..2 {
                r.plates.push(gsref::Plane {
                    name: Vec::new(),
                    ink: shared.clone(),
                });
            }
        }
        r
    }

    /// The mask: `Shade` over a rectangle.
    fn smooth(&self, r: &Rendered) -> Option<Smooth> {
        let mut smooth = Smooth::new(r.width, r.height);
        for y in 30..90.min(r.height) {
            for x in 20..60.min(r.width) {
                smooth.sources[(y * r.width + x) as usize] = Some(gsref::Source::Shade);
            }
        }
        Some(smooth)
    }

    fn gate(&self) -> ByStandard {
        ByStandard {
            count: self.by_standard,
            kinds: if self.by_standard > 0 {
                vec!["stroke".into()]
            } else {
                Vec::new()
            },
            ..ByStandard::default()
        }
    }
}

/// Collects the rows count of a stream on the way to the stand's sink.
struct Counting<'s> {
    inner: &'s mut dyn Sink,
    rows: u64,
}

impl Sink for Counting<'_> {
    fn head(&mut self, head: gsref::Head) -> Result<(), gsref::side::Stop> {
        self.inner.head(head)
    }

    fn rows(&mut self, y0: u32, rows: &gsref::Rows<'_>) -> Result<(), gsref::side::Stop> {
        self.inner.rows(y0, rows)?;
        self.rows += u64::from(rows.rows);
        Ok(())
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
        Ok(self.make(input, page, recipe, self.plus, false))
    }

    fn render_standard(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>, ByStandard), Refusal> {
        let r = self.make(input, page, recipe, self.plus, false);
        let smooth = self.smooth(&r);
        Ok((r, smooth, self.gate()))
    }

    fn render_gs_mode(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
    ) -> Option<Result<(Rendered, Option<Smooth>), Refusal>> {
        (self.by_standard > 0).then(|| {
            let r = self.make(input, page, recipe, 0, false);
            let smooth = self.smooth(&r);
            Ok((r, smooth))
        })
    }

    fn gs_media(&self, _: &gsref::Input, _: u32, _: &Recipe) -> Option<Media> {
        self.media
    }

    fn page_pixels(&self, _: &gsref::Input, _: u32, _: &Recipe) -> Option<(u32, u32)> {
        self.size
    }

    fn streams(&self, _: &Recipe) -> bool {
        true
    }

    fn render_stream(
        &self,
        input: &gsref::Input,
        page: u32,
        recipe: &Recipe,
        mode: Mode,
        _repeat: bool,
        sink: &mut dyn Sink,
    ) -> Option<Result<StreamEnd, Stopped>> {
        let plus = match mode {
            Mode::Standard => self.plus,
            Mode::Gs if self.by_standard > 0 => 0,
            Mode::Gs => return None,
        };
        self.streams.fetch_add(1, Ordering::Relaxed);
        let r = self.make(input, page, recipe, plus, true);
        let smooth = self.smooth(&r);
        let mut seed = self.seed.fetch_add(1, Ordering::Relaxed);
        let mut passes = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            1 + ((seed >> 33) % 97) as u32
        };
        let mut counting = Counting {
            inner: sink,
            rows: 0,
        };
        let pushed = push_whole(&r, smooth.as_ref(), &mut passes, &mut counting);
        self.pushed.fetch_add(counting.rows, Ordering::Relaxed);
        if pushed.is_err() {
            return Some(Err(Stopped::Sink));
        }
        Some(Ok(StreamEnd {
            by_standard: match mode {
                Mode::Standard => self.gate(),
                Mode::Gs => ByStandard::default(),
            },
            shared_ink: self.free == Some(true),
        }))
    }
}

struct Setup {
    temp: Temp,
    store: Store,
    rows: Vec<Row>,
    recipes: Vec<Recipe>,
    thresholds: Thresholds,
}

/// A 30 × 30 pt page with a Cyan square at 600 dpi (250 × 250 px), as `tests/frames.rs`.
fn setup(name: &str, device: Device) -> Setup {
    setup_page(name, device, "0.5 0 0 0 k 5 5 10 10 re f\n", &[])
}

fn setup_page(name: &str, device: Device, content: &str, spots: &[&[u8]]) -> Setup {
    let temp = Temp::new(name);
    let source = temp.path("src/page.pdf");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, pdf(&[content], 30, 30, spots)).unwrap();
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
        recipes: vec![Recipe::new(device, 600)],
        thresholds: Thresholds::default(),
    }
}

fn input(s: &Setup) -> gsref::Input {
    match s.store.resolve(&s.rows[0]).unwrap() {
        Resolved::Ready(input) => input,
        _ => panic!("input"),
    }
}

fn run(
    s: &Setup,
    cache: &Cache,
    side: Option<&dyn Side>,
    stream: Stream,
) -> Result<Vec<PageResult>, gsref::Error> {
    let plan = Plan {
        cache,
        store: &s.store,
        rows: &s.rows,
        recipes: &s.recipes,
        side,
        thresholds: &s.thresholds,
        jobs: 1,
        progress: None,
    };
    execute_with(&plan, &stream)
}

fn whole() -> Stream {
    Stream {
        whole: true,
        ..Stream::default()
    }
}

fn untimed(pages: &[PageResult]) -> Vec<PageResult> {
    let mut pages = pages.to_vec();
    for d in pages.iter_mut().flat_map(|p| &mut p.dpis) {
        d.times = Times::default();
    }
    pages
}

fn json(s: &Setup, pages: &[PageResult]) -> String {
    let meta = gsref::report::Meta {
        command: "run",
        side: Some("copy".into()),
        manifest: [0; 32],
        warnings: Vec::new(),
        recipes: &s.recipes,
        thresholds: &s.thresholds,
        settings: serde_json::Map::new(),
    };
    gsref::report::json(&meta, &untimed(pages))
}

/// The whole path, then the stream: equal results and `report.json` without times and
/// RSS; the stream's side renders are `streams`. Returns the stream's page.
fn both(s: &Setup, cache: &Cache, side: &Copy<'_>, streams: usize) -> PageResult {
    let whole = run(s, cache, Some(side), whole()).unwrap();
    assert_eq!(side.streams.load(Ordering::Relaxed), 0, "--whole streamed");
    let stream = run(s, cache, Some(side), Stream::default()).unwrap();
    assert_eq!(untimed(&whole), untimed(&stream));
    assert_eq!(json(s, &whole), json(s, &stream));
    assert_eq!(
        side.streams.load(Ordering::Relaxed),
        streams,
        "{:?}",
        stream[0].dpis[0]
    );
    stream.into_iter().next().unwrap()
}

/// Single by dpi and the arbiter, the gs mode and a twin by media.
#[test]
fn stream_single_arbiter_gs_mode_twin() {
    if !gs_ready("stream_single_arbiter_gs_mode_twin") {
        return;
    }
    let s = setup("stream-single", Device::Tiffsep);
    let cache = cache(&s.temp, Options::default());
    let same = Copy::new(&cache, Frame::Single);
    let page = both(&s, &cache, &same, 1);
    assert_eq!(page.verdict(), Some(Verdict::Match));

    // Suspicious: bands, check by bands, the single pass intact — one stream.
    let mut plus = Copy::new(&cache, Frame::Single);
    plus.plus = 40;
    let page = both(&s, &cache, &plus, 1);
    let d = &page.dpis[0];
    assert_eq!(d.verdict(), Some(Verdict::Divergence));
    assert_eq!(
        d.frame.unwrap().arbiter,
        Some(gsref::arbiter::Decision::Intact)
    );
    assert!(!d.windows.is_empty());

    // The gs mode: a second stream in gs mode, equal to the reference.
    let mut gs = Copy::new(&cache, Frame::Single);
    (gs.plus, gs.by_standard) = (40, 3);
    let page = both(&s, &cache, &gs, 2);
    assert_eq!(page.dpis[0].gs_mode, Some(Verdict::Match));
    assert_eq!(page.verdict(), Some(Verdict::Standard));

    // A twin by media: its own reference and its own stream.
    let mut twin = Copy::new(&cache, Frame::Single);
    (twin.plus, twin.media) = (40, Media::points(40.0, 40.0));
    let page = both(&s, &cache, &twin, 2);
    assert!(page.dpis[0].twin.is_some() || page.dpis[0].twin_refusal.is_some());
}

/// Bands missing after a suspicious single pass: the result by the single pass, `NoBands`.
#[test]
fn stream_no_bands() {
    if !gs_ready("stream_no_bands") {
        return;
    }
    let s = setup("stream-nobands", Device::Tiffsep);
    let cache = cache(&s.temp, Options::default());
    let input = input(&s);
    let bands = s.recipes[0].with_frame(Frame::Bands);
    cache
        .mark_failed(&input, 1, &bands, "gs.exit", false)
        .unwrap();
    let mut plus = Copy::new(&cache, Frame::Single);
    plus.plus = 40;
    let page = both(&s, &cache, &plus, 1);
    let note = page.dpis[0].frame.unwrap();
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::NoBands));
    assert_eq!(page.verdict(), Some(Verdict::Divergence));
}

/// Bands over the gs budget, the sign test, and the mark "incomplete" (the mix source).
#[test]
fn stream_bands_sign_and_incomplete_mark() {
    if !gs_ready("stream_bands_sign_and_incomplete_mark") {
        return;
    }
    let s = setup("stream-bands", Device::Tiffsep);
    let cache = cache(&s.temp, Options::default());
    let mut over = Copy::new(&cache, Frame::Bands);
    over.size = Some((100_000, 100_000));
    let page = both(&s, &cache, &over, 1);
    assert!(page.dpis[0].frame.unwrap().over_budget);
    assert_eq!(page.verdict(), Some(Verdict::Bands));

    let mut grown = Copy::new(&cache, Frame::Bands);
    (grown.size, grown.grow) = (Some((100_000, 100_000)), true);
    let page = both(&s, &cache, &grown, 1);
    let Outcome::Compared(compared) = &page.dpis[0].outcome else {
        panic!("{:?}", page.dpis[0].outcome)
    };
    let unit = compared.units.iter().find(|u| u.diff > 0).unwrap();
    assert_eq!((unit.real, unit.shift), (0, unit.diff));
    assert_eq!(page.verdict(), Some(Verdict::Divergence));

    let input = input(&s);
    let single = s.recipes[0].with_frame(Frame::Single);
    gsref::reference(&cache, &input, 1, &single).unwrap();
    cache.mark_incomplete(&input, 1, &single).unwrap();
    let marked = Copy::new(&cache, Frame::Bands);
    let page = both(&s, &cache, &marked, 1);
    let note = page.dpis[0].frame.unwrap();
    assert!(note.single_incomplete);
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Incomplete));
    assert_eq!(page.verdict(), Some(Verdict::Bands));
}

/// `ref` without a side: hashes by one pass over the rows equal those of the whole page.
#[test]
fn stream_ref_without_side() {
    if !gs_ready("stream_ref_without_side") {
        return;
    }
    let s = setup("stream-ref", Device::Tiffsep);
    let cache = cache(&s.temp, Options::default());
    let whole = run(&s, &cache, None, whole()).unwrap();
    let stream = run(&s, &cache, None, Stream::default()).unwrap();
    assert!(matches!(stream[0].dpis[0].outcome, Outcome::Built { .. }));
    assert_eq!(untimed(&whole), untimed(&stream));
}

/// `psdcmyk16` free slots: blank — the stream is repeated without them; inked — one stream.
#[test]
fn stream_psdcmyk16_free_slots() {
    if !gs_ready("stream_psdcmyk16_free_slots") {
        return;
    }
    let s = setup("stream-psd", Device::Psdcmyk16);
    let cache = cache(&s.temp, Options::default());
    let mut blank = Copy::new(&cache, Frame::Single);
    blank.free = Some(false);
    let page = both(&s, &cache, &blank, 2);
    assert_eq!(page.verdict(), Some(Verdict::Match));
    let mut inked = Copy::new(&cache, Frame::Single);
    inked.free = Some(true);
    let page = both(&s, &cache, &inked, 1);
    assert_ne!(page.verdict(), Some(Verdict::Match));
}

/// A cached entry with damaged strip data (its index hashes updated): the error `cache`
/// from the reference source while the side streams (E4 item 2).
#[test]
fn stream_damaged_entry_is_cache_error() {
    if !gs_ready("stream_damaged_entry_is_cache_error") {
        return;
    }
    let s = setup("stream-damaged", Device::Tiffsep);
    let cache = cache(&s.temp, Options::default());
    let side = Copy::new(&cache, Frame::Single);
    run(&s, &cache, Some(&side), Stream::default()).unwrap();
    let single = s.recipes[0].with_frame(Frame::Single);
    let dir = cache.entry_dir(&input(&s), 1, &single);
    let plate = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "tif"))
        .max_by_key(|p| std::fs::metadata(p).unwrap().len())
        .unwrap();
    let mut bytes = std::fs::read(&plate).unwrap();
    let before = gsref::hex(&gsref::sha256(&bytes));
    // Strip data sits between the header and the directory: overwrite its middle.
    let n = bytes.len();
    for v in &mut bytes[n / 4..n / 2] {
        *v = 0xff;
    }
    // The index gets the new file hash: the entry opens, its rows do not read.
    let index = dir.join("index.txt");
    let text = std::fs::read_to_string(&index).unwrap();
    assert!(text.contains(&before));
    let after = gsref::hex(&gsref::sha256(&bytes));
    std::fs::write(&index, text.replace(&before, &after)).unwrap();
    std::fs::write(&plate, bytes).unwrap();
    // The side copies the bands: its own reading of the damaged entry would panic.
    let side = Copy::new(&cache, Frame::Bands);
    let error = run(&s, &cache, Some(&side), Stream::default()).unwrap_err();
    assert_eq!(error.code, "cache", "{error:?}");
}

/// The single-pass entry of the page replaced by that of another page of the same size: the
/// arbiter sees a single pass unlike the bands.
fn substitute(s: &Setup, cache: &Cache, name: &str, content: &str) {
    let other = common::input(&s.temp, name, &pdf(&[content], 30, 30, &[]));
    let single = s.recipes[0].with_frame(Frame::Single);
    gsref::reference(cache, &other, 1, &single).unwrap();
    let from = cache.entry_dir(&other, 1, &single);
    let to = cache.entry_dir(&input(s), 1, &single);
    let _ = std::fs::remove_dir_all(&to);
    std::fs::create_dir_all(&to).unwrap();
    for entry in std::fs::read_dir(&from).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, to.join(path.file_name().unwrap())).unwrap();
    }
}

/// The arbiter by bands: `Unexplained` (the side against the bands as well, a second
/// stream) and `Incomplete` after a suspicious first stream (a second stream against the mix
/// source; its result replaces the first).
#[test]
fn stream_unexplained_and_incomplete() {
    if !gs_ready("stream_unexplained_and_incomplete") {
        return;
    }
    let s = setup("stream-arbiter", Device::Tiffsep);
    let cache = cache(&s.temp, Options::default());
    gsref::reference(
        &cache,
        &input(&s),
        1,
        &s.recipes[0].with_frame(Frame::Bands),
    )
    .unwrap();
    // Another tint of the square: a difference outside shifts without a sign of loss.
    substitute(&s, &cache, "tint", "0.6 0 0 0 k 5 5 10 10 re f\n");
    let mut plus = Copy::new(&cache, Frame::Single);
    plus.plus = 40;
    let page = both(&s, &cache, &plus, 2);
    let note = page.dpis[0].frame.unwrap();
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Unexplained));
    assert!(note.side_bands.is_some());
    assert_eq!(page.verdict(), Some(Verdict::Review));

    // A spot plate of the bands missing in the single pass.
    let spot = format!(
        "0.5 0 0 0 k 5 5 10 10 re f\n{}",
        common::spot_rect(0, 1.0, 15, 15, 5, 5)
    );
    let s = setup_page("stream-incomplete", Device::Tiffsep, &spot, &[b"Gold"]);
    let cache = common::cache(&s.temp, Options::default());
    gsref::reference(
        &cache,
        &input(&s),
        1,
        &s.recipes[0].with_frame(Frame::Bands),
    )
    .unwrap();
    substitute(&s, &cache, "nospot", "0.5 0 0 0 k 5 5 10 10 re f\n");
    let mut plus = Copy::new(&cache, Frame::Single);
    plus.plus = 40;
    // The stream first: the whole path would leave the mark "incomplete", and the stream
    // would take the mix source at once.
    let stream = run(&s, &cache, Some(&plus), Stream::default()).unwrap();
    assert_eq!(plus.streams.load(Ordering::Relaxed), 2);
    let whole = run(&s, &cache, Some(&plus), whole()).unwrap();
    assert_eq!(untimed(&whole), untimed(&stream));
    assert_eq!(json(&s, &whole), json(&s, &stream));
    let page = &stream[0];
    let note = page.dpis[0].frame.unwrap();
    assert_eq!(note.arbiter, Some(gsref::arbiter::Decision::Incomplete));
    assert_eq!(note.reference, Frame::Bands);
    assert!(note.single_incomplete && note.plates_single > 0, "{note:?}");
}

/// `--side-memory` of the budget tests: above the test's RSS, so `held` of E6 is this.
const SIDE_MEMORY: u64 = 4 << 30;

fn budget(stand_memory: u64) -> Options {
    Options {
        stand_memory,
        ..Options::default()
    }
}

fn limited() -> Stream {
    Stream {
        side_memory: SIDE_MEMORY,
        ..Stream::default()
    }
}

/// What the copy side streams: the plates of the reference, its composite and the mask.
fn head_of(r: &Rendered) -> gsref::Head {
    gsref::Head {
        width: r.width,
        height: r.height,
        bits: r.bits,
        names: r.plates.iter().map(|p| p.name.clone()).collect(),
        composite: r.composite.is_some(),
        mask: true,
    }
}

/// Reader bytes of E6: `PageRows::bound()` + n × `row_bytes()`.
fn readers(rows: &gsref::PageRows) -> u64 {
    rows.bound() + u64::from(gsref::run::BAND) * rows.row_bytes()
}

/// No spool folder of this process is left in the cache's `tmp`.
fn no_spool(cache: &Cache) {
    let own = format!("{}-", std::process::id());
    let tmp = cache.root().join("tmp");
    let left: Vec<_> = std::fs::read_dir(&tmp)
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(
        left.iter().all(|n| !n.to_string_lossy().starts_with(&own)),
        "{left:?}"
    );
}

/// C17, the budget of E6 built from `bound`, `PageRows::bound()`, `row_bytes()` and
/// `check_bound`: one byte below the sum — `stand.limit` with no rows after the first sink
/// call; at the sum — compared. The second stream against the mix source has two readers
/// and the check by bands.
#[test]
fn stream_budget() {
    if !gs_ready("stream_budget") {
        return;
    }
    let s = setup("stream-budget", Device::Tiffsep);
    let single = s.recipes[0].with_frame(Frame::Single);
    let t = Thresholds::default();
    let sum = {
        let cache = cache(&s.temp, Options::default());
        let (r, _) = gsref::reference_full(&cache, &input(&s), 1, &single).unwrap();
        let fetched = gsref::fetch_rows(&cache, &input(&s), 1, &single, true, u64::MAX).unwrap();
        let rows = fetched.rows;
        SIDE_MEMORY + gsref::bound(&head_of(&r), &gsref::Head::of(&rows), 64, &t) + readers(&rows)
    };
    let cache = common::cache(&s.temp, budget(sum - 1));
    let side = Copy::new(&cache, Frame::Single);
    let pages = run(&s, &cache, Some(&side), limited()).unwrap();
    assert_eq!(
        pages[0].dpis[0].outcome,
        Outcome::NoReference("stand.limit")
    );
    assert_eq!(side.streams.load(Ordering::Relaxed), 1);
    assert_eq!(side.pushed.load(Ordering::Relaxed), 0);
    no_spool(&cache);
    drop(cache);
    let cache = common::cache(&s.temp, budget(sum));
    let side = Copy::new(&cache, Frame::Single);
    let pages = run(&s, &cache, Some(&side), limited()).unwrap();
    assert_eq!(pages[0].verdict(), Some(Verdict::Match));
    no_spool(&cache);

    // The mix source: the single pass without the spot plate of the bands.
    let spot = format!(
        "0.5 0 0 0 k 5 5 10 10 re f\n{}",
        common::spot_rect(0, 1.0, 15, 15, 5, 5)
    );
    let s = setup_page("stream-budget-mix", Device::Tiffsep, &spot, &[b"Gold"]);
    let bands = s.recipes[0].with_frame(Frame::Bands);
    let sum = {
        let cache = common::cache(&s.temp, Options::default());
        gsref::reference(&cache, &input(&s), 1, &bands).unwrap();
        substitute(&s, &cache, "nospot", "0.5 0 0 0 k 5 5 10 10 re f\n");
        let (r, _) = gsref::reference_full(&cache, &input(&s), 1, &single).unwrap();
        let mut one = gsref::fetch_rows(&cache, &input(&s), 1, &single, true, u64::MAX)
            .unwrap()
            .rows;
        let mut other = gsref::fetch_rows(&cache, &input(&s), 1, &bands, true, u64::MAX)
            .unwrap()
            .rows;
        let check = gsref::check_rows(&mut one, &mut other).unwrap();
        let held = gsref::check_bound(&one, &other);
        let two = readers(&one) + readers(&other);
        let mix = gsref::Mix::new(&mut one, &mut other, &check);
        SIDE_MEMORY + gsref::bound(&head_of(&r), &gsref::Head::of(&mix), 64, &t) + two + held
    };
    let cache = common::cache(&s.temp, budget(sum - 1));
    let mut plus = Copy::new(&cache, Frame::Single);
    plus.plus = 40;
    let pages = run(&s, &cache, Some(&plus), limited()).unwrap();
    assert_eq!(
        pages[0].dpis[0].outcome,
        Outcome::NoReference("stand.limit")
    );
    assert_eq!(plus.streams.load(Ordering::Relaxed), 2);
    // Rows of the first stream only.
    assert_eq!(plus.pushed.load(Ordering::Relaxed), 250);
    no_spool(&cache);
}

/// C17, the spool: a limit of 1 MB on a page ±1 everywhere — `stand.spool`; no spool left;
/// a foreign `tmp` folder older than 24 h is gone after the cache opens, a fresh one stays.
#[test]
fn stream_spool() {
    if !gs_ready("stream_spool") {
        return;
    }
    // 1200 dpi: 500 × 500 px; four plates of records of 3 bytes (index step, class, ±1) make
    // 3 MB, the 1 MB limit falls inside the page.
    let mut s = setup("stream-spool", Device::Tiffsep);
    s.recipes = vec![Recipe::new(Device::Tiffsep, 1200)];
    let cache = cache(&s.temp, Options::default());
    let mut jitter = Copy::new(&cache, Frame::Single);
    jitter.jitter = true;
    let small = Stream {
        spool_max: 1_000_000,
        ..Stream::default()
    };
    let pages = run(&s, &cache, Some(&jitter), small).unwrap();
    assert_eq!(
        pages[0].dpis[0].outcome,
        Outcome::NoReference("stand.spool")
    );
    no_spool(&cache);
    // The default limit: compared.
    let pages = run(&s, &cache, Some(&jitter), Stream::default()).unwrap();
    assert!(matches!(pages[0].dpis[0].outcome, Outcome::Compared(_)));
    no_spool(&cache);

    let tmp = cache.root().join("tmp");
    let (old, fresh) = (tmp.join("1-0"), tmp.join("2-0"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(&fresh).unwrap();
    let day = std::time::Duration::from_secs(25 * 3600);
    std::fs::File::open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - day)
        .unwrap();
    drop(cache);
    let cache = common::cache(&s.temp, Options::default());
    assert!(!old.exists() && fresh.is_dir());
    drop(cache);
}
