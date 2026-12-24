//! The stand by bands: the reference is read by rows while the side streams its passes
//! into its comparators; a re-comparison renders the page again (E5).
//!
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::{
    DpiResult, FrameNote, Outcome, Page, Plan, Times, reference_key, sampled, standard, suspicious,
};
use crate::arbiter::{Arbitration, Decision, FLATTER};
use crate::classes::stream::{self as cmp, Comparator, Head, RowSource, Rows, StreamError};
use crate::classes::{UnitResults, Verdict};
use crate::fonts::CidFont;
use crate::read::{ReadError, ReadErrorKind};
use crate::side::{Mode, Refusal, RefusalKind, Side, Sink, Stop, Stopped, StreamEnd};
use crate::{
    Band, Bits, Device, Error, Frame, Input, Mix, PageRows, Recipe, RefError, Samples, Thresholds,
    check_bound, check_rows, fetch_rows,
};

/// Rows of one reference read of a comparator: `n` of E6 (the measurement found no better one).
pub const BAND: u32 = 64;

/// `--spool-max` by default, bytes (E7).
pub const SPOOL_MAX: u64 = 32_000_000_000;

/// Settings of the stand by bands from the stand keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stream {
    /// `--whole`: whole pages, not bands.
    pub whole: bool,
    /// `--side-memory`, bytes: `held` of E6 and the reference readers' share.
    pub side_memory: u64,
    /// `--spool-max`, bytes per process (E7).
    pub spool_max: u64,
    /// `--rebuild`: no entry counts as read from the cache (E4 item 2).
    pub rebuild: bool,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            whole: false,
            side_memory: crate::cli::SIDE_MEMORY,
            spool_max: SPOOL_MAX,
            rebuild: false,
        }
    }
}

/// The stream serves a task of frame `single` (E1): `tiffsep` or `psdcmyk16` at `aa` 1,
/// without `--whole`, a side that streams or `ref`.
pub(super) fn serves(stream: &Stream, side: Option<&dyn Side>, recipe: &Recipe) -> bool {
    let device = matches!(recipe.device, Device::Tiffsep | Device::Psdcmyk16);
    !stream.whole && device && recipe.aa == 1 && side.is_none_or(|s| s.streams(recipe))
}

/// Settings of one task.
struct Ctx<'a> {
    stream: &'a Stream,
    /// Spool folder of the task (E7).
    spool_dir: PathBuf,
    /// Spool bytes of the task, split among the comparators running at once.
    spool_max: u64,
}

