//! A run by a list: inputs, references, side, comparison — by pages and resolutions, in
//! parallel (`--jobs`), with the results in input order.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::arbiter::{self, Decision, FLATTER};
use crate::cache::Fetched;
use crate::classes::{UnitResults, Verdict};
use crate::fonts::CidFont;
use crate::inputs::{Resolved, Row, Store};
use crate::progress::Progress;
use crate::report::{self, Window};
use crate::side::{Refusal, RefusalKind, Side};
use crate::smooth::{Smooth, compare_smooth};
use crate::{
    Bits, Cache, Device, Error, Frame, Input, Recipe, RefError, Thresholds, hex, plane_hash,
};

mod stream;

pub use stream::{BAND, SPOOL_MAX, Stream};

/// Result of a page at one resolution.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// `ref`: the reference exists.
    Built {
        size: (u32, u32),
        bits: Bits,
        planes: Vec<(Vec<u8>, [u8; 32])>,
    },
    /// `run`: compared.
    Compared(UnitResults),
    /// 'No reference' with a code.
    NoReference(&'static str),
    /// Reference 'gs bands' (code `gs.bands`): the frame is greater than the threshold
    /// [`crate::recipe::BANDED_BYTES`], the page is not compared — a separate result, not 'no
    /// reference'.
    Banded,
    /// The side refused.
    Refused(Refusal),
}

/// Times of the parts of one comparison and RSS peaks: only in `report.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    /// The reference: gs or the cache.
    pub reference: Duration,
    pub side: Duration,
    pub compare: Duration,
    /// The largest RSS of gs per task, bytes (0 — the references are from the cache).
    pub gs_rss: u64,
    /// The largest RSS of the stand process during the render of the side, bytes (`ps` poll; 0 —
    /// none).
    pub side_rss: u64,
}

/// Comparison with gs at 600 dpi and above: the frame of the result reference and the decision of
/// the arbiter. Only for tasks with the frame `single`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameNote {
    /// Reference of the result: [`Frame::Single`] or [`Frame::Bands`].
    pub reference: Frame,
    /// The estimate of the single-pass gs peak is greater than the budget: the reference is the
    /// bands.
    pub over_budget: bool,
    /// What chose the reference of the result: the decision of the arbiter (bands by a sign or by
    /// the cache mark 'incomplete'), a refusal of the single-pass gs, 'no bands' ([`Decision`]);
    /// `None` — a reference without an arbiter (single-pass without a sign or beyond the gs
    /// budget).
    pub arbiter: Option<Decision>,
    /// The single-pass one is incomplete (`gs.single_incomplete`): by the arbiter, by the cache
    /// mark or by a refusal of the single-pass gs.
    pub single_incomplete: bool,
    /// Side against the bands at 'review': only in `report.md`; `None` — not compared.
    ///
    pub side_bands: Option<Verdict>,
    /// Reference by plates: plates of the bands reference taken from the single-pass one (whole
    /// ones — only an 'edge shift' against the bands); 0 — the reference is wholly the bands or
    /// wholly the single-pass one.
    pub plates_single: u32,
}

impl FrameNote {
    fn new() -> Self {
        Self {
            reference: Frame::Single,
            over_budget: false,
            arbiter: None,
            single_incomplete: false,
            side_bands: None,
            plates_single: 0,
        }
    }

    /// Decision after the single-pass one (R8 (b), (g)): 'incomplete' of the arbiter or of the
    /// cache mark and a refusal of the single-pass gs — the reference of the result is the bands,
    /// the count `gs.single_incomplete`; other decisions — the single-pass one.
    ///
    fn settle(mut self, decision: Decision) -> Self {
        self.arbiter = Some(decision);
        if decision.loses_single() {
            self.single_incomplete = true;
            self.reference = Frame::Bands;
        }
        self
    }