/// The task's scratch folder: removed with the task, on error too (E7).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A result without a comparison.
enum Early {
    /// No reference: code and complaint.
    No(&'static str, bool),
    /// No reference: code only (`stand.limit`, `stand.spool`, `gs.unreadable`).
    Code(&'static str),
    Refused(Refusal),
}

impl Early {
    fn apply(self, result: &mut DpiResult) {
        match self {
            Self::No(code, complaint) => {
                result.outcome = Outcome::NoReference(code);
                result.complaint = Some(complaint);
            }
            Self::Code(code) => result.outcome = Outcome::NoReference(code),
            Self::Refused(refusal) => result.outcome = Outcome::Refused(refusal),
        }
    }
}

fn refused(reason: &str, detail: impl Into<String>) -> Early {
    Early::Refused(Refusal {
        kind: RefusalKind::Failed,
        reason: reason.to_string(),
        detail: detail.into(),
    })
}

/// A reference read by rows.
struct Ref<S = PageRows> {
    rows: S,
    /// Read from the cache: its entry existed before `fetch_rows` (E4 item 2).
    cached: bool,
    /// Set by a failed read: a failure maps by the reader that failed (E4 item 2).
    failed: Rc<Cell<bool>>,
}

impl<S> Ref<S> {
    fn new(rows: S, cached: bool) -> Self {
        Ref {
            rows,
            cached,
            failed: Rc::default(),
        }
    }

    fn tag(&self) -> Tag {
        Tag {
            cached: self.cached,
            failed: Rc::clone(&self.failed),
        }
    }
}

impl<S: RowSource> RowSource for Ref<S> {
    fn width(&self) -> u32 {
        self.rows.width()
    }

    fn height(&self) -> u32 {
        self.rows.height()
    }

    fn bits(&self) -> Bits {
        self.rows.bits()
    }

    fn names(&self) -> Vec<Vec<u8>> {
        self.rows.names()
    }

    fn has_composite(&self) -> bool {
        self.rows.has_composite()
    }

    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        let read = self.rows.read(y, n, band);
        if read.is_err() {
            self.failed.set(true);
        }
        read
    }
}

/// A reader of a source: its `cached` and whether a read of it failed.
#[derive(Clone)]
struct Tag {
    cached: bool,
    failed: Rc<Cell<bool>>,
}

/// `cached` of the reader whose read failed; with none noted, of all readers.
fn origin(tags: &[Tag]) -> bool {
    match tags.iter().find(|t| t.failed.get()) {
        Some(t) => t.cached,
        None => tags.iter().all(|t| t.cached),
    }
}

impl Ref {
    /// Reader bytes of E6: `PageRows::bound()` + n × `row_bytes()`.
    fn readers(&self) -> u64 {
        self.rows
            .bound()
            .saturating_add(u64::from(BAND).saturating_mul(self.rows.row_bytes()))
    }
}

struct Found {
    r: Ref,
    complaint: bool,
    peak: u64,
    incomplete: bool,
}

enum Got {
    Ref(Box<Found>),
    No(&'static str, bool),
}

/// The reference of `recipe` by rows; `max_bytes` = `--stand-memory` − `--side-memory`.
fn get(
    plan: &Plan<'_>,
    ctx: &Ctx<'_>,
    at: (&Input, u32),
    recipe: &Recipe,
    composite: bool,
    times: &mut Times,
) -> Result<Got, Error> {
    let (input, page) = at;
    let cache = plan.cache;
    let cached =
        !ctx.stream.rebuild && !cache.no_cache() && cache.entry_dir(input, page, recipe).is_dir();
    let max = cache.stand_memory().saturating_sub(ctx.stream.side_memory);
    let started = Instant::now();
    let got = fetch_rows(cache, input, page, recipe, composite, max);
    times.reference += started.elapsed();
    match got {
        Ok(found) => Ok(Got::Ref(Box::new(Found {
            r: Ref::new(found.rows, cached),
            complaint: found.complaint,
            peak: found.peak,
            incomplete: found.incomplete,
        }))),
        Err(RefError::NoReference { code, complaint }) => Ok(Got::No(code, complaint)),
        Err(RefError::Cache(error)) => Err(error),
    }
}

/// A failed reference read: over the readers' budget `stand.limit`; the error `cache` on an
/// entry read from the cache, else `gs.unreadable` (E4 item 2).
fn read_failed(error: &ReadError, cached: bool) -> Result<Early, Error> {
    match error.kind {
        ReadErrorKind::Limit => Ok(Early::Code("stand.limit")),
        _ if cached => Err(Error::new(
            "cache",
            format!("reference rows: {}", error.message),
        )),
        _ => Ok(Early::Code("gs.unreadable")),
    }
}

/// A reference source of a stream.
struct Src<'a> {
    source: &'a mut dyn RowSource,
    /// Reader bytes of E6 (two readers for the mix source).
    readers: u64,
    /// Its readers (two for the mix source).
    tags: Vec<Tag>,
}

fn src(r: &mut Ref) -> Src<'_> {
    Src {
        readers: r.readers(),
        tags: vec![r.tag()],
        source: r,
    }
}

enum Why {
    /// The sum of E6 over `--stand-memory`.
    Limit,
    Stream(StreamError),
}