    /// Result taking the reference into account: 'review' when the single-pass one differs from the
    /// bands without a sign of loss; 'checked against gs bands' instead of 'match' and 'match
    /// within tolerance' when the reference is the bands (R8 (g)); otherwise the result of the
    /// comparison.
    pub fn verdict(&self, verdict: Verdict) -> Verdict {
        if self.arbiter == Some(Decision::Unexplained) {
            return Verdict::Review;
        }
        match (self.reference, verdict) {
            (Frame::Bands, Verdict::Match | Verdict::Tolerance) => Verdict::Bands,
            _ => verdict,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DpiResult {
    pub dpi: u32,
    pub key: String,
    pub outcome: Outcome,
    /// The gs complaint flag; `None` — gs gave no answer about the file (`input.changed`).
    pub complaint: Option<bool>,
    /// Excerpt windows of the real regions.
    pub windows: Vec<Window>,
    pub times: Times,
    /// Objects drawn by the side by the standard where gs does otherwise, for the kinds with a rule
    /// of the gs mode ([`Side::render_standard`], [`crate::side::ByStandard::count`]); 0 — none or
    /// the side does not count them.
    pub by_standard: u64,
    /// Result of comparing the render of the side in the gs mode with the reference
    /// ([`Side::render_gs_mode`]): only for a compared resolution with a count `by_standard` that
    /// is not byte-equal to the reference; `None` — not compared or there is no mode.
    pub gs_mode: Option<Verdict>,
    /// Kinds that opened the gate of the comparison in the gs mode
    /// ([`crate::side::ByStandard::kinds`]); in the report — only for the result 'by the
    /// standard', next to `standard_side` (the result of the standard mode and the sum of
    /// differences over the units — plates and composite, as in `report.md`). Empty — there is no
    /// gate or the side gives no kinds.
    pub gate: Vec<String>,
    /// Result of the comparison with the twin reference ([`Side::gs_media`]): only for a compared
    /// resolution that is not equal to the reference, for a page that gs fits to a format; `None`
    /// — not compared or there is no twin.
    pub twin: Option<Verdict>,
    /// The twin is with the CID font substitution of the side (together with fitting to the
    /// format, if there is one): its 'match' is the result 'by decision', not 'by the standard'.
    ///
    pub twin_cid: bool,
    /// The twin is with the symbol fonts of the side in the map (together with the other changes of
    /// the twin): its 'match' is the result 'by decision', as for `twin_cid`.
    pub twin_symbol: bool,
    /// Why the twin is not accepted (the code 'no reference' of the twin gs: `gs.cidfont` — the log
    /// is not the expected one, `gs.exit`, …; `gs.bands` — the twin is gs bands): the result stays,
    /// the reason goes to the report. `None` — the twin is accepted or was not built.
    pub twin_refusal: Option<&'static str>,
    /// Notes of the side on substituting a non-embedded simple font outside the map
    /// ([`crate::side::ByStandard::substituted`]): the report line 'text by substitution';
    /// does not change the result.
    pub substituted: u64,
    /// Non-embedded CID fonts substituted by the side
    /// ([`crate::side::ByStandard::cid_fonts`]): into the report for the result 'by decision'.
    /// Empty — there was no substitution.
    pub cid_fonts: Vec<String>,
    /// Symbol fonts with which the side substituted the non-embedded `Symbol` and `ZapfDingbats`
    /// ([`crate::side::ByStandard::symbol_fonts`]): the map names, into the report for the
    /// result 'by decision'. Empty — there was no substitution.
    pub symbol_fonts: Vec<String>,
    /// The reference frame and the arbiter; `None` — the earlier recipe.
    pub frame: Option<FrameNote>,
}

impl DpiResult {
    /// Result; for `ref` with a reference — `None`.
    pub fn verdict(&self) -> Option<Verdict> {
        match &self.outcome {
            Outcome::Built { .. } => None,
            Outcome::Compared(results) => {
                let verdict = standard(results, self.by_standard, self.gs_mode);
                let verdict = self.frame.map_or(verdict, |note| note.verdict(verdict));
                // Fitting by gs to the format (§24): the side draws by the standard, the comparison
                // is with the twin; equal — 'by the standard', otherwise — its result. A twin with
                // CID substitution or with the symbol fonts of the side in the map that is equal —
                // 'by decision'.
                Some(match (verdict, self.twin) {
                    (Verdict::Match, _) | (_, None) => verdict,
                    (_, Some(Verdict::Match)) if self.twin_cid || self.twin_symbol => {
                        Verdict::Decision
                    }
                    (_, Some(Verdict::Match)) => Verdict::Standard,
                    (_, Some(twin)) => twin,
                })
            }
            Outcome::NoReference(_) => Some(Verdict::NoReference),
            Outcome::Banded => Some(Verdict::Banded),
            Outcome::Refused(refusal) => Some(match refusal.kind {
                RefusalKind::NotReady => Verdict::NotReady,
                RefusalKind::Failed => Verdict::SideRefusal,
            }),
        }
    }
}

/// Result of the comparison taking the 'by the standard' count into account: a page not byte-equal
/// to the reference ('divergence' or 'match within tolerance') on which the side drew by the
/// standard where gs does otherwise is 'by the standard' only if the render in the gs mode is
/// byte-equal to the reference (otherwise the difference is not only in the rules of the standard);
/// otherwise — the result of the comparison of the gs mode. Without the mode or when the render in
/// the gs mode is refused — the result is as before: the refusal is visible only in `gs_mode` of
/// the report. The size, the set of plates and a comparison refusal are not explained by the count:
/// the result there is as before.
///
fn standard(results: &UnitResults, by_standard: u64, gs_mode: Option<Verdict>) -> Verdict {
    let verdict = results.verdict();
    let explained =
        by_standard > 0 && results.refusal.is_none() && results.size_equal && results.plates_equal;
    match (verdict, gs_mode) {
        (Verdict::Divergence | Verdict::Tolerance, Some(gs)) if explained => match gs {
            Verdict::Match => Verdict::Standard,
            Verdict::NotReady | Verdict::SideRefusal => verdict,
            other => other,
        },
        (other, _) => other,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageResult {
    /// Line of the list, from 1.
    pub line: usize,
    /// Name in the report: the label, otherwise the path from the list.
    pub name: String,
    /// Short name for the report files: the label, otherwise 12 characters of the sha256
    /// (`Input::name`).
    pub short: String,
    pub sha256: Option<[u8; 32]>,
    pub page: u32,
    pub tags: Vec<String>,
    pub dpis: Vec<DpiResult>,
}

impl PageResult {
    /// The side drew a non-embedded simple font outside the map by substitution at least at one
    /// resolution: the report line 'text by substitution'.
    pub fn substituted(&self) -> bool {
        self.dpis.iter().any(|d| d.substituted > 0)
    }

    /// The worst result over the resolutions.
    pub fn verdict(&self) -> Option<Verdict> {
        Verdict::worst(self.dpis.iter().filter_map(DpiResult::verdict))
    }

    /// 'Match within tolerance' in a run at 72 dpi only: a wrong digit of small text at 72 dpi
    /// passes through the shifts (Z7).
    pub fn only_72(&self) -> bool {
        self.verdict() == Some(Verdict::Tolerance) && self.dpis.iter().all(|d| d.dpi <= 72)
    }
}

/// What to run.
pub struct Plan<'a> {
    pub cache: &'a Cache,
    pub store: &'a Store,
    pub rows: &'a [Row],
    /// By a recipe per resolution.
    pub recipes: &'a [Recipe],
    /// `None` — only references (`ref`).
    pub side: Option<&'a dyn Side>,
    pub thresholds: &'a Thresholds,
    pub jobs: usize,
    /// Per-line results with resuming after an interruption.
    pub progress: Option<&'a Progress>,
}

struct Task<'a> {
    page: usize,
    dpi: usize,
    input: &'a Input,
    number: u32,
}

/// Run the plan. A cache or launch error in any task is an error of the whole run.
pub fn execute(plan: &Plan<'_>) -> Result<Vec<PageResult>, Error> {
    execute_with(plan, &Stream::default())
}

/// Run the plan with the settings of the stand by bands.
pub fn execute_with(plan: &Plan<'_>, stream: &Stream) -> Result<Vec<PageResult>, Error> {
    let mut resolved = Vec::with_capacity(plan.rows.len());
    for row in plan.rows {
        resolved.push(plan.store.resolve(row)?);
    }
    let mut pages = Vec::new();
    let mut tasks = Vec::new();
    for (row, resolution) in plan.rows.iter().zip(&resolved) {
        for &number in &row.pages {
            let index = pages.len();
            let mut dpis = Vec::new();
            match resolution {
                Resolved::Ready(input) => {
                    for dpi in 0..plan.recipes.len() {
                        tasks.push(Task {
                            page: index,
                            dpi,
                            input,
                            number,
                        });
                    }
                }
                Resolved::Changed { .. } => {
                    for recipe in plan.recipes {
                        dpis.push(DpiResult {
                            dpi: recipe.dpi,
                            key: recipe.key(),
                            outcome: Outcome::NoReference("input.changed"),
                            complaint: None,
                            windows: Vec::new(),
                            times: Times::default(),
                            by_standard: 0,
                            gs_mode: None,
                            gate: Vec::new(),
                            twin: None,
                            twin_cid: false,
                            twin_refusal: None,
                            substituted: 0,
                            cid_fonts: Vec::new(),
                            symbol_fonts: Vec::new(),
                            twin_symbol: false,
                            frame: None,
                        });
                    }
                }
            }
            pages.push(PageResult {
                line: row.line,
                name: row.name(),
                short: match resolution {
                    Resolved::Ready(input) => input.name(),
                    Resolved::Changed { actual } => row
                        .label
                        .clone()
                        .unwrap_or_else(|| hex(actual).chars().take(12).collect()),
                },
                sha256: match resolution {
                    Resolved::Ready(input) => Some(input.sha256),
                    Resolved::Changed { .. } => row.sha256,
                },
                page: number,
                tags: row.tags.clone(),
                dpis,
            });
        }
    }
    let slots: Mutex<Vec<Option<Result<DpiResult, Error>>>> = Mutex::new(
        tasks
            .iter()
            .map(|task| {
                let page = pages.get(task.page)?;
                let recipe = plan.recipes.get(task.dpi)?;
                plan.progress?
                    .done(page.line, page.page, recipe.dpi, &task.input.sha256)
                    .map(Ok)
            })
            .collect(),
    );
    // Large pages (a gs frame greater than the threshold) — one at a time, without neighbours (R8
    // (zh)).
    let big = std::sync::RwLock::new(());
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..plan.jobs.max(1).min(tasks.len().max(1)) {
            scope.spawn(|| {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(task) = tasks.get(k) else { break };
                    let Some(recipe) = plan.recipes.get(task.dpi) else {
                        break;
                    };
                    let done = slots
                        .lock()
                        .ok()
                        .and_then(|s| s.get(k).map(Option::is_some))
                        .unwrap_or(false);
                    if done {
                        continue;
                    }
                    let size = plan
                        .side
                        .and_then(|side| side.page_pixels(task.input, task.number, recipe));
                    // Without a size (`ref`, a side without geometry) the frame `single` is also
                    // one at a time: the peak of the single-pass gs cannot be estimated.
                    //
                    let large = match size {
                        Some((w, h)) => recipe.device.banded(w, h),
                        None => Frame::choose(recipe.device, recipe.dpi, None) != Frame::Recipe,
                    };
                    // The spool limit per process, split among the tasks running at once (E7).
                    let at_once = if large { 1 } else { plan.jobs.max(1) as u64 };
                    let spool = stream.spool_max / at_once;
                    let result = {
                        let _guard = match large {
                            true => Lock::Write(big.write()),
                            false => Lock::Read(big.read()),
                        };
                        job(plan, (stream, spool), task.input, task.number, recipe, size)
                    };
                    if result.is_err() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if let (Ok(done), Some(progress), Some(page)) =
                        (&result, plan.progress, pages.get(task.page))
                        && let Err(error) =
                            progress.record(page.line, page.page, &task.input.sha256, done)
                    {
                        stop.store(true, Ordering::Relaxed);
                        if let Ok(mut slots) = slots.lock()
                            && let Some(slot) = slots.get_mut(k)
                        {
                            *slot = Some(Err(error));
                        }
                        continue;
                    }
                    if let Ok(mut slots) = slots.lock()
                        && let Some(slot) = slots.get_mut(k)
                    {
                        *slot = Some(result);
                    }
                }
            });
        }
    });
    let slots = slots
        .into_inner()
        .map_err(|_| Error::new("run", "the run thread failed"))?;
    let mut done: Vec<Vec<Option<DpiResult>>> = pages
        .iter()
        .map(|p| {
            if p.dpis.is_empty() {
                vec![None; plan.recipes.len()]
            } else {
                Vec::new()
            }
        })
        .collect();
    for (task, slot) in tasks.iter().zip(slots) {
        match slot {
            Some(Ok(result)) => {
                if let Some(cell) = done.get_mut(task.page).and_then(|p| p.get_mut(task.dpi)) {
                    *cell = Some(result);
                }
            }
            Some(Err(error)) => return Err(error),
            None => return Err(Error::new("run", "the run was stopped")),
        }
    }
    for (page, results) in pages.iter_mut().zip(done) {
        if page.dpis.is_empty() {
            page.dpis = results.into_iter().flatten().collect();
        }
    }
    Ok(pages)
}