/// The stand's sink: the budget at the head (E6), then the rows into the comparators.
struct Feed<'b, 'a> {
    sources: Vec<Option<&'b mut (dyn RowSource + 'a)>>,
    readers: u64,
    /// `check_bound` of the check by bands before this stream (D8); 0 without it.
    check: u64,
    side_memory: u64,
    stand_memory: u64,
    thresholds: Thresholds,
    spool_dir: PathBuf,
    /// Spool bytes of each comparator.
    spool_max: u64,
    /// Drop the unnamed plates (free slots of a blank shared buffer, E3).
    drop_unnamed: bool,
    /// Plates kept when unnamed ones are dropped.
    keep: Option<Vec<usize>>,
    /// The head had unnamed plates.
    unnamed: bool,
    headed: bool,
    comparators: Vec<Comparator<&'b mut (dyn RowSource + 'a)>>,
    why: Option<Why>,
    /// Time inside the comparators.
    spent: Duration,
}

impl Feed<'_, '_> {
    fn fail(&mut self, why: Why) -> Result<(), Stop> {
        self.why.get_or_insert(why);
        Err(Stop)
    }
}

impl Sink for Feed<'_, '_> {
    fn head(&mut self, mut head: Head) -> Result<(), Stop> {
        if self.headed {
            return self.fail(Why::Stream(StreamError::Order("a second head".into())));
        }
        self.headed = true;
        self.unnamed = head.names.iter().any(Vec::is_empty);
        if self.drop_unnamed && self.unnamed {
            let keep: Vec<usize> = (0..head.names.len())
                .filter(|&k| head.names.get(k).is_some_and(|n| !n.is_empty()))
                .collect();
            head.names.retain(|n| !n.is_empty());
            self.keep = Some(keep);
        }
        let rss = crate::gs::rss(std::process::id()).unwrap_or(0);
        let bounds: u64 = self
            .sources
            .iter()
            .flatten()
            .map(|s| cmp::bound(&head, &Head::of(s), BAND, &self.thresholds))
            .fold(0, u64::saturating_add);
        let need = self
            .side_memory
            .max(rss)
            .saturating_add(bounds)
            .saturating_add(self.readers)
            .saturating_add(self.check);
        if need > self.stand_memory {
            return self.fail(Why::Limit);
        }
        let sources: Vec<_> = self.sources.iter_mut().filter_map(Option::take).collect();
        for source in sources {
            let options = cmp::Options {
                thresholds: self.thresholds.clone(),
                band: BAND,
                spool_dir: self.spool_dir.clone(),
                spool_max: self.spool_max,
            };
            self.comparators
                .push(Comparator::new(head.clone(), source, options));
        }
        Ok(())
    }

    fn rows(&mut self, y0: u32, rows: &Rows<'_>) -> Result<(), Stop> {
        if self.comparators.is_empty() {
            return self.fail(Why::Stream(StreamError::Order(
                "rows before the head".into(),
            )));
        }
        let kept: Vec<Samples>;
        let rows = match &self.keep {
            None => *rows,
            Some(keep) if keep.iter().enumerate().all(|(i, &k)| i == k) => Rows {
                plates: rows.plates.get(..keep.len()).unwrap_or_default(),
                ..*rows
            },
            Some(keep) => {
                kept = keep
                    .iter()
                    .filter_map(|&k| rows.plates.get(k).cloned())
                    .collect();
                Rows {
                    plates: &kept,
                    ..*rows
                }
            }
        };
        let started = Instant::now();
        let mut failed = None;
        for comparator in &mut self.comparators {
            if let Err(error) = comparator.push(y0, &rows) {
                failed = Some(error);
                break;
            }
        }
        self.spent += started.elapsed();
        match failed {
            Some(error) => self.fail(Why::Stream(error)),
            None => Ok(()),
        }
    }
}

/// Why a stream stopped, as a result or an error.
fn stopped(why: Why, cached: bool) -> Result<Early, Error> {
    match why {
        Why::Limit => Ok(Early::Code("stand.limit")),
        Why::Stream(StreamError::SpoolLimit(_)) => Ok(Early::Code("stand.spool")),
        Why::Stream(StreamError::Read(error)) => read_failed(&error, cached),
        Why::Stream(StreamError::Spool(message)) => Err(Error::new("spool", message)),
        Why::Stream(StreamError::Order(message)) => Ok(refused("side.order", message)),
    }
}

type Compared = (Vec<cmp::Streamed>, StreamEnd);

/// One side stream into a comparator per source (E4 item 3); `None` — no stream in `mode`.
/// A stream whose head had unnamed plates and whose shared buffer was blank is repeated
/// without them (E3).
fn compare(
    at: &Page<'_>,
    ctx: &Ctx<'_>,
    mode: Mode,
    repeat: bool,
    srcs: &mut [Src<'_>],
    check: u64,
    times: &mut Times,
) -> Result<Result<Option<Compared>, Early>, Error> {
    let tags: Vec<Tag> = srcs.iter().flat_map(|s| s.tags.iter().cloned()).collect();
    let readers = srcs.iter().map(|s| s.readers).fold(0, u64::saturating_add);
    let spool_max = ctx.spool_max / (srcs.len().max(1) as u64);
    let (mut drop_unnamed, mut repeat) = (false, repeat);
    loop {
        let mut feed = Feed {
            sources: srcs.iter_mut().map(|s| Some(&mut *s.source)).collect(),
            readers,
            check,
            side_memory: ctx.stream.side_memory,
            stand_memory: at.plan.cache.stand_memory(),
            thresholds: at.plan.thresholds.clone(),
            spool_dir: ctx.spool_dir.clone(),
            spool_max,
            drop_unnamed,
            keep: None,
            unnamed: false,
            headed: false,
            comparators: Vec::new(),
            why: None,
            spent: Duration::ZERO,
        };
        let started = Instant::now();
        let (out, rss) = sampled(|| {
            at.side
                .render_stream(at.input, at.page, at.recipe, mode, repeat, &mut feed)
        });
        let wall = started.elapsed();
        times.side_rss = times.side_rss.max(rss);
        let Feed {
            comparators,
            why,
            spent,
            unnamed,
            ..
        } = feed;
        times.side += wall.saturating_sub(spent);
        times.compare += spent;
        let end = match (out, why) {
            (None, _) => return Ok(Ok(None)),
            (Some(Err(Stopped::Refused(refusal))), _) => return Ok(Err(Early::Refused(refusal))),
            (Some(_), Some(why)) => return stopped(why, origin(&tags)).map(Err),
            (Some(Err(Stopped::Sink)), None) => {
                return Ok(Err(refused("side.order", "the stream stopped by itself")));
            }
            (Some(Ok(end)), None) => end,
        };
        if comparators.is_empty() {
            return Ok(Err(refused("side.order", "a stream without a head")));
        }
        if unnamed && !drop_unnamed && !end.shared_ink {
            (drop_unnamed, repeat) = (true, true);
            continue;
        }
        let started = Instant::now();
        let mut out = Vec::new();
        for comparator in comparators {
            match comparator.finish() {
                Ok(streamed) => out.push(streamed),
                Err(error) => {
                    times.compare += started.elapsed();
                    return stopped(Why::Stream(error), origin(&tags)).map(Err);
                }
            }
        }
        times.compare += started.elapsed();
        return Ok(Ok(Some((out, end))));
    }
}

/// A standard-mode stream against one source.
fn first(
    at: &Page<'_>,
    ctx: &Ctx<'_>,
    repeat: bool,
    src: Src<'_>,
    check: u64,
    times: &mut Times,
) -> Result<Result<(cmp::Streamed, StreamEnd), Early>, Error> {
    Ok(
        match compare(at, ctx, Mode::Standard, repeat, &mut [src], check, times)? {
            Ok(Some((streamed, end))) => match streamed.into_iter().next() {
                Some(streamed) => Ok((streamed, end)),
                None => Err(refused("side.order", "no comparator")),
            },
            Ok(None) => Err(refused("side.stream", "the side has no stream")),
            Err(early) => Err(early),
        },
    )
}

/// The reference of the result.
#[derive(Clone, Copy)]
enum Last {
    Single,
    Bands,
    Mix,
}

/// Sources of the reference of the result, kept for the gs mode.
struct Refs {
    single: Option<Ref>,
    bands: Option<Ref>,
    arbitration: Option<Arbitration>,
    last: Last,
}

impl Refs {
    /// `f` over the source of the reference of the result.
    fn with_last<T>(&mut self, f: impl FnOnce(&mut [Src<'_>]) -> T) -> Option<T> {
        match self.last {
            Last::Single => self.single.as_mut().map(|r| f(&mut [src(r)])),
            Last::Bands => self.bands.as_mut().map(|r| f(&mut [src(r)])),
            Last::Mix => {
                let (Some(s), Some(b), Some(check)) = (
                    self.single.as_mut(),
                    self.bands.as_mut(),
                    self.arbitration.as_ref(),
                ) else {
                    return None;
                };
                let readers = s.readers().saturating_add(b.readers());
                let tags = vec![s.tag(), b.tag()];
                let mut mix = Mix::new(s, b, check);
                Some(f(&mut [Src {
                    source: &mut mix,
                    readers,
                    tags,
                }]))
            }
        }
    }
}

struct Judged {
    note: FrameNote,
    complaint: bool,
    peak: u64,
    /// The comparison with the reference of the result.
    streamed: cmp::Streamed,
    /// End of the first stream (standard mode).
    end: StreamEnd,
    refs: Refs,
}

/// The lazy arbiter by streams (E4 items 1–5), as `judge` of the whole path: the reference
/// first, then the side's stream against it; bands, the check by bands and a second stream
/// against the mix source only after a suspicious first result.
fn judge(
    at: &Page<'_>,
    ctx: &Ctx<'_>,
    single: &Recipe,
    size: Option<(u32, u32)>,
    repeat: bool,
    times: &mut Times,
) -> Result<Result<Judged, Early>, Error> {
    let plan = at.plan;
    let place = (at.input, at.page);
    let bands = single.with_frame(Frame::Bands);
    let mut note = FrameNote::new();
    let mut peak = 0;
    note.over_budget = size.is_some_and(|(w, h)| single.gs_peak(w, h) > plan.cache.gs_memory());
    let found = match note.over_budget {
        true => None,
        false => match get(plan, ctx, place, single, true, times)? {
            Got::Ref(found) => {
                peak = found.peak;
                Some(found)
            }
            Got::No(code, complaint) => match Decision::after_single(code) {
                Some(decision) => {
                    plan.cache
                        .mark_failed(at.input, at.page, single, code, complaint)?;
                    note = note.settle(decision);
                    None
                }
                None => return Ok(Err(Early::No(code, complaint))),
            },
        },
    };
    let Some(found) = found else {
        note.reference = Frame::Bands;
        let mut other = match get(plan, ctx, place, &bands, true, times)? {
            Got::Ref(other) => other,
            Got::No(code, complaint) => return Ok(Err(Early::No(code, complaint))),
        };
        let (streamed, end) = match first(at, ctx, repeat, src(&mut other.r), 0, times)? {
            Ok(done) => done,
            Err(early) => return Ok(Err(early)),
        };
        return Ok(Ok(Judged {
            note,
            complaint: other.complaint,
            peak: peak.max(other.peak),
            streamed,
            end,
            refs: Refs {
                single: None,
                bands: Some(other.r),
                arbitration: None,
                last: Last::Bands,
            },
        }));
    };
    let (complaint, single_peak) = (found.complaint, peak);
    let single_only = move |note, streamed, end, r| Judged {
        note,
        complaint,
        peak: single_peak,
        streamed,
        end,
        refs: Refs {
            single: Some(r),
            bands: None,
            arbitration: None,
            last: Last::Single,
        },
    };
    let marked = found.incomplete;
    let mut one = found.r;
    // The single pass marked incomplete goes to the bands at once (the decision is made).
    let compared = match marked {
        true => None,
        false => {
            let (streamed, end) = match first(at, ctx, repeat, src(&mut one), 0, times)? {
                Ok(done) => done,
                Err(early) => return Ok(Err(early)),
            };
            if !suspicious(&streamed.results) {
                return Ok(Ok(single_only(note, streamed, end, one)));
            }
            Some((streamed, end))
        }
    };
    let mut other = match get(plan, ctx, place, &bands, true, times)? {
        Got::Ref(other) => other,
        Got::No(code, complaint) => match compared {
            Some((streamed, end)) => {
                let note = note.settle(Decision::NoBands);
                return Ok(Ok(single_only(note, streamed, end, one)));
            }
            None => return Ok(Err(Early::No(code, complaint))),
        },
    };
    peak = peak.max(other.peak);
    let started = Instant::now();
    let check = check_rows(&mut one, &mut other.r);
    times.reference += started.elapsed();
    let check = match check {
        Ok(check) => check,
        Err(error) => return read_failed(&error, origin(&[one.tag(), other.r.tag()])).map(Err),
    };
    let decision = match marked {
        true => Decision::Incomplete,
        false => check.decision(FLATTER),
    };
    note = note.settle(decision);
    if decision == Decision::Unexplained {
        // The side against the bands: `report.md` only.
        match first(at, ctx, true, src(&mut other.r), 0, times)? {
            Ok((streamed, _)) => note.side_bands = Some(streamed.results.verdict()),
            Err(early) => return Ok(Err(early)),
        }
    }
    if note.reference == Frame::Single
        && let Some((streamed, end)) = compared
    {
        return Ok(Ok(single_only(note, streamed, end, one)));
    }
    if !marked {
        plan.cache.mark_incomplete(at.input, at.page, single)?;
    }
    // The reference by plates: intact plates of the single pass, the rest of the bands.
    let held = check_bound(&one.rows, &other.r.rows);
    let readers = one.readers().saturating_add(other.r.readers());
    let tags = vec![one.tag(), other.r.tag()];
    let (streamed, end, replaced) = {
        let mut mix = Mix::new(&mut one, &mut other.r, &check);
        let replaced = mix.replaced();
        let source = Src {
            source: &mut mix,
            readers,
            tags,
        };
        match first(at, ctx, repeat || !marked, source, held, times)? {
            Ok((streamed, end)) => (streamed, end, replaced),
            Err(early) => return Ok(Err(early)),
        }
    };
    note.plates_single = replaced;
    let end = match compared {
        Some((_, first_end)) => first_end,
        None => end,
    };
    Ok(Ok(Judged {
        note,
        complaint: other.complaint,
        peak,
        streamed,
        end,
        refs: Refs {
            single: Some(one),
            bands: Some(other.r),
            arbitration: Some(check),
            last: Last::Mix,
        },
    }))
}

/// The gs mode by a stream against the reference of the result, verdict only (E4 item 6).
fn gs_mode(
    at: &Page<'_>,
    ctx: &Ctx<'_>,
    by_standard: u64,
    compared: &UnitResults,
    refs: &mut Refs,
    times: &mut Times,
) -> Result<Result<Option<Verdict>, Early>, Error> {
    if by_standard == 0 || !matches!(compared.verdict(), Verdict::Divergence | Verdict::Tolerance) {
        return Ok(Ok(None));
    }
    let out = refs.with_last(|srcs| compare(at, ctx, Mode::Gs, true, srcs, 0, times));
    Ok(match out.transpose()? {
        None | Some(Ok(None)) => Ok(None),
        Some(Ok(Some((streamed, _)))) => Ok(streamed.first().map(|s| s.results.verdict())),
        Some(Err(Early::Refused(refusal))) => Ok(Some(match refusal.kind {
            RefusalKind::NotReady => Verdict::NotReady,
            RefusalKind::Failed => Verdict::SideRefusal,
        })),
        Some(Err(early)) => Err(early),
    })
}

/// The twin under the arbiter with its own streams (E4 item 6); `Err(code)` — no twin.
#[allow(clippy::too_many_arguments)]
fn twin(
    at: &Page<'_>,
    ctx: &Ctx<'_>,
    media: Option<crate::Media>,
    cid_font: Option<CidFont>,
    symbol_fonts: Vec<crate::fonts::SymbolFont>,
    size: Option<(u32, u32)>,
    by_standard: u64,
    times: &mut Times,
) -> Result<Result<Result<Verdict, &'static str>, Early>, Error> {
    let mut twin = at.recipe.clone();
    twin.media = media;
    twin.cid_font = cid_font;
    twin.symbol_fonts = symbol_fonts;
    let twin = twin.with_frame(Frame::Single);
    let judged = match judge(at, ctx, &twin, size, true, times)? {
        Ok(judged) => judged,
        Err(Early::No(code, _)) => return Ok(Ok(Err(code))),
        Err(early) => return Ok(Err(early)),
    };
    times.gs_rss = times.gs_rss.max(judged.peak);
    let mut refs = judged.refs;
    let compared = judged.streamed.results;
    let gs = match gs_mode(at, ctx, by_standard, &compared, &mut refs, times)? {
        Ok(gs) => gs,
        Err(early) => return Ok(Err(early)),
    };
    let verdict = standard(&compared, by_standard, gs);
    Ok(Ok(Ok(judged.note.verdict(verdict))))
}

/// A task of frame `single` by streams (E4); `result` as `job_single` builds it.
#[allow(clippy::too_many_arguments)]
pub(super) fn job(
    plan: &Plan<'_>,
    stream: &Stream,
    spool_max: u64,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    size: Option<(u32, u32)>,
    mut result: DpiResult,
) -> Result<DpiResult, Error> {
    let single = recipe.with_frame(Frame::Single);
    let scratch = Scratch(plan.cache.scratch()?);
    let ctx = Ctx {
        stream,
        spool_dir: scratch.0.clone(),
        spool_max,
    };
    let Some(side) = plan.side else {
        built(plan, &ctx, (input, page), &single, size, &mut result)?;
        return Ok(result);
    };
    let at = Page {
        plan,
        side,
        input,
        page,
        recipe,
    };
    let judged = match judge(&at, &ctx, &single, size, false, &mut result.times)? {
        Ok(judged) => judged,
        Err(early) => {
            early.apply(&mut result);
            return Ok(result);
        }
    };
    let Judged {
        note,
        complaint,
        peak,
        streamed,
        end,
        mut refs,
    } = judged;
    let gate = end.by_standard;
    result.by_standard = gate.count;
    result.substituted = gate.substituted;
    result.cid_fonts = gate.cid_fonts;
    result.symbol_fonts = gate
        .symbol_fonts
        .iter()
        .map(|f| f.name().to_string())
        .collect();
    result.gate = gate.kinds;
    result.key = reference_key(&single, note);
    result.complaint = Some(complaint);
    result.times.gs_rss = peak;
    result.frame = Some(note);
    let compared = streamed.results;
    // Windows from the final comparator (P4b D7).
    result.windows = streamed.windows;
    result.gs_mode = match gs_mode(
        &at,
        &ctx,
        gate.count,
        &compared,
        &mut refs,
        &mut result.times,
    )? {
        Ok(gs) => gs,
        Err(early) => {
            early.apply(&mut result);
            return Ok(result);
        }
    };
    let unequal = standard(&compared, gate.count, result.gs_mode) != Verdict::Match;
    drop(refs);
    if unequal {
        let media = side.gs_media(input, page, recipe);
        let cid = gate.cid_font.map(CidFont::new);
        let symbol = match recipe.fonts {
            true => gate.symbol_fonts,
            false => Vec::new(),
        };
        if media.is_some() || cid.is_some() || !symbol.is_empty() {
            result.twin_cid = cid.is_some();
            result.twin_symbol = !symbol.is_empty();
            let twin = twin(
                &at,
                &ctx,
                media,
                cid,
                symbol,
                size,
                gate.count,
                &mut result.times,
            )?;
            match twin {
                Ok(Ok(verdict)) => result.twin = Some(verdict),
                Ok(Err(code)) => result.twin_refusal = Some(code),
                Err(early) => {
                    early.apply(&mut result);
                    return Ok(result);
                }
            }
        }
    }
    result.outcome = Outcome::Compared(compared);
    drop(scratch);
    Ok(result)
}

/// `ref` by rows (E4 item 7): hashes of the reference of the result by one pass over its
/// rows, equal to `built` of the whole path.
fn built(
    plan: &Plan<'_>,
    ctx: &Ctx<'_>,
    place: (&Input, u32),
    single: &Recipe,
    size: Option<(u32, u32)>,
    result: &mut DpiResult,
) -> Result<(), Error> {
    let (input, page) = place;
    let times = &mut result.times;
    let mut note = FrameNote::new();
    let mut peak = 0;
    note.over_budget = size.is_some_and(|(w, h)| single.gs_peak(w, h) > plan.cache.gs_memory());
    let found = match note.over_budget {
        true => None,
        false => match get(plan, ctx, place, single, false, times)? {
            // The mark of the cache: without a side the reference is the bands.
            Got::Ref(found) if found.incomplete => {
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
                None => {
                    Early::No(code, complaint).apply(result);
                    return Ok(());
                }
            },
        },
    };
    let mut found = match found {
        Some(found) => found,
        None => {
            note.reference = Frame::Bands;
            match get(
                plan,
                ctx,
                place,
                &single.with_frame(Frame::Bands),
                false,
                times,
            )? {
                Got::Ref(found) => {
                    peak = peak.max(found.peak);
                    found
                }
                Got::No(code, complaint) => {
                    Early::No(code, complaint).apply(result);
                    return Ok(());
                }
            }
        }
    };
    let started = Instant::now();
    let hashes = found.r.rows.hashes(BAND);
    times.reference += started.elapsed();
    let (hashes, _) = match hashes {
        Ok(hashes) => hashes,
        Err(error) => {
            read_failed(&error, found.r.cached)?.apply(result);
            return Ok(());
        }
    };
    let rows = &found.r.rows;
    result.key = reference_key(single, note);
    result.complaint = Some(found.complaint);
    result.times.gs_rss = peak;
    result.frame = Some(note);
    result.outcome = Outcome::Built {
        size: (rows.width(), rows.height()),
        bits: rows.bits(),
        planes: rows.names().map(<[u8]>::to_vec).zip(hashes).collect(),
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::stream::RenderedRows;
    use crate::classes::stream::tests::page8;

    /// A reader whose reads past row `.1` fail.
    struct Broken<'a>(RenderedRows<'a>, u32);

    impl RowSource for Broken<'_> {
        fn width(&self) -> u32 {
            self.0.width()
        }

        fn height(&self) -> u32 {
            self.0.height()
        }

        fn bits(&self) -> Bits {
            self.0.bits()
        }

        fn names(&self) -> Vec<Vec<u8>> {
            self.0.names()
        }

        fn has_composite(&self) -> bool {
            self.0.has_composite()
        }

        fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
            if y + n > self.1 {
                return Err(ReadError {
                    kind: ReadErrorKind::Unreadable,
                    message: "test: broken strip".into(),
                });
            }
            self.0.read(y, n, band)
        }
    }

    /// E4 item 2 with two entries of different origin (the check by bands): a failed read
    /// maps by the entry that failed, the error `cache` for a cached one, else
    /// `gs.unreadable`.
    #[test]
    fn failed_read_maps_by_its_entry() {
        let page = page8(16, 16, |x, y| (x * 7 + y) as u8);
        for broken_cached in [true, false] {
            let mut single = Ref::new(RenderedRows(&page), !broken_cached);
            let mut bands = Ref::new(Broken(RenderedRows(&page), 8), broken_cached);
            let Err(error) = check_rows(&mut single, &mut bands) else {
                panic!("the broken entry must fail the check");
            };
            let got = read_failed(&error, origin(&[single.tag(), bands.tag()]));
            match broken_cached {
                true => assert!(matches!(got, Err(Error { code: "cache", .. }))),
                false => assert!(matches!(got, Ok(Early::Code("gs.unreadable")))),
            }
        }
    }
}