/// Lock of large pages: a large one is alone, the others go together.
#[allow(dead_code)]
enum Lock<'a> {
    Read(std::sync::LockResult<std::sync::RwLockReadGuard<'a, ()>>),
    Write(std::sync::LockResult<std::sync::RwLockWriteGuard<'a, ()>>),
}

/// Task 'page × resolution': the reference frame — before gs (R8 (a)); `size` is the raster size by
/// the geometry of the side, if it knows it.
fn job(
    plan: &Plan<'_>,
    stream: (&Stream, u64),
    input: &Input,
    page: u32,
    recipe: &Recipe,
    size: Option<(u32, u32)>,
) -> Result<DpiResult, Error> {
    match Frame::choose(recipe.device, recipe.dpi, size) {
        Frame::Recipe => job_recipe(plan, input, page, recipe),
        Frame::Single | Frame::Bands => job_single(plan, stream, input, page, recipe, size),
    }
}

/// Earlier recipe (`-dMaxBitmap=2·10⁹`, initial frame Letter): the keys, the cache and the result
/// are as before.
fn job_recipe(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    recipe: &Recipe,
) -> Result<DpiResult, Error> {
    let mut result = DpiResult {
        dpi: recipe.dpi,
        key: recipe.key(),
        outcome: Outcome::NoReference("gs.error"),
        complaint: None,
        windows: Vec::new(),
        times: Times::default(),
        by_standard: 0,
        gs_mode: None,
        gate: Vec::new(),
        twin: None,
        twin_cid: false,
        twin_refusal: None,
        substituted: 0,
        cid_fonts: Vec::new(),
        symbol_fonts: Vec::new(),
        twin_symbol: false,
        frame: None,
    };
    let started = Instant::now();
    // The reference composite is needed only for the comparison: `ref` does not read it (R14).
    let reference = match plan.side {
        Some(_) => crate::reference_full(plan.cache, input, page, recipe),
        None => crate::reference(plan.cache, input, page, recipe),
    };
    result.times.reference = started.elapsed();
    let (reference, complaint) = match reference {
        Ok(found) => found,
        Err(RefError::NoReference { code, complaint }) => {
            result.outcome = Outcome::NoReference(code);
            result.complaint = Some(complaint);
            return Ok(result);
        }
        Err(RefError::Cache(error)) => return Err(error),
    };
    result.complaint = Some(complaint);
    // The page frame is greater than `-dMaxBitmap`: gs drew in bands — the reference is not
    // single-pass, the page is not compared and is not counted as an engine error (N5).
    if recipe.device.banded(reference.width, reference.height) {
        result.outcome = Outcome::Banded;
        return Ok(result);
    }
    let Some(side) = plan.side else {
        result.outcome = built(&reference);
        return Ok(result);
    };
    let started = Instant::now();
    // The 'smooth colour' mask — if the side gives it; the 'by the standard' count and its kinds
    // — if the side keeps them.
    let (rendered, side_rss) = sampled(|| side.render_standard(input, page, recipe));
    result.times.side = started.elapsed();
    result.times.side_rss = side_rss;
    let (rendered, smooth, gate) = match rendered {
        Ok(found) => found,
        Err(refusal) => {
            result.outcome = Outcome::Refused(refusal);
            return Ok(result);
        }
    };
    result.by_standard = gate.count;
    result.substituted = gate.substituted;
    result.cid_fonts = gate.cid_fonts;
    result.symbol_fonts = gate
        .symbol_fonts
        .iter()
        .map(|f| f.name().to_string())
        .collect();
    result.gate = gate.kinds;
    let ours = Ours {
        rendered: &rendered,
        smooth: smooth.as_ref(),
        by_standard: result.by_standard,
        cid_font: gate.cid_font,
        symbol_fonts: gate.symbol_fonts,
    };
    let started = Instant::now();
    let compared = compare_page(
        &rendered,
        &reference,
        smooth.as_ref(),
        recipe,
        plan.thresholds,
    );
    result.times.compare = started.elapsed();
    let at = Page {
        plan,
        side,
        input,
        page,
        recipe,
    };
    finish(&at, &ours, reference, compared, Source::Recipe, &mut result)?;
    Ok(result)
}

/// Result of `ref`: the size, bit depth and hashes of the reference planes.
fn built(reference: &crate::Rendered) -> Outcome {
    Outcome::Built {
        size: (reference.width, reference.height),
        bits: reference.bits,
        planes: reference
            .planes()
            .map(|p| {
                let hash = plane_hash(reference.width, reference.height, reference.bits, p);
                (p.name.clone(), hash)
            })
            .collect(),
    }
}

/// The largest RSS of the stand process during `work` (a `ps` poll every 250 ms): for a side in
/// the process — its render together with everything the stand holds.
fn sampled<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let stop = AtomicBool::new(false);
    let peak = std::sync::atomic::AtomicU64::new(0);
    let out = std::thread::scope(|scope| {
        scope.spawn(|| {
            let pid = std::process::id();
            while !stop.load(Ordering::Relaxed) {
                if let Some(rss) = crate::gs::rss(pid) {
                    peak.fetch_max(rss, Ordering::Relaxed);
                }
                for _ in 0..25 {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        let out = work();
        stop.store(true, Ordering::Relaxed);
        out
    });
    (out, peak.load(Ordering::Relaxed))
}

/// The reference or the result 'no reference'.
enum Got {
    Ref(Fetched),
    No(&'static str, bool),
}

/// Reference of the recipe; `composite` — with the `tiffsep` composite (needed only for the
/// comparison, R14).
fn get(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    composite: bool,
) -> Result<Got, Error> {
    match crate::cache::fetch(plan.cache, input, page, recipe, composite) {
        Ok(found) => Ok(Got::Ref(found)),
        Err(RefError::NoReference { code, complaint }) => Ok(Got::No(code, complaint)),
        Err(RefError::Cache(error)) => Err(error),
    }
}

/// Reference of the result of high resolution (R8 (b)).
struct Judged {
    reference: crate::Rendered,
    /// Comparison of the side with it; `None` — for `ref`.
    compared: Option<UnitResults>,
    note: FrameNote,
    complaint: bool,
    peak: u64,
}

/// The sign by which the arbiter starts the bands: a missing or extra file, 'real' regions or the
/// mark 'colourant' on the side against the single-pass one (R8 (b)).
fn suspicious(compared: &UnitResults) -> bool {
    !compared.plates_equal || compared.units.iter().any(|u| u.real > 0 || u.marks.ink)
}

/// The 'lazy arbiter' (R8 (b)): the single-pass reference `single` (frame [`Frame::Single`])
/// against the render of the side; the bands — beyond the gs budget, by the cache mark
/// 'incomplete', on a refusal of the single-pass gs (`gs.error`, `gs.memory`) or by a sign. The
/// reference of the result is moved, not copied; the single-pass one is released before reading
/// the bands with the composite, the bands for the arbiter are without the composite. `Err((code,
/// complaint))` — no reference.
fn judge(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    single: &Recipe,
    size: Option<(u32, u32)>,
    ours: Option<&Ours<'_>>,
) -> Result<Result<Judged, (&'static str, bool)>, Error> {
    let bands = single.with_frame(Frame::Bands);
    let mut note = FrameNote::new();
    let mut peak = 0;
    note.over_budget = size.is_some_and(|(w, h)| single.gs_peak(w, h) > plan.cache.gs_memory());
    let first = match note.over_budget {
        true => None,
        false => match get(plan, input, page, single, ours.is_some())? {
            // The cache mark is the saved decision of the arbiter; without a side the reference
            // is the bands as a whole, with a side — by plates (below).
            //
            Got::Ref(found) if found.incomplete && ours.is_none() => {
                note = note.settle(Decision::Incomplete);
                None
            }
            Got::Ref(found) => {
                peak = found.peak;
                Some(found)
            }
            Got::No(code, complaint) => match Decision::after_single(code) {
                Some(decision) => {
                    plan.cache
                        .mark_failed(input, page, single, code, complaint)?;
                    note = note.settle(decision);
                    None
                }
                None => return Ok(Err((code, complaint))),
            },
        },
    };
    let Some(found) = first else {
        return with_bands(plan, input, page, &bands, note, peak, ours, Vec::new());
    };
    let Some(ours) = ours else {
        return Ok(Ok(Judged {
            reference: found.rendered,
            compared: None,
            note,
            complaint: found.complaint,
            peak,
        }));
    };
    let compare = |reference: &crate::Rendered| {
        compare_page(
            ours.rendered,
            reference,
            ours.smooth,
            single,
            plan.thresholds,
        )
    };
    let keep = |found: Fetched, compared: UnitResults, note: FrameNote, peak: u64| Judged {
        reference: found.rendered,
        compared: Some(compared),
        note,
        complaint: found.complaint,
        peak,
    };
    // The single-pass one with the mark 'incomplete' — straight to the bands: the decision is
    // already made (Zh1).
    let marked = found.incomplete;
    let compared = match marked {
        true => None,
        false => {
            let compared = compare(&found.rendered);
            if !suspicious(&compared) {
                return Ok(Ok(keep(found, compared, note, peak)));
            }
            Some(compared)
        }
    };
    let other = match get(plan, input, page, &bands, plan.cache.no_cache())? {
        Got::Ref(other) => other,
        Got::No(code, complaint) => match compared {
            // No bands — the result is by the single-pass one, with a note.
            //
            Some(compared) => {
                let note = note.settle(Decision::NoBands);
                return Ok(Ok(keep(found, compared, note, peak)));
            }
            // The single-pass one is marked 'incomplete', no bands — no reference.
            None => return Ok(Err((code, complaint))),
        },
    };
    peak = peak.max(other.peak);
    let arbitration = arbiter::check(&found.rendered, &other.rendered);
    let decision = match marked {
        true => Decision::Incomplete,
        false => arbitration.decision(FLATTER),
    };
    note = note.settle(decision);
    if decision == Decision::Unexplained {
        // Side against the bands — in `report.md`.
        note.side_bands = Some(compare(&other.rendered).verdict());
    }
    if note.reference == Frame::Single
        && let Some(compared) = compared
    {
        return Ok(Ok(keep(found, compared, note, peak)));
    }
    if !marked {
        plan.cache.mark_incomplete(input, page, single)?;
    }
    // Reference by plates: whole plates of the single-pass one — its own, the others and the
    // composite — of the bands.
    let kept = arbiter::intact(found.rendered, &other.rendered, &arbitration);
    // Bands with the composite: without a cache they are already such, otherwise — re-read the
    // entry.
    if other.rendered.composite.is_some() || single.device != Device::Tiffsep {
        let mut reference = other.rendered;
        note.plates_single = arbiter::mix(&mut reference, kept);
        return Ok(Ok(Judged {
            compared: Some(compare(&reference)),
            reference,
            note,
            complaint: other.complaint,
            peak,
        }));
    }
    drop(other);
    with_bands(plan, input, page, &bands, note, peak, Some(ours), kept)
}

/// The reference of the result is the bands `bands` (R8 (b), (g)); the plates `kept` of the
/// single-pass one replace the plates of the bands with the same names (reference by plates,
/// question 2).
#[allow(clippy::too_many_arguments)]
fn with_bands(
    plan: &Plan<'_>,
    input: &Input,
    page: u32,
    bands: &Recipe,
    mut note: FrameNote,
    peak: u64,
    ours: Option<&Ours<'_>>,
    kept: Vec<crate::Plane>,
) -> Result<Result<Judged, (&'static str, bool)>, Error> {
    note.reference = Frame::Bands;
    match get(plan, input, page, bands, ours.is_some())? {
        Got::No(code, complaint) => Ok(Err((code, complaint))),
        Got::Ref(mut found) => Ok(Ok(Judged {
            note: FrameNote {
                plates_single: arbiter::mix(&mut found.rendered, kept),
                ..note
            },
            compared: ours.map(|ours| {
                compare_page(
                    ours.rendered,
                    &found.rendered,
                    ours.smooth,
                    bands,
                    plan.thresholds,
                )
            }),
            reference: found.rendered,
            complaint: found.complaint,
            peak: peak.max(found.peak),
        })),
    }
}

/// Estimate of the memory of the stand process for a `single` frame task after rendering the side,
/// bytes: the raster of the side (planes, composite, mask) and one more with the 'by the standard'
/// count (the render in the gs mode); the reference — planes by the number and bit depth of the
/// side and the `tiffsep` composite (4 B/px); the arbiter bands without the composite, if the
/// single-pass one is within the gs budget; the comparison reserve — 4 B/px (classes, edges,
/// traversal).
///
/// `held` is the RSS of the process after rendering the side (0 — not measured): instead of the
/// raster of the side, if greater. The macOS allocator keeps freed large blocks in RSS (a cache of
/// large blocks: `b2-03` at 600 dpi — 11.8 GB after freeing the raster of the side), and the
/// machine watchdog counts RSS; with `MallocLargeCache=0` RSS ≈ live memory.
///
fn stand_bytes(single: &Recipe, ours: &Ours<'_>, gs_memory: u64, held: u64) -> u64 {
    let r = ours.rendered;
    let area = r.area();
    let depth = u64::from(r.bits.depth() / 8);
    let planes = (r.planes().count() as u64)
        .saturating_mul(area)
        .saturating_mul(depth);
    let composite = |c: Option<&crate::Composite>| c.map_or(0, |c| c.cmyk.len() as u64);
    let side = planes
        .saturating_add(composite(r.composite.as_ref()))
        .saturating_add(ours.smooth.map_or(0, |_| area));
    let gs_mode = if ours.by_standard > 0 { side } else { 0 };
    let side = side.max(held);
    let reference = planes.saturating_add(match single.device {
        Device::Tiffsep => area.saturating_mul(4),
        Device::Psdcmyk16 | Device::Png16m => 0,
    });
    let arbiter = match single.gs_peak(r.width, r.height) > gs_memory {
        true => 0,
        false => planes,
    };
    side.saturating_add(gs_mode)
        .saturating_add(reference)
        .saturating_add(arbiter)
        .saturating_add(area.saturating_mul(4))
}

/// Key of the reference of the result: for the bands — their key.
///
fn reference_key(single: &Recipe, note: FrameNote) -> String {
    single.with_frame(note.reference).key()
}

/// Frame `single` (600 dpi and above or a large frame): the reference is by the arbiter (R8 (b)),
/// the twin is under the arbiter (R8 (a)).
fn job_single(
    plan: &Plan<'_>,
    (stream, spool): (&Stream, u64),
    input: &Input,
    page: u32,
    recipe: &Recipe,
    size: Option<(u32, u32)>,
) -> Result<DpiResult, Error> {
    let single = recipe.with_frame(Frame::Single);
    let mut result = DpiResult {
        dpi: recipe.dpi,
        key: single.key(),
        outcome: Outcome::NoReference("gs.error"),
        complaint: None,
        windows: Vec::new(),
        times: Times::default(),
        by_standard: 0,
        gs_mode: None,
        gate: Vec::new(),
        twin: None,
        twin_cid: false,
        twin_refusal: None,
        substituted: 0,
        cid_fonts: Vec::new(),
        symbol_fonts: Vec::new(),
        twin_symbol: false,
        frame: None,
    };
    // The stand by bands.
    if stream::serves(stream, plan.side, recipe) {
        return stream::job(plan, stream, spool, input, page, recipe, size, result);
    }
    let Some(side) = plan.side else {
        let started = Instant::now();
        let judged = judge(plan, input, page, &single, size, None)?;
        result.times.reference = started.elapsed();
        let judged = match judged {
            Ok(judged) => judged,
            Err((code, complaint)) => {
                result.outcome = Outcome::NoReference(code);
                result.complaint = Some(complaint);
                return Ok(result);
            }
        };
        result.key = reference_key(&single, judged.note);
        result.complaint = Some(judged.complaint);
        result.times.gs_rss = judged.peak;
        result.frame = Some(judged.note);
        result.outcome = built(&judged.reference);
        return Ok(result);
    };
    // The side — before the reference: the arbiter needs its comparison with the single-pass one.
    let started = Instant::now();
    let (rendered, side_rss) = sampled(|| side.render_standard(input, page, recipe));
    result.times.side = started.elapsed();
    result.times.side_rss = side_rss;
    let (rendered, smooth, gate) = match rendered {
        Ok(found) => found,
        Err(refusal) => {
            result.outcome = Outcome::Refused(refusal);
            return Ok(result);
        }
    };
    result.by_standard = gate.count;
    result.substituted = gate.substituted;
    result.cid_fonts = gate.cid_fonts;
    result.symbol_fonts = gate
        .symbol_fonts
        .iter()
        .map(|f| f.name().to_string())
        .collect();
    result.gate = gate.kinds;
    let ours = Ours {
        rendered: &rendered,
        smooth: smooth.as_ref(),
        by_standard: result.by_standard,
        cid_font: gate.cid_font,
        symbol_fonts: gate.symbol_fonts,
    };
    // The budget of the stand process — before gs (S2), with the memory the process already holds.
    let held = crate::gs::rss(std::process::id()).unwrap_or(0);
    if stand_bytes(&single, &ours, plan.cache.gs_memory(), held) > plan.cache.stand_memory() {
        result.outcome = Outcome::NoReference("stand.limit");
        return Ok(result);
    }
    let started = Instant::now();
    let judged = judge(plan, input, page, &single, size, Some(&ours))?;
    result.times.reference = started.elapsed();
    let judged = match judged {
        Ok(judged) => judged,
        Err((code, complaint)) => {
            result.outcome = Outcome::NoReference(code);
            result.complaint = Some(complaint);
            return Ok(result);
        }
    };
    result.key = reference_key(&single, judged.note);
    result.complaint = Some(judged.complaint);
    result.times.gs_rss = judged.peak;
    result.frame = Some(judged.note);
    let Some(compared) = judged.compared else {
        return Ok(result);
    };
    let at = Page {
        plan,
        side,
        input,
        page,
        recipe,
    };
    finish(
        &at,
        &ours,
        judged.reference,
        compared,
        Source::Single(size),
        &mut result,
    )?;
    Ok(result)
}

/// Comparison of a page: with a recipe with anti-aliasing (`aa 4`) — the class 'anti-aliasing edge'
/// ([`crate::aa::compare_aa_units`]), otherwise — the plate classes with the 'smooth colour' mask.
///
fn compare_page(
    rendered: &crate::Rendered,
    reference: &crate::Rendered,
    smooth: Option<&Smooth>,
    recipe: &Recipe,
    thresholds: &Thresholds,
) -> UnitResults {
    if recipe.aa == 4 {
        crate::aa::compare_aa_units(rendered, reference, &crate::AaThresholds::default())
    } else {
        compare_smooth(rendered, reference, smooth, thresholds)
    }
}

/// Render of the side for comparison with the reference and the twin.
struct Ours<'a> {
    rendered: &'a crate::Rendered,
    smooth: Option<&'a crate::smooth::Smooth>,
    by_standard: u64,
    /// The TTF of the CID substitution of the side ([`crate::side::ByStandard::cid_font`]): a twin
    /// with it.
    cid_font: Option<std::sync::Arc<[u8]>>,
    /// Symbol fonts of the side ([`crate::side::ByStandard::symbol_fonts`]): a twin with them in
    /// the map.
    symbol_fonts: Vec<crate::fonts::SymbolFont>,
}

/// Page of a task: the plan, the side, the input, the number, the recipe of the resolution.
struct Page<'a> {
    plan: &'a Plan<'a>,
    side: &'a dyn Side,
    input: &'a Input,
    page: u32,
    recipe: &'a Recipe,
}

/// Where the twin reference comes from: the earlier recipe or the frame `single` under the
/// arbiter (R8 (a)) — with the size of the side for the peak estimate.
#[derive(Clone, Copy)]
enum Source {
    Recipe,
    Single(Option<(u32, u32)>),
}

/// Common tail of the comparison: excerpts, the render in the gs mode with the 'by the standard'
/// count, the twin reference for a page not equal to the reference that gs fits to a format, where
/// the side substituted a non-embedded CID font with its TTF or the non-embedded `Symbol` and
/// `ZapfDingbats` with its Type 1 programs — one twin with all the changes. The reference is
/// released before the twin (S1).
///
fn finish(
    at: &Page<'_>,
    ours: &Ours<'_>,
    reference: crate::Rendered,
    compared: UnitResults,
    source: Source,
    result: &mut DpiResult,
) -> Result<(), Error> {
    let started = Instant::now();
    result.windows = report::windows(ours.rendered, &reference, &compared);
    result.times.compare += started.elapsed();
    result.gs_mode = gs_mode(
        at,
        ours.by_standard,
        &reference,
        &compared,
        &mut result.times,
    );
    let unequal = standard(&compared, ours.by_standard, result.gs_mode) != Verdict::Match;
    drop(reference);
    if unequal {
        let media = at.side.gs_media(at.input, at.page, at.recipe);
        let cid = ours.cid_font.clone().map(CidFont::new);
        // Symbol fonts are map lines: a recipe without a map will not accept them
        // (`Recipe::check`), it has no twin with them.
        let symbol = match at.recipe.fonts {
            true => ours.symbol_fonts.clone(),
            false => Vec::new(),
        };
        if media.is_some() || cid.is_some() || !symbol.is_empty() {
            result.twin_cid = cid.is_some();
            result.twin_symbol = !symbol.is_empty();
            match twin(at, media, cid, symbol, ours, source, &mut result.times)? {
                Ok(verdict) => result.twin = Some(verdict),
                Err(code) => result.twin_refusal = Some(code),
            }
        }
    }
    result.outcome = Outcome::Compared(compared);
    Ok(())
}

/// Result of the render in the gs mode against the reference: only when the 'by the standard' count
/// is present and the comparison is a 'divergence' or 'match within tolerance'; `None` — not
/// compared or there is no mode. The render time goes to the side, the comparison time to the
/// comparison.
fn gs_mode(
    at: &Page<'_>,
    by_standard: u64,
    reference: &crate::Rendered,
    compared: &UnitResults,
    times: &mut Times,
) -> Option<Verdict> {
    if by_standard == 0 || !matches!(compared.verdict(), Verdict::Divergence | Verdict::Tolerance) {
        return None;
    }
    let started = Instant::now();
    let gs = at.side.render_gs_mode(at.input, at.page, at.recipe);
    times.side += started.elapsed();
    let started = Instant::now();
    let verdict = gs.map(|gs| match gs {
        Ok((rendered, smooth)) => compare_page(
            &rendered,
            reference,
            smooth.as_ref(),
            at.recipe,
            at.plan.thresholds,
        )
        .verdict(),
        Err(refusal) => match refusal.kind {
            RefusalKind::NotReady => Verdict::NotReady,
            RefusalKind::Failed => Verdict::SideRefusal,
        },
    });
    times.compare += started.elapsed();
    verdict
}

/// Comparison with the twin reference: the same recipe with the record 0 of media = P, where gs
/// does not fit the page, and (or) with the TTF of the CID substitution of the side, and (or) with
/// the symbol fonts of the side in the map; for the frame `single` — under the arbiter (R8 (a)).
/// The result is as for the main reference, with the gs mode when the 'by the standard' count is
/// present. No twin reference — `Err` with the reason code.
///
fn twin(
    at: &Page<'_>,
    media: Option<crate::Media>,
    cid_font: Option<CidFont>,
    symbol_fonts: Vec<crate::fonts::SymbolFont>,
    ours: &Ours<'_>,
    source: Source,
    times: &mut Times,
) -> Result<Result<Verdict, &'static str>, Error> {
    let (plan, recipe) = (at.plan, at.recipe);
    let mut twin = recipe.clone();
    twin.media = media;
    twin.cid_font = cid_font;
    twin.symbol_fonts = symbol_fonts;
    let started = Instant::now();
    let (reference, compared, note) = match source {
        Source::Recipe => {
            let reference = match crate::reference_full(plan.cache, at.input, at.page, &twin) {
                Ok((reference, _)) => reference,
                Err(RefError::NoReference { code, .. }) => return Ok(Err(code)),
                Err(RefError::Cache(error)) => return Err(error),
            };
            if recipe.device.banded(reference.width, reference.height) {
                return Ok(Err("gs.bands"));
            }
            let compared = compare_page(
                ours.rendered,
                &reference,
                ours.smooth,
                recipe,
                plan.thresholds,
            );
            (reference, compared, None)
        }
        Source::Single(size) => {
            let twin = twin.with_frame(Frame::Single);
            let judged = match judge(plan, at.input, at.page, &twin, size, Some(ours))? {
                Ok(judged) => judged,
                Err((code, _)) => return Ok(Err(code)),
            };
            times.gs_rss = times.gs_rss.max(judged.peak);
            let Some(compared) = judged.compared else {
                return Ok(Err("gs.error"));
            };
            (judged.reference, compared, Some(judged.note))
        }
    };
    times.reference += started.elapsed();
    let gs_mode = gs_mode(at, ours.by_standard, &reference, &compared, times);
    let verdict = standard(&compared, ours.by_standard, gs_mode);
    Ok(Ok(note.map_or(verdict, |note| note.verdict(verdict))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::compare;
    use crate::{Plane, Rendered, Samples};

    fn plate(values: &[u8]) -> Rendered {
        Rendered {
            width: values.len() as u32,
            height: 1,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(values.to_vec()),
            }],
            rgb: None,
            composite: None,
        }
    }

    /// Resolution: the side `side` against the reference `reference`, the 'by the standard' count
    /// and the render in the gs mode `gs` (compared with the reference, as in `job`).
    fn dpi(side: &[u8], reference: &[u8], by_standard: u64) -> DpiResult {
        dpi_gs(side, reference, by_standard, Some(reference))
    }

    fn dpi_gs(side: &[u8], reference: &[u8], by_standard: u64, gs: Option<&[u8]>) -> DpiResult {
        let t = Thresholds::default();
        DpiResult {
            dpi: 72,
            key: String::new(),
            outcome: Outcome::Compared(compare(&plate(side), &plate(reference), &t)),
            complaint: Some(false),
            windows: Vec::new(),
            times: Times::default(),
            by_standard,
            gs_mode: gs.map(|gs| compare(&plate(gs), &plate(reference), &t).verdict()),
            gate: Vec::new(),
            twin: None,
            twin_cid: false,
            twin_refusal: None,
            substituted: 0,
            cid_fonts: Vec::new(),
            symbol_fonts: Vec::new(),
            twin_symbol: false,
            frame: None,
        }
    }

    /// RGB raster 3 × `rows`: in row 0 | `mid` | 255.
    fn rgb_edge(rows: u32, mid: u8) -> Rendered {
        let channel = |name: &[u8]| Plane {
            name: name.to_vec(),
            ink: Samples::U8((0..rows).flat_map(|_| [0, mid, 255]).collect()),
        };
        Rendered {
            width: 3,
            height: rows,
            bits: Bits::Eight,
            plates: Vec::new(),
            rgb: Some(vec![channel(b"R"), channel(b"G"), channel(b"B")]),
            composite: None,
        }
    }

    /// A recipe with anti-aliasing (`aa 4`) is compared by the class 'anti-aliasing edge': an edge
    /// halftone greater by 32 — 'match within tolerance'; the same raster without anti-aliasing —
    /// 'divergence' (an edge shift does not explain it).
    #[test]
    fn aa_recipe_uses_the_edge_class() {
        let t = Thresholds::default();
        let (side, reference) = (rgb_edge(4, 160), rgb_edge(4, 128));
        let mut recipe = Recipe::new(crate::Device::Png16m, 72);
        assert_eq!(
            compare_page(&side, &reference, None, &recipe, &t).verdict(),
            Verdict::Divergence
        );
        recipe.aa = 4;
        let compared = compare_page(&side, &reference, None, &recipe, &t);
        assert_eq!(compared.verdict(), Verdict::Tolerance);
        assert!(compared.units[0].marks.aa_sign.is_some());
    }

    /// Twin reference: for a page not equal to the reference that gs fits to a format, the result
    /// is the comparison with the twin; equal — 'by the standard', otherwise — the result of the
    /// twin; a page equal to the reference and a page without a twin — the earlier result.
    ///
    #[test]
    fn twin_replaces_unequal_verdict() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let shifted = [0, 0, 255, 0, 0, 0, 0, 0];
        let with = |side: &[u8], twin: Option<Verdict>| DpiResult {
            twin,
            ..dpi(side, &reference, 0)
        };
        assert_eq!(with(&shifted, None).verdict(), Some(Verdict::Divergence));
        let cases = [
            (Verdict::Match, Verdict::Standard),
            (Verdict::Tolerance, Verdict::Tolerance),
            (Verdict::Divergence, Verdict::Divergence),
            (Verdict::Standard, Verdict::Standard),
        ];
        for (twin, verdict) in cases {
            assert_eq!(
                with(&shifted, Some(twin)).verdict(),
                Some(verdict),
                "{twin:?}"
            );
        }
        assert_eq!(
            with(&reference, Some(Verdict::Divergence)).verdict(),
            Some(Verdict::Match)
        );
    }

    /// Twin with CID substitution: equal — 'by decision', otherwise — the result of the twin; a
    /// page equal to the reference — 'match'; the twin is not accepted — the result is as before.
    ///
    #[test]
    fn cid_twin_gives_decision() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let shifted = [0, 0, 255, 0, 0, 0, 0, 0];
        let with = |side: &[u8], twin: Option<Verdict>| DpiResult {
            twin,
            twin_cid: true,
            ..dpi(side, &reference, 0)
        };
        let cases = [
            (Verdict::Match, Verdict::Decision),
            (Verdict::Tolerance, Verdict::Tolerance),
            (Verdict::Divergence, Verdict::Divergence),
        ];
        for (twin, verdict) in cases {
            assert_eq!(
                with(&shifted, Some(twin)).verdict(),
                Some(verdict),
                "{twin:?}"
            );
        }
        assert_eq!(with(&shifted, None).verdict(), Some(Verdict::Divergence));
        assert_eq!(
            with(&reference, Some(Verdict::Divergence)).verdict(),
            Some(Verdict::Match)
        );
        // 'By decision' is worse than 'by the standard', better than 'not ready' and 'review'.
        assert!(Verdict::Decision < Verdict::Standard && Verdict::Decision > Verdict::NotReady);
        assert!(Verdict::Decision > Verdict::Review && Verdict::Decision < Verdict::Bands);
    }

    /// Twin with the symbol fonts of the side in the map: equal — 'by decision', otherwise —
    /// the result of the twin; a page equal to the reference — 'match'; without the sign an
    /// equal twin — 'by the standard', as before.
    #[test]
    fn symbol_twin_gives_decision() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let shifted = [0, 0, 255, 0, 0, 0, 0, 0];
        let with = |side: &[u8], twin: Option<Verdict>, twin_symbol: bool| DpiResult {
            twin,
            twin_symbol,
            symbol_fonts: vec!["ZapfDingbats".into()],
            ..dpi(side, &reference, 0)
        };
        let cases = [
            (Verdict::Match, Verdict::Decision),
            (Verdict::Tolerance, Verdict::Tolerance),
            (Verdict::Divergence, Verdict::Divergence),
        ];
        for (twin, verdict) in cases {
            assert_eq!(
                with(&shifted, Some(twin), true).verdict(),
                Some(verdict),
                "{twin:?}"
            );
        }
        assert_eq!(
            with(&reference, Some(Verdict::Divergence), true).verdict(),
            Some(Verdict::Match)
        );
        assert_eq!(
            with(&shifted, Some(Verdict::Match), false).verdict(),
            Some(Verdict::Standard)
        );
    }

    /// Result 'by the standard': a difference from the reference, a side count greater than 0 and a
    /// render in the gs mode byte-equal to the reference — 'by the standard'; the gs mode is not
    /// equal to the reference — the result of its comparison; there is no mode, its render was
    /// refused or there is no count — the earlier result; byte equality — 'match' also with a
    /// count; the size is not explained by the count.
    ///
    #[test]
    fn standard_needs_count_and_difference() {
        let reference = [0, 0, 0, 0, 0, 0, 0, 0];
        let thick = [0, 255, 255, 255, 255, 0, 0, 0];
        assert_eq!(
            dpi(&thick, &reference, 0).verdict(),
            Some(Verdict::Divergence)
        );
        assert_eq!(
            dpi(&thick, &reference, 3).verdict(),
            Some(Verdict::Standard)
        );
        // The gs mode is not equal to the reference: the difference is not only in the rules of the
        // standard.
        let near = [0, 0, 0, 1, 0, 0, 0, 0];
        assert_eq!(
            dpi_gs(&thick, &reference, 3, Some(&thick)).verdict(),
            Some(Verdict::Divergence)
        );
        assert_eq!(
            dpi_gs(&thick, &reference, 3, Some(&near)).verdict(),
            Some(Verdict::Tolerance)
        );
        assert_eq!(
            dpi_gs(&thick, &reference, 3, None).verdict(),
            Some(Verdict::Divergence)
        );
        // A refusal of the render in the gs mode does not replace the result.
        for refusal in [Verdict::NotReady, Verdict::SideRefusal] {
            let mut refused = dpi(&thick, &reference, 3);
            refused.gs_mode = Some(refusal);
            assert_eq!(refused.verdict(), Some(Verdict::Divergence), "{refusal:?}");
        }
        // A rounding difference of 1 — 'match within tolerance', with a count — 'by the standard'.
        let rounded = [0, 1, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            dpi(&rounded, &reference, 0).verdict(),
            Some(Verdict::Tolerance)
        );
        assert_eq!(
            dpi(&rounded, &reference, 1).verdict(),
            Some(Verdict::Standard)
        );
        assert_eq!(
            dpi(&reference, &reference, 3).verdict(),
            Some(Verdict::Match)
        );
        assert_eq!(
            dpi(&reference, &reference, 0).verdict(),
            Some(Verdict::Match)
        );
        let wider = [0, 255, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(
            dpi(&wider, &reference, 3).verdict(),
            Some(Verdict::Divergence)
        );
        // The worst result of a page: a 'divergence' without a count is worse than 'by the
        // standard'.
        let page = PageResult {
            line: 1,
            name: "a".into(),
            short: "a".into(),
            sha256: None,
            page: 1,
            tags: Vec::new(),
            dpis: vec![dpi(&thick, &reference, 3), dpi(&thick, &reference, 0)],
        };
        assert_eq!(page.verdict(), Some(Verdict::Divergence));
        let page = PageResult {
            dpis: vec![dpi(&thick, &reference, 3), dpi(&reference, &reference, 0)],
            ..page
        };
        assert_eq!(page.verdict(), Some(Verdict::Standard));
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use crate::classes::compare;
    use crate::{Plane, Rendered, Samples};

    /// Bands of width 4 every 8 px on 64 × 64; in the right half (`grow`) the right edge of each
    /// band is shifted by +1 px.
    fn bars(grow: bool) -> Rendered {
        let ink = (0..64 * 64)
            .map(|i| {
                let x = i % 64;
                let width = if grow && x >= 32 { 5 } else { 4 };
                if x % 8 < width { 200 } else { 0 }
            })
            .collect();
        Rendered {
            width: 64,
            height: 64,
            bits: Bits::Eight,
            plates: vec![Plane {
                name: b"Black".to_vec(),
                ink: Samples::U8(ink),
            }],
            rgb: None,
            composite: None,
        }
    }

    /// The reference is the gs bands; the side — an 'edge shift' of one sign over the whole right
    /// half. Each pixel is a 'shift', but the sign test remains: the result is 'divergence', not
    /// 'checked against gs bands'; without the sign test (a threshold greater than any group) it
    /// would be 'checked against gs bands'. A shift without a skew — 'checked'.
    ///
    #[test]
    fn bands_verdict_keeps_sign_test() {
        let note = FrameNote {
            reference: Frame::Bands,
            ..FrameNote::new()
        };
        let t = Thresholds::default();
        let compared = compare(&bars(true), &bars(false), &t);
        let unit = &compared.units[0];
        assert_eq!(unit.real, 0);
        assert_eq!(unit.shift, unit.diff);
        assert!(unit.page_bias || !unit.biased_groups.is_empty());
        assert_eq!(note.verdict(compared.verdict()), Verdict::Divergence);
        let blind = Thresholds {
            sign_group: usize::MAX,
            sign_k: f64::MAX,
            ..Thresholds::default()
        };
        let compared = compare(&bars(true), &bars(false), &blind);
        assert_eq!(note.verdict(compared.verdict()), Verdict::Bands);
        // Byte-equal — still 'checked against gs bands'.
        let same = compare(&bars(false), &bars(false), &t);
        assert_eq!(note.verdict(same.verdict()), Verdict::Bands);
        // Single-pass reference — the result of the comparison; 'review' — at the arbiter's
        // decision.
        let single = FrameNote::new();
        assert_eq!(single.verdict(same.verdict()), Verdict::Match);
        let review = FrameNote {
            arbiter: Some(Decision::Unexplained),
            ..FrameNote::new()
        };
        assert_eq!(review.verdict(same.verdict()), Verdict::Review);
    }

    /// The decision after the single-pass one is the path of the result reference: 'incomplete'
    /// and a refusal of the single-pass gs — the bands and the count `gs.single_incomplete`, the
    /// result 'checked against gs bands'; 'intact' and 'no bands' — the single-pass one, the
    /// result of the comparison; 'review' — the single-pass one, the result 'review'.
    ///
    #[test]
    fn settle_picks_reference() {
        let t = Thresholds::default();
        let same = compare(&bars(false), &bars(false), &t).verdict();
        for decision in [Decision::Incomplete, Decision::Error, Decision::Memory] {
            let note = FrameNote::new().settle(decision);
            assert_eq!(note.reference, Frame::Bands, "{decision:?}");
            assert!(note.single_incomplete);
            assert_eq!(note.arbiter, Some(decision));
            assert_eq!(note.verdict(same), Verdict::Bands);
        }
        for decision in [Decision::Intact, Decision::NoBands] {
            let note = FrameNote::new().settle(decision);
            assert_eq!(note.reference, Frame::Single, "{decision:?}");
            assert!(!note.single_incomplete);
            assert_eq!(note.verdict(same), Verdict::Match);
        }
        let note = FrameNote::new().settle(Decision::Unexplained);
        assert_eq!(note.reference, Frame::Single);
        assert_eq!(note.verdict(same), Verdict::Review);
    }

    /// Estimate of the stand memory (S2): the arbiter bands — only if the single-pass one is within
    /// the gs budget (the difference is the planes of the side); a render in the gs mode — one more
    /// raster of the side.
    #[test]
    fn stand_bytes_follows_arbiter_and_gs_mode() {
        let r = bars(false);
        let ours = |by_standard| Ours {
            rendered: &r,
            smooth: None,
            by_standard,
            cid_font: None,
            symbol_fonts: Vec::new(),
        };
        let single = Recipe::new(Device::Tiffsep, 600).with_frame(Frame::Single);
        let plates = r.area();
        let with = stand_bytes(&single, &ours(0), u64::MAX, 0);
        let over = stand_bytes(&single, &ours(0), 0, 0);
        assert_eq!(with - over, plates);
        assert_eq!(stand_bytes(&single, &ours(1), u64::MAX, 0) - with, plates);
        // The process memory is greater than the raster of the side (one plate, without composite
        // and mask) — instead of it; smaller — not counted.
        let side = plates;
        assert_eq!(stand_bytes(&single, &ours(0), 0, side + 7) - over, 7);
        assert_eq!(stand_bytes(&single, &ours(0), 0, side - 7), over);
        // The `tiffsep` reference — with a composite of 4 B/px, `psdcmyk16` has no composite.
        let psd = Recipe {
            device: Device::Psdcmyk16,
            ..single.clone()
        };
        assert_eq!(
            stand_bytes(&single, &ours(0), 0, 0) - stand_bytes(&psd, &ours(0), 0, 0),
            4 * plates
        );
    }

    #[test]
    fn suspicious_on_real_ink_or_plates() {
        let t = Thresholds::default();
        assert!(!suspicious(&compare(&bars(false), &bars(false), &t)));
        // The bands of the right half are thicker: 6 % more colourant — the mark 'colourant'.
        assert!(suspicious(&compare(&bars(true), &bars(false), &t)));
        // A shift of a whole band (far from the raster edge): the colourant is the same, there are
        // no real pixels — not a sign.
        let at = |from: usize| {
            let mut r = bars(false);
            r.plates[0].ink = Samples::U8(
                (0..64 * 64)
                    .map(|i| {
                        if (from..from + 4).contains(&(i % 8)) && i % 64 < 56 {
                            200
                        } else {
                            0
                        }
                    })
                    .collect(),
            );
            r
        };
        assert!(!suspicious(&compare(&at(3), &at(2), &t)));
        let mut lost = bars(false);
        lost.plates[0].ink = Samples::U8(vec![0; 64 * 64]);
        assert!(suspicious(&compare(&lost, &bars(false), &t)));
        let mut extra = bars(false);
        extra.plates.push(Plane {
            name: b"Die".to_vec(),
            ink: Samples::U8(vec![0; 64 * 64]),
        });
        assert!(suspicious(&compare(&extra, &bars(false), &t)));
    }
}
