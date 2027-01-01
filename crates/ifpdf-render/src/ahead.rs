//! The walks of an image draw's per-span rows ([`Placement::row_spans`]) run ahead on workers, and
//! the calling thread replays them, in their order, into its own paints.
//!
//!
//!
//!
//!
//! A worker walks the rows `j0..j1` of a draw over its held area at the work left at the draw's
//! start, in chunks of consecutive rows, and records each row's paints and result ([`Rec`]). The
//! calling thread takes a row's record only where it is ready and its result is `Ok(done)` with
//! `done` within the work left at this row: `row_spans` reads that remainder only to give
//! `Limit work`, the work only grows and a skew's work counts all its samples, so such a row's
//! live walk stops nowhere and paints what the record holds. Any other row walks live, as before,
//! with no wait. Workers touch no `Device`.
//!
//! The pool's other kind of work is the colour of image rows. On the fill list and under a window
//! the row palettes of an upright or quarter-turned draw are built ahead, each worker converting
//! through its own fork of the draw's converter, where the draw's rows are in memory, it has
//! [`colors`]' floor of samples, and its space converts by built links alone (no tint function, no
//! Lab). There the calling thread waits for a chunk in work. Where the row goes as one command of
//! the compositor, the worker also makes the ink records of its entries and its index in paint
//! order.
//!
//! A `Skew` draw under the compositor whose rows are in memory goes ahead the same way, in blocks
//! of rows (`crate::image::skew`): a worker makes the walks, the colours, the inks and the marks of
//! a block, and the calling thread records it as one command. Where the draw's space has no fork,
//! or its rows are not in memory, it sends the walks instead.
//!
//! A mesh sends the pixels of its batches.
//!
//! A draw sends tickets of one kind: walks, row colours, blocks or mesh pixels. The paints, their
//! charges and the commands stay on the calling thread, in content order, for each kind.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use ifpdf_raster::PixelRect;
use ifpdf_raster::image::{Orientation, Placement};

use crate::device::Device;

pub(crate) mod colors;

/// The rows of a chunk on the one-band target without a window (at most 64).
const CHUNK_ROWS: u32 = 16;
/// The records of a chunk, at most, on the one-band target without a window.
const CHUNK_BYTES: u64 = 1 << 20;
/// The records ahead of the calling thread per draw, at most, on the one-band target without a
/// window: the fill list's window size.
const WINDOW: u64 = 4 << 20;
/// The least reservation of a chunk: a chunk reserves twice the largest chunk of its draw so far,
/// within this and the chunk cap.
const RESERVE_MIN: u64 = 64 << 10;
/// G's floor in production (D4): the least measure of a draw that goes ahead. On b5-01's quick
/// call every draw under it lost time with G (the largest such measure 68 040), every draw over
/// it gained (the smallest 224 432); the bin edge between them.
///
const FLOOR: u64 = 1 << 17;
/// The rows of a chunk on the fill list and under a window.
const NEW_ROWS: u32 = 8;
/// The chunk cap there: 8 × (512 KiB + `size_of::<Rec>()`) stays under it, so 8 rows of up to
/// 512 KiB as counted stay whole.
const NEW_CAP: u64 = 5 << 20;
/// A draw's records and reservations there, at most.
const NEW_WINDOW: u64 = 32 << 20;

/// The parameters of a draw's rows ahead: the target's ([`Params::BAND`], [`Params::NEW`]); an
/// in-crate test may set its floor, rows and `wait` over them on the carrier (`device::AHEAD`).
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Params {
    /// G's floor: the least measure (the rows a draw walks times its held area's width) of a draw
    /// that goes ahead.
    pub(crate) floor: u64,
    /// The rows of a chunk.
    pub(crate) rows: u32,
    /// A draw's records and reservations, at most.
    pub(crate) window: u64,
    /// A chunk's records, at most (the chunk cap); never over `window`, so an empty window always
    /// takes a chunk's reservation.
    pub(crate) cap: u64,
    /// Whether a chunk's reservation grows, to at most the chunk cap and within the window, where
    /// a row's record would pass it.
    pub(crate) grow: bool,
    /// Test only: [`Replay::take`] waits for its row's chunk; false in production.
    pub(crate) wait: bool,
    /// Test only: a worker of a draw's row colours panics at this row.
    #[cfg(test)]
    pub(crate) fault: Option<u32>,
    /// Test only: the most paints of a block of turned rows.
    #[cfg(test)]
    pub(crate) bound: Option<usize>,
    /// Test only: the most bytes of a batch of mesh pixels.
    #[cfg(test)]
    pub(crate) batch: Option<u64>,
}

impl Params {
    /// The one-band target without a window.
    pub(crate) const BAND: Params = Params {
        floor: FLOOR,
        rows: CHUNK_ROWS,
        window: WINDOW,
        cap: CHUNK_BYTES,
        grow: false,
        wait: false,
        #[cfg(test)]
        fault: None,
        #[cfg(test)]
        bound: None,
        #[cfg(test)]
        batch: None,
    };
    /// The fill list and the targets under a window.
    pub(crate) const NEW: Params = Params {
        floor: FLOOR,
        rows: NEW_ROWS,
        window: NEW_WINDOW,
        cap: NEW_CAP,
        grow: true,
        wait: false,
        #[cfg(test)]
        fault: None,
        #[cfg(test)]
        bound: None,
        #[cfg(test)]
        batch: None,
    };
    /// G's floor 0, chunks of 2 rows, no wait; only these three are read ([`Params::over`]).
    #[cfg(test)]
    pub(crate) const TEST: Params = Params {
        floor: 0,
        rows: 2,
        wait: false,
        ..Params::BAND
    };

    /// `self`'s floor, rows and `wait` over `target`'s window, chunk cap and growth.
    fn over(self, target: Params) -> Params {
        Params {
            floor: self.floor,
            rows: self.rows,
            wait: self.wait,
            #[cfg(test)]
            fault: self.fault,
            #[cfg(test)]
            bound: self.bound,
            #[cfg(test)]
            batch: self.batch,
            ..target
        }
    }
}

/// The counters of one call (D4), which the call adds at its end to its carrier
/// (`device::AHEAD_COUNTS`) on the calling thread.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counts {
    /// The draws sent ahead, by orientation: `Portrait`, `Landscape`, `Skew`.
    pub(crate) sent: [u64; 3],
    /// The rows replayed from a record.
    pub(crate) replayed: u64,
    /// The rows replayed from a record under the compositor, among `replayed`.
    pub(crate) composed: u64,
    /// The rows the workers met past their chunk's reservation, which walk live.
    pub(crate) past: u64,
    /// The most bytes a chunk's records reached over its reservation while built.
    pub(crate) over: u64,
    /// The image rows whose colours came from a worker, and the rows of the `/Interpolate`
    /// filter that did.
    pub(crate) colors: u64,
    /// The blocks of turned rows the calling thread took from a worker and used.
    pub(crate) blocks: u64,
    /// The pieces of mesh batches that workers computed, and those they left to the calling thread
    /// at an event.
    pub(crate) pieces: [u64; 2],
    /// The live bytes at the last look for room ([`room`]).
    pub(crate) live: u64,
}

impl Counts {
    pub(crate) const ZERO: Counts = Counts {
        sent: [0; 3],
        replayed: 0,
        composed: 0,
        past: 0,
        over: 0,
        colors: 0,
        blocks: 0,
        pieces: [0; 2],
        live: 0,
    };

    fn add(self, other: Counts) -> Counts {
        let mut sent = self.sent;
        for (a, b) in sent.iter_mut().zip(other.sent) {
            *a = a.saturating_add(b);
        }
        Counts {
            sent,
            replayed: self.replayed.saturating_add(other.replayed),
            composed: self.composed.saturating_add(other.composed),
            past: self.past.saturating_add(other.past),
            over: self.over.max(other.over),
            colors: self.colors.saturating_add(other.colors),
            blocks: self.blocks.saturating_add(other.blocks),
            pieces: [
                self.pieces[0].saturating_add(other.pieces[0]),
                self.pieces[1].saturating_add(other.pieces[1]),
            ],
            live: self.live.max(other.live),
        }
    }
}

/// One paint of [`Placement::row_spans`]: `(y, x0, x1, i)`.
type Paint = (i32, i32, i32, u32);

/// A row's paints and result as [`Placement::row_spans`] gives them over the draw's held area at
/// the work left at the draw's start.
pub(crate) struct Rec {
    paints: Vec<Paint>,
    result: Result<u64, ifpdf_raster::Error>,
}

impl Rec {
    /// The record's bytes, as the window counts them.
    fn bytes(&self) -> u64 {
        let paints = (self.paints.capacity() as u64).saturating_mul(size_of::<Paint>() as u64);
        paints.saturating_add(size_of::<Rec>() as u64)
    }
}

/// The paints and result of `placement.row_spans(j, vis, left, paint)`: replayed from `rec` where
/// it is given with an `Ok` result, else walked live.
pub(crate) fn spans(
    placement: &Placement,
    rec: Option<&Rec>,
    j: u32,
    vis: &PixelRect,
    left: u64,
    mut paint: impl FnMut(i32, i32, i32, u32),
) -> Result<u64, ifpdf_raster::Error> {
    match rec.map(|rec| (rec, rec.result)) {
        Some((rec, Ok(done))) => {
            for &(y, x0, x1, i) in &rec.paints {
                paint(y, x0, x1, i);
            }
            Ok(done)
        }
        _ => placement.row_spans(j, vis, left, paint),
    }
}

/// A draw's rows ahead, if it goes ahead: a target with workers, rows to walk, on a target other
/// than the one-band one without a window a `Skew` draw, a measure at G's floor at least, and the
/// room under `limits.memory` above the live bytes. The room is the most G holds for the draw, so
/// that the records, which enter no limit check, move no refusal: the window and one chunk cap a
/// worker, `params.window + workers × params.cap` (on the one-band target without a window 4 MiB +
/// `workers` × 1 MiB). The caller checks the draw's own exclusions (a row command, a Flate restart
/// index).
///
pub(crate) fn start(
    dev: &mut Device<'_>,
    placement: &Placement,
    held: PixelRect,
    (j0, j1): (u32, u32),
) -> Option<Replay> {
    let workers = dev.ahead_workers();
    if workers == 0 || j0 >= j1 || held.is_empty() {
        return None;
    }
    //
    //
    let band = dev.ahead_band();
    if !band && placement.orientation != Orientation::Skew {
        return None;
    }
    let params = dev.ahead.params(band);
    if !reaches(params, held, (j0, j1)) {
        return None;
    }
    // The room is the most G holds, the window and one chunk cap a worker.
    let need = (params.window).saturating_add((workers as u64).saturating_mul(params.cap));
    if !room(dev, need) {
        return None;
    }
    let left = dev.limits.work.saturating_sub(dev.spent.work);
    let draw = Arc::new(Draw::new(
        placement.clone(),
        held,
        left,
        (j0, j1),
        params,
        dev.cancel.clone(),
    ));
    let call = &mut dev.ahead;
    let [portrait, landscape, skew] = &mut call.counts.sent;
    let sent = match placement.orientation {
        Orientation::Portrait => portrait,
        Orientation::Landscape => landscape,
        Orientation::Skew => skew,
    };
    *sent = sent.saturating_add(1);
    call.send(&draw, workers);
    Some(Replay::new(draw))
}

/// Whether a draw's measure, its rows times its held area's width, is at G's floor at least (D4).
fn reaches(params: Params, held: PixelRect, (j0, j1): (u32, u32)) -> bool {
    let width = u64::try_from(i64::from(held.x1) - i64::from(held.x0)).unwrap_or(0);
    u64::from(j1.saturating_sub(j0)).saturating_mul(width) >= params.floor
}

/// Whether the rows of a turned draw under the compositor may go ahead in blocks: a target with
/// workers other than the one-band one without a window, a measure at G's floor.
pub(crate) fn in_blocks(dev: &Device<'_>, held: PixelRect, rows: (u32, u32)) -> bool {
    dev.ahead_workers() > 0 && !dev.ahead_band() && reaches(dev.ahead.block(), held, rows)
}

/// Whether `limits.memory` leaves `need` bytes above the live ones: what a draw's workers hold
/// enters no limit check, so with this room it moves no refusal.
fn room(dev: &mut Device<'_>, need: u64) -> bool {
    let live = dev.memory_now().saturating_add(dev.images.held);
    dev.ahead.counts.live = live;
    dev.limits.memory.saturating_sub(live) >= need
}

/// The end of a draw's rows ahead: its records freed, its workers' chunks dropped, its replays
/// counted, among `composed` too where its rows went under the compositor.
pub(crate) fn end(dev: &mut Device<'_>, replay: Option<Replay>, composed: bool) {
    if let Some(replay) = replay {
        let counts = &mut dev.ahead.counts;
        counts.replayed = counts.replayed.saturating_add(replay.replayed);
        if composed {
            counts.composed = counts.composed.saturating_add(replay.replayed);
        }
    }
}

/// G of one call (D4): a test's parameters and the counters, and its workers, made at the call's
/// first draw that goes ahead, parked between draws, stopped and joined at the call's end.
pub(crate) struct Call {
    /// A test's floor, rows and `wait` over the target's values; `None` in production.
    test: Option<Params>,
    pub(crate) counts: Counts,
    pool: Option<Pool>,
}

impl Call {
    pub(crate) fn new(test: Option<Params>) -> Call {
        Call {
            test,
            counts: Counts::ZERO,
            pool: None,
        }
    }

    //
    //
    fn params(&self, band: bool) -> Params {
        let target = match band {
            true => Params::BAND,
            false => Params::NEW,
        };
        self.over(target)
    }

    /// The parameters of a draw's blocks of turned rows.
    pub(crate) fn block(&self) -> Params {
        self.over(Params::BLOCK)
    }

    /// A test's floor, rows and `wait` over `target`'s; `target` in production.
    fn over(&self, target: Params) -> Params {
        self.test.map_or(target, |test| test.over(target))
    }

    /// `draw`'s tickets to the workers, one per chunk but one (the calling thread has work of its
    /// own meanwhile), at least one and at most one per worker; as many workers are woken. The
    /// `workers` are made first if none are.
    fn send<J: Job + 'static>(&mut self, draw: &Arc<J>, workers: usize) {
        let pool = self.pool.get_or_insert_with(|| Pool::new(workers));
        let tickets = pool
            .threads
            .len()
            .min(draw.chunks().saturating_sub(1).max(1));
        let draw: Arc<dyn Job> = Arc::<J>::clone(draw);
        let mut jobs = lock(&pool.queue.jobs);
        jobs.draws.extend(std::iter::repeat_n(draw, tickets));
        drop(jobs);
        for _ in 0..tickets {
            pool.queue.ready.notify_one();
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.take() {
            // The workers joined: every chunk they walked is counted.
            let queue = pool.close();
            let counts = &mut self.counts;
            counts.past = counts
                .past
                .saturating_add(queue.past.load(Ordering::Relaxed));
            counts.over = counts.over.max(queue.over.load(Ordering::Relaxed));
        }
        let counts = self.counts;
        crate::device::AHEAD_COUNTS.with(|carrier| carrier.set(carrier.get().add(counts)));
    }
}

/// The workers of a call and their queue of draws.
struct Pool {
    queue: Arc<Queue>,
    threads: Vec<JoinHandle<()>>,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Jobs>,
    ready: Condvar,
    /// The call's [`Counts::past`] and [`Counts::over`], from its workers.
    past: AtomicU64,
    over: AtomicU64,
}

/// A draw whose rows go ahead: its walks ([`Draw`]), its row colours or its blocks of turned rows
/// ([`colors`]).
trait Job: Send + Sync {
    /// The chunks of its rows: the most workers it can use.
    fn chunks(&self) -> usize;
    /// A worker's share, until no chunk is left for it or the draw ends.
    fn work(&self, queue: &Queue);
}

#[derive(Default)]
struct Jobs {
    /// One ticket per worker a draw can use.
    draws: VecDeque<Arc<dyn Job>>,
    closed: bool,
}

impl Pool {
    fn new(workers: usize) -> Pool {
        let queue = Arc::new(Queue::default());
        // The workers take the calling thread's priority class.
        let class = ifpdf_host::ThreadClass::current();
        let threads = (0..workers)
            .filter_map(|_| {
                let queue = Arc::clone(&queue);
                std::thread::Builder::new()
                    .spawn(move || {
                        class.apply();
                        #[cfg(test)]
                        crate::worker_class::seen("ahead");
                        serve(&queue);
                    })
                    .ok()
            })
            .collect();
        Pool { queue, threads }
    }

    /// The workers stopped and joined; their queue, with its counts.
    fn close(self) -> Arc<Queue> {
        let mut jobs = lock(&self.queue.jobs);
        jobs.closed = true;
        jobs.draws.clear();
        drop(jobs);
        self.queue.ready.notify_all();
        for thread in self.threads {
            let _ = thread.join();
        }
        self.queue
    }
}

/// A worker: the draws of its tickets, in order, until the call closes the queue.
fn serve(queue: &Queue) {
    loop {
        let draw = {
            let mut jobs = lock(&queue.jobs);
            loop {
                if jobs.closed {
                    return;
                }
                if let Some(draw) = jobs.draws.pop_front() {
                    break draw;
                }
                jobs = queue
                    .ready
                    .wait(jobs)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        draw.work(queue);
    }
}

/// A draw's rows ahead, shared by the calling thread and the workers.
pub(crate) struct Draw {
    placement: Placement,
    held: PixelRect,
    /// The work left at the draw's start.
    left: u64,
    j0: u32,
    j1: u32,
    /// The rows of a chunk and the chunks of `j0..j1`.
    rows: u32,
    chunks: u32,
    /// [`Params::window`], [`Params::cap`], [`Params::grow`], [`Params::wait`].
    window: u64,
    cap: u64,
    grow: bool,
    wait: bool,
    cancel: ifpdf_host::Cancel,
    /// The draw's end, on any exit.
    stop: AtomicBool,
    state: Mutex<State>,
    /// Room in the window, a chunk ended, or the draw's end.
    room: Condvar,
    /// Test only: the barrier the workers pass after taking their first chunk's reservation and
    /// before walking a row.
    #[cfg(test)]
    barrier: Option<std::sync::Barrier>,
}

#[derive(Default)]
struct State {
    /// The next chunk a worker takes.
    next: u32,
    /// The chunks before it the calling thread passed.
    passed: u32,
    /// The bytes of the chunks made and not freed, and those reserved by the chunks in walk.
    made: u64,
    reserved: u64,
    /// The largest chunk of the draw so far, bytes (a reservation's estimate).
    largest: u64,
    /// The chunks made, not taken by the calling thread yet.
    ready: BTreeMap<u32, Chunk>,
    /// With `wait`: the chunks from the one passed on whose walk ended, whatever its outcome.
    ended: BTreeSet<u32>,
    /// Test only: the most `made + reserved` reached, and the growths the window refused.
    #[cfg(test)]
    high: u64,
    #[cfg(test)]
    refused: u64,
}

impl State {
    /// Test only: the high-water mark of `made + reserved` after a rise.
    #[cfg(test)]
    fn mark(&mut self) {
        self.high = self.high.max(self.made.saturating_add(self.reserved));
    }
}

/// The records of rows `start..start + rows.len()` of a chunk; a chunk whose records would pass
/// its reservation ends before that row, and its later rows walk live.
struct Chunk {
    rows: Vec<Rec>,
    bytes: u64,
}

impl Draw {
    fn new(
        placement: Placement,
        held: PixelRect,
        left: u64,
        (j0, j1): (u32, u32),
        params: Params,
        cancel: ifpdf_host::Cancel,
    ) -> Draw {
        let rows = params.rows.max(1);
        Draw {
            placement,
            held,
            left,
            j0,
            j1,
            rows,
            chunks: (j1 - j0).div_ceil(rows),
            window: params.window,
            cap: params.cap.min(params.window),
            grow: params.grow,
            wait: params.wait,
            cancel,
            stop: AtomicBool::new(false),
            state: Mutex::new(State::default()),
            room: Condvar::new(),
            #[cfg(test)]
            barrier: None,
        }
    }
}

impl Job for Draw {
    fn chunks(&self) -> usize {
        self.chunks as usize
    }

    /// A worker's share: the next chunks, each walked once room for its reservation is in the
    /// window, until none is left, the draw ends or the call is cancelled; its counts in `queue`.
    fn work(&self, queue: &Queue) {
        #[cfg(test)]
        let mut first = true;
        loop {
            let (k, mut reserve) = {
                let mut state = lock(&self.state);
                let reserve = loop {
                    if self.stop.load(Ordering::Acquire) || self.cancel.is_cancelled() {
                        return;
                    }
                    state.next = state.next.max(state.passed);
                    if state.next >= self.chunks {
                        return;
                    }
                    let reserve = (state.largest.saturating_mul(2))
                        .max(RESERVE_MIN)
                        .min(self.cap);
                    let taken = state.made.saturating_add(state.reserved);
                    if taken.saturating_add(reserve) <= self.window {
                        break reserve;
                    }
                    state = self
                        .room
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                };
                let k = state.next;
                state.next += 1;
                state.reserved = state.reserved.saturating_add(reserve);
                #[cfg(test)]
                state.mark();
                (k, reserve)
            };
            #[cfg(test)]
            if std::mem::take(&mut first)
                && let Some(barrier) = &self.barrier
            {
                barrier.wait();
            }
            // A panic leaves the chunk's rows not ready: they walk live, and panic there.
            let walked = catch_unwind(AssertUnwindSafe(|| self.chunk(k, &mut reserve, queue)));
            let mut state = lock(&self.state);
            state.reserved = state.reserved.saturating_sub(reserve);
            // Every chunk taken ends, cut, refused or panicked, so a wait never hangs.
            if self.wait {
                state.ended.insert(k);
            }
            let mut dropped = None;
            if let Ok((chunk, want)) = walked {
                state.largest = state.largest.max(want);
                if self.stop.load(Ordering::Acquire) || k < state.passed {
                    dropped = Some(chunk);
                } else {
                    state.made = state.made.saturating_add(chunk.bytes);
                    state.ready.insert(k, chunk);
                }
            }
            drop(state);
            drop(dropped);
            self.room.notify_all();
        }
    }
}

impl Draw {
    /// A chunk's reservation `reserve` doubled, to at most the chunk cap, where the draw's
    /// records and reservations with the growth stay within the window; false where it does
    /// not grow (growth off, at the cap, or no room in the window). No wait.
    fn grow(&self, reserve: &mut u64) -> bool {
        if !self.grow {
            return false;
        }
        let wanted = reserve.saturating_mul(2).min(self.cap);
        let growth = wanted.saturating_sub(*reserve);
        if growth == 0 {
            return false;
        }
        let mut state = lock(&self.state);
        let taken = state.made.saturating_add(state.reserved);
        if taken.saturating_add(growth) > self.window {
            #[cfg(test)]
            {
                state.refused += 1;
            }
            return false;
        }
        state.reserved = state.reserved.saturating_add(growth);
        *reserve = wanted;
        #[cfg(test)]
        state.mark();
        true
    }

    /// The records of chunk `k`, within `reserve` bytes, and the bytes it wanted; its rows past
    /// `reserve` and bytes over it counted in `queue`. Where a row's record would pass `reserve`,
    /// the reservation grows ([`Draw::grow`]) before the bound stops the row.
    ///
    /// A row's record is bounded while it is built: its paints grow only within the room the
    /// chunk's reservation leaves, so a row stretched over many device rows holds no more than
    /// `reserve` at any moment. A row the bound stops is not recorded: the chunk ends before it
    /// and the calling thread walks it live. A row with no room for its [`Rec`] is not walked.
    ///
    fn chunk(&self, k: u32, reserve: &mut u64, queue: &Queue) -> (Chunk, u64) {
        const PAINT: u64 = size_of::<Paint>() as u64;
        const REC: u64 = size_of::<Rec>() as u64;
        let start = self.j0 + k * self.rows;
        let end = start.saturating_add(self.rows).min(self.j1);
        let mut rows = Vec::with_capacity((end - start) as usize);
        let mut bytes = 0u64;
        // The paints the room under the reservation `reserve` leaves the row.
        let most = |reserve: u64, bytes: u64| {
            let room = reserve.saturating_sub(bytes.saturating_add(REC));
            usize::try_from(room / PAINT).unwrap_or(usize::MAX)
        };
        for j in start..end {
            while reserve.checked_sub(bytes.saturating_add(REC)).is_none() {
                if !self.grow(reserve) {
                    queue.past.fetch_add(1, Ordering::Relaxed);
                    return (Chunk { rows, bytes }, bytes.saturating_add(REC));
                }
            }
            let mut room = most(*reserve, bytes);
            let mut paints: Vec<Paint> = Vec::new();
            let mut wanted = 0u64;
            let mut cut = false;
            let result = (self.placement).row_spans(j, &self.held, self.left, |y, x0, x1, i| {
                wanted += 1;
                if cut {
                    return;
                }
                if paints.len() == paints.capacity() {
                    // The room full: the reservation grown, else the row cut.
                    while paints.len() >= room {
                        if !self.grow(reserve) {
                            cut = true;
                            return;
                        }
                        room = most(*reserve, bytes);
                    }
                    // Growth as `push`'s, cut at the room.
                    let grow = paints.capacity().max(4).min(room - paints.len());
                    paints.reserve_exact(grow);
                }
                paints.push((y, x0, x1, i));
            });
            let rec = Rec { paints, result };
            // The bytes the row wanted: its record's, or all its paints' where the bound stopped
            // it, which then pass `reserve`.
            let all = REC.saturating_add(wanted.saturating_mul(PAINT));
            let want = bytes.saturating_add(rec.bytes().max(all));
            let built = bytes.saturating_add(rec.bytes());
            (queue.over).fetch_max(built.saturating_sub(*reserve), Ordering::Relaxed);
            if want > *reserve {
                queue.past.fetch_add(1, Ordering::Relaxed);
                return (Chunk { rows, bytes }, want);
            }
            bytes = want;
            rows.push(rec);
        }
        (Chunk { rows, bytes }, bytes)
    }

    /// Chunk `j`'s index; `chunks` past the rows.
    fn chunk_of(&self, j: u32) -> Option<u32> {
        let k = j.checked_sub(self.j0)? / self.rows;
        Some(k.min(self.chunks))
    }
}

/// The calling thread's side of a draw's rows ahead: the chunk of the row in hand.
pub(crate) struct Replay {
    draw: Arc<Draw>,
    /// The chunk of the row in hand, taken from the ready ones; its bytes stay in the window until
    /// the calling thread passes it.
    held: Option<(u32, Chunk)>,
    /// The rows replayed.
    replayed: u64,
}

impl Replay {
    fn new(draw: Arc<Draw>) -> Replay {
        Replay {
            draw,
            held: None,
            replayed: 0,
        }
    }

    /// Row `j` reached, whatever path it takes: the chunks before its own freed, its own taken
    /// where it is ready.
    pub(crate) fn pass(&mut self, j: u32) {
        let Some(k) = self.draw.chunk_of(j) else {
            return;
        };
        if self.held.as_ref().is_some_and(|&(held, _)| held == k) {
            return;
        }
        let draw = &*self.draw;
        let mut state = lock(&draw.state);
        let gone = self.held.take();
        if let Some((_, chunk)) = &gone {
            state.made = state.made.saturating_sub(chunk.bytes);
        }
        let mut freed = BTreeMap::new();
        if k > state.passed {
            let later = state.ready.split_off(&k);
            freed = std::mem::replace(&mut state.ready, later);
            for chunk in freed.values() {
                state.made = state.made.saturating_sub(chunk.bytes);
            }
            state.passed = k;
            state.ended = state.ended.split_off(&k);
        }
        self.held = state.ready.remove(&k).map(|chunk| (k, chunk));
        drop(state);
        drop((gone, freed));
        draw.room.notify_all();
    }

    /// The record of row `j` where it is ready and its result is `Ok(done)` with `done` ≤ `left`.
    /// With `wait` a row inside `j0..j1` first waits for its chunk.
    pub(crate) fn take(&mut self, j: u32, left: u64) -> Option<&Rec> {
        self.pass(j);
        if self.draw.wait && self.held.is_none() && (self.draw.j0..self.draw.j1).contains(&j) {
            self.wait(j);
        }
        let (k, chunk) = self.held.as_ref()?;
        let rec = chunk
            .rows
            .get((j - self.draw.j0 - k * self.draw.rows) as usize)?;
        match rec.result {
            Ok(done) if done <= left => {
                self.replayed += 1;
                Some(rec)
            }
            _ => None,
        }
    }

    /// Test only: row `j`'s chunk waited for until it is made or its walk ended otherwise, or the
    /// draw stops or the call is cancelled; then taken where it was made.
    fn wait(&mut self, j: u32) {
        let draw = &*self.draw;
        let Some(k) = draw.chunk_of(j) else {
            return;
        };
        let mut state = lock(&draw.state);
        while !state.ended.contains(&k)
            && !draw.stop.load(Ordering::Acquire)
            && !draw.cancel.is_cancelled()
        {
            // A cancelled call's workers end without a word: the flag is read again.
            state = match draw.room.wait_timeout(state, Duration::from_millis(10)) {
                Ok((state, _)) => state,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        self.held = state.ready.remove(&k).map(|chunk| (k, chunk));
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        let draw = &*self.draw;
        draw.stop.store(true, Ordering::Release);
        let mut state = lock(&draw.state);
        let ready = std::mem::take(&mut state.ready);
        state.made = 0;
        state.passed = draw.chunks;
        drop(state);
        drop((ready, self.held.take()));
        draw.room.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_raster::image::{Branch, Context, Kind, Rules};

    impl Draw {
        /// Waits until every chunk is walked.
        fn walked(&self) {
            let mut state = lock(&self.state);
            while state.next < self.chunks || state.reserved > 0 {
                state = (self.room.wait(state)).unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    /// The image of the render tests: `W` × `H` 8-bit gray samples whose values depend on the
    /// row, so that no two adjacent rows are equal.
    const W: usize = 40;
    const H: usize = 60;

    /// A file of one 300 × 300 pt page: a rectangle clip, then the image under `cm`.
    fn image_page(cm: &str) -> ifpdf_model::Document {
        let content = format!("q 20 25 255 250 re W n {cm} cm /Im Do Q");
        image_doc("300 300", &content, W, H)
    }

    /// A file of one page of `size` pt with `content`, whose `/Im` is a `w` × `h` image of
    /// 8-bit gray samples whose values depend on the row.
    fn image_doc(size: &str, content: &str, w: usize, h: usize) -> ifpdf_model::Document {
        image_doc_with(size, content, w, h, "")
    }

    /// [`image_doc`]'s file whose page resources also hold the ExtGState `/G`, `/ca 0.5`.
    fn image_doc_gs(size: &str, content: &str, w: usize, h: usize) -> ifpdf_model::Document {
        image_doc_with(size, content, w, h, " /ExtGState << /G << /ca 0.5 >> >>")
    }

    /// [`image_doc`]'s file with `extra` in its page resources.
    fn image_doc_with(
        size: &str,
        content: &str,
        w: usize,
        h: usize,
        extra: &str,
    ) -> ifpdf_model::Document {
        let data: Vec<u8> = (0..h)
            .flat_map(|j| (0..w).map(move |i| ((j * 29 + i * 7) % 251) as u8))
            .collect();
        let image = format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Length {} >>\nstream\n",
            data.len()
        );
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {size}] /Resources << /XObject \
             << /Im 5 0 R >>{extra} >> /Contents 4 0 R >>"
        );
        let objects: [Vec<u8>; 5] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            page.into_bytes(),
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content.as_bytes(),
                b"\nendstream",
            ]
            .concat(),
            [image.as_bytes(), &data, b"\nendstream"].concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (k, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(pdf),
            &ifpdf_model::Limits::default(),
        )
        .unwrap()
    }

    /// The three orientations of the render tests: their `cm`.
    const PAGES: [(Orientation, &str); 3] = [
        (Orientation::Portrait, "200 0 0 150 50.3 60.7"),
        (Orientation::Landscape, "0 180 -150 0 230.4 40.2"),
        (Orientation::Skew, "150 90 -70 120 120.5 30.3"),
    ];

    /// A render of the page of `doc` at 72 ppi with `threads` and the work limit `work`, its
    /// plates or its error, and the counters of G it added, under the test parameters.
    fn render(
        doc: &ifpdf_model::Document,
        threads: usize,
        work: Option<u64>,
    ) -> (Result<crate::Plates, String>, Counts) {
        let mut options = crate::Options::new(72);
        options.threads = threads;
        if let Some(work) = work {
            options.limits.work = work;
        }
        render_with(doc, &options)
    }

    /// A render of the page of `doc` under `options`, as [`render`]'s.
    fn render_with(
        doc: &ifpdf_model::Document,
        options: &crate::Options,
    ) -> (Result<crate::Plates, String>, Counts) {
        render_params(doc, options, Params::TEST)
    }

    /// A render of the page of `doc` under `options` with the test parameters `params` over
    /// the target's, as [`render`]'s.
    fn render_params(
        doc: &ifpdf_model::Document,
        options: &crate::Options,
        params: Params,
    ) -> (Result<crate::Plates, String>, Counts) {
        let page = doc.page(1).unwrap().unwrap();
        crate::device::AHEAD.set(Some(params));
        crate::device::AHEAD_COUNTS.set(Counts::ZERO);
        let result = crate::render(doc, &page, options);
        crate::device::AHEAD.set(None);
        let counts = crate::device::AHEAD_COUNTS.take();
        let result = result
            .map(|rendered| rendered.plates)
            .map_err(|error| format!("{error:?}"));
        (result, counts)
    }

    /// T1b: one-band pages of the three orientations under a rectangle clip, rendered at threads
    /// 4 with the test parameters, give the plates and errors of threads 1, unlimited and at half
    /// the full work; a draw of each goes ahead; the half-work renders return. Rollback R2:
    /// fails. R1 (a replay without the `left` check) is T1a's: whether a row here is replayed
    /// depends on the workers' pace.
    #[test]
    fn replay_equals_one_thread() {
        for (orientation, cm) in PAGES {
            let doc = image_page(cm);
            let (one, _) = render(&doc, 1, None);
            let plates = one.as_ref().expect("the page renders");
            let inked = |plane: &crate::Plane| match &plane.samples {
                crate::Samples::U8(data) => data.iter().any(|&v| v != 0),
                crate::Samples::U16(data) => data.iter().any(|&v| v != 0),
            };
            assert!(plates.planes.iter().any(inked), "{orientation:?}: blank");
            let page = doc.page(1).unwrap().unwrap();
            let full = crate::render(&doc, &page, &crate::Options::new(72)).unwrap();
            let half = full.spent.work / 2;
            let (half_one, _) = render(&doc, 1, Some(half));
            assert!(half_one.is_err(), "{orientation:?}: half the work refuses");
            for round in 0..6 {
                let (four, counts) = render(&doc, 4, None);
                assert!(
                    four == one,
                    "{orientation:?} round {round}: plates or error ≠ threads 1"
                );
                assert_eq!(
                    counts.sent.iter().sum::<u64>(),
                    1,
                    "{orientation:?}: {counts:?}"
                );
                let k = PAGES.iter().position(|page| page.0 == orientation).unwrap();
                assert_eq!(
                    counts.sent[k], 1,
                    "{orientation:?}: not sent ahead: {counts:?}"
                );
                let (four, _) = render(&doc, 4, Some(half));
                assert_eq!(
                    four, half_one,
                    "{orientation:?} round {round}: half the work"
                );
            }
        }
    }

    /// T1c: from a thread at `QOS_CLASS_UTILITY`, a one-band skew image page at threads 4 with the
    /// test parameters: G's workers run, each at the caller's class. In a child process of its
    /// own, as `workers_take_the_caller_class`. Rollback R8 (G's worker without `apply`): fails.
    ///
    #[cfg(target_os = "macos")]
    #[test]
    fn workers_take_the_caller_class() {
        use ifpdf_host::ThreadClass;
        const CHILD: &str = "IFPDF_RENDER_AHEAD_CLASS_CHILD";
        const DONE: &str = "ahead worker classes checked";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "ahead::tests::workers_take_the_caller_class",
                    "--nocapture",
                    "--test-threads",
                    "1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{stdout}\n{stderr}");
            assert!(stdout.contains(DONE), "the child checked nothing: {stdout}");
            return;
        }
        crate::worker_class::arm();
        let utility = ThreadClass::utility();
        let (caller, counts) = std::thread::spawn(move || {
            utility.apply();
            assert_eq!(ThreadClass::current(), utility, "the caller's class");
            let (result, counts) = render(&image_page(PAGES[2].1), 4, None);
            result.unwrap();
            (std::thread::current().id(), counts)
        })
        .join()
        .unwrap();
        let seen = crate::worker_class::take();
        assert_eq!(
            counts.sent[2], 1,
            "the skew draw not sent ahead: {counts:?}"
        );
        assert!(
            seen.iter()
                .any(|&(site, thread, _)| site == "ahead" && thread != caller),
            "no worker of G ran: {seen:?}, caller {caller:?}"
        );
        let off: Vec<_> = seen.iter().filter(|entry| entry.2 != utility).collect();
        assert!(off.is_empty(), "not at the caller's class: {off:?}");
        println!("{DONE}");
    }

    /// A placement of a `w` × `h` image under `ctm`.
    fn placement(ctm: [f32; 6], w: u32, h: u32) -> Placement {
        Placement::new(
            &ctm,
            w,
            h,
            Branch::Color,
            Kind::Image,
            Context::Page,
            &Rules::default(),
        )
    }

    /// T1a: the records of `Portrait`, `Landscape` and `Skew` placements, under a rectangle
    /// holding the whole placement and one cutting it on all four sides, made with chunks of 2
    /// rows on 3 workers, equal a live `row_spans` of each row, paints and result, at an
    /// unlimited `left` and at one that stops mid-row; a row whose record is `Ok(done)`, `done` >
    /// 0, replays at the work left `done` and not at `done - 1`. Rollbacks R1 (a replay without
    /// the `left` check) and R2 (the records of a chunk's last row and the next chunk's first row
    /// swapped): fail.
    #[test]
    fn records_equal_the_live_walk() {
        let cases = [
            (Orientation::Portrait, [60.0, 0.0, 0.0, 45.0, 10.5, 7.25]),
            (Orientation::Landscape, [0.0, 50.0, -40.0, 0.0, 70.25, 5.5]),
            (Orientation::Skew, [52.0, 30.0, -22.5, 39.0, 40.5, 3.75]),
        ];
        for (orientation, ctm) in cases {
            let placement = placement(ctm, 23, 17);
            assert_eq!(placement.orientation, orientation, "{ctm:?}");
            let bounds = placement.bounds();
            let cut = PixelRect {
                x0: bounds.x0 + 7,
                y0: bounds.y0 + 6,
                x1: bounds.x1 - 9,
                y1: bounds.y1 - 5,
            };
            for held in [bounds, cut] {
                let (j0, j1) = placement.rows_meeting(&held);
                assert!(j0 < j1, "{orientation:?} {held:?}: no rows");
                // The work of the widest row, halved: each row's walk stops mid-row.
                let widest = (j0..j1)
                    .map(|j| placement.row_spans(j, &held, u64::MAX, |_, _, _, _| ()))
                    .map(|r| r.unwrap())
                    .max()
                    .unwrap();
                for left in [u64::MAX, widest / 2] {
                    let mut call = Call::new(Some(Params::TEST));
                    let draw = Arc::new(Draw::new(
                        placement.clone(),
                        held,
                        left,
                        (j0, j1),
                        Params::TEST,
                        ifpdf_host::Cancel::new(),
                    ));
                    call.send(&draw, 3);
                    draw.walked();
                    let mut replay = Replay::new(Arc::clone(&draw));
                    let (mut stopped, mut replayed) = (0, 0);
                    for j in j0..j1 {
                        replay.pass(j);
                        let (k, chunk) = replay.held.as_ref().expect("a chunk made");
                        let rec = &chunk.rows[(j - j0 - k * draw.rows) as usize];
                        let mut paints = Vec::new();
                        let result = placement
                            .row_spans(j, &held, left, |y, x0, x1, i| paints.push((y, x0, x1, i)));
                        stopped += usize::from(result.is_err());
                        let at = format!("{orientation:?} {held:?} left {left} row {j}");
                        assert_eq!(rec.paints, paints, "{at}: paints");
                        assert_eq!(rec.result, result, "{at}: result");
                        if let Ok(done @ 1..) = result {
                            let short = replay.take(j, done - 1).is_some();
                            assert!(!short, "{at}: replayed at the work left {}", done - 1);
                            let within = replay.take(j, done).is_some();
                            assert!(within, "{at}: not replayed at the work left {done}");
                            replayed += 1;
                        }
                    }
                    // At the half `left` every row stops mid-row: no row is done.
                    if left == u64::MAX {
                        assert!(replayed > 0, "{orientation:?} {held:?}: none done");
                    } else {
                        assert!(stopped > 0, "{orientation:?} {held:?}: no row stopped");
                    }
                }
            }
        }
    }

    /// A page of 200 × 6 000 device pixels (10 × 300 pt at 1 440 ppi, one band) with an image of
    /// 3 rows of 128 columns, each row over 1 960 device rows and 160 device columns: 1 960 × 128
    /// paints a row, about 4 MB of records, past [`CHUNK_BYTES`]. At threads 4 with the test
    /// parameters the draw goes ahead, a worker meets a row past its chunk's reservation, no
    /// record grows past its chunk's reservation while it is built, and the plates equal those of
    /// threads 1, which walks every row live. Also a chunk whose first row leaves less room than
    /// a [`Rec`] under its reservation ends before its next row. Rollbacks (the bound removed,
    /// every paint recorded; a row walked with no room for its `Rec`): fail.
    ///
    #[test]
    fn a_row_past_its_reservation_walks_live() {
        let doc = image_doc("10 300", "q 8 0 0 294 1 3 cm /Im Do Q", 128, 3);
        let mut options = crate::Options::new(1440);
        options.band_rows = 6000;
        options.threads = 1;
        let (one, _) = render_with(&doc, &options);
        assert!(one.is_ok(), "the page renders: {one:?}");
        options.threads = 4;
        let (four, counts) = render_with(&doc, &options);
        assert_eq!(
            counts.sent,
            [1, 0, 0],
            "the draw not sent ahead: {counts:?}"
        );
        assert!(
            counts.past > 0,
            "no row past its chunk's reservation: {counts:?}"
        );
        assert_eq!(
            counts.over, 0,
            "a record grew past its chunk's reservation: {counts:?}"
        );
        assert!(four == one, "plates or error at threads 4 ≠ threads 1");

        // A reservation of the first row's record and 8 bytes more, under a `Rec`'s size.
        let placement = placement([60.0, 0.0, 0.0, 45.0, 10.5, 7.25], 23, 17);
        let held = placement.bounds();
        let (j0, j1) = placement.rows_meeting(&held);
        assert!(j1 - j0 >= 2, "{j0}..{j1}: under two rows");
        let mut paints = 0u64;
        placement
            .row_spans(j0, &held, u64::MAX, |_, _, _, _| paints += 1)
            .unwrap();
        let mut reserve = (size_of::<Rec>() as u64) + paints * (size_of::<Paint>() as u64) + 8;
        let draw = Draw::new(
            placement,
            held,
            u64::MAX,
            (j0, j1),
            Params {
                rows: 2,
                ..Params::BAND
            },
            ifpdf_host::Cancel::new(),
        );
        let queue = Queue::default();
        let (chunk, want) = draw.chunk(0, &mut reserve, &queue);
        let over = queue.over.load(Ordering::Relaxed);
        assert_eq!(over, 0, "a record grew {over} bytes past {reserve}");
        assert_eq!(chunk.rows.len(), 1, "the chunk's rows within {reserve}");
        assert!(
            chunk.bytes <= reserve && want > reserve,
            "{} {want}",
            chunk.bytes
        );
    }

    /// `f` on a thread of its own within `seconds`, as `list.rs`'s tests' `within`: a hang is
    /// a test failure.
    fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(Duration::from_secs(seconds)) {
            Ok(value) => value,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("hang longer than {seconds} s")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("panic instead of a result")
            }
        }
    }

    /// The new targets replay. 300 × 300 pt pages at 72 ppi with `band_rows` 16 take the fill list
    /// at threads 1 and 4 alike; each case at threads 4 with the test parameters and `wait` gives
    /// the plates and errors of threads 1, and with `wait` the replays are fixed by the input. (a)
    /// On the list the `Skew` page's per-span draw is sent and replays, the `Portrait` and
    /// `Landscape` pages' draws are not sent; (b) the `Skew` image under `/ca 0.5` takes
    /// `SkewComposed`, is sent and replays there; (c) so under a window cutting the image's box on
    /// all four sides (`rows_meeting(held)`, `skew_owed`); (d) (b) at half the work of its full
    /// render refuses as threads 1, and at one unit under it all rows but the last replay; (e) on
    /// one band under a window holding every page row and cutting each image's box on its left and
    /// right sides (a window that holds fewer page rows takes the fill list), the `Skew` draw is
    /// sent and replays, the `Portrait` one is not. Rollbacks R1 (`SkewComposed` replays row j +
    /// 1's record): (b) fails; R2 (its call site takes with `u64::MAX` as `left`): (d); R3 (no
    /// workers under a window): (c); R4 (`Portrait` and `Landscape` sent on the new targets): (a);
    /// R7: (e).
    ///
    #[test]
    fn new_targets_replay() {
        within(30, || {
            let wait = Params {
                wait: true,
                ..Params::TEST
            };
            // Threads 1, then threads 4 with `wait`: threads 1's plates or error, which threads 4
            // gives too, and threads 4's counters.
            let pair = |doc: &ifpdf_model::Document, options: &mut crate::Options, at: &str| {
                options.threads = 1;
                let (one, _) = render_params(doc, options, wait);
                options.threads = 4;
                let (four, counts) = render_params(doc, options, wait);
                assert!(
                    four == one,
                    "{at}: plates or error at threads 4 ≠ threads 1"
                );
                (one, counts)
            };
            let list = || {
                let mut options = crate::Options::new(72);
                options.band_rows = 16;
                options
            };
            // (a)
            for (orientation, cm) in PAGES {
                let at = format!("(a) {orientation:?}");
                let (one, counts) = pair(&image_page(cm), &mut list(), &at);
                assert!(one.is_ok(), "{at}: {one:?}");
                if orientation == Orientation::Skew {
                    assert_eq!(counts.sent, [0, 0, 1], "{at}: {counts:?}");
                    assert!(counts.replayed >= 1, "{at}: none replayed: {counts:?}");
                } else {
                    assert_eq!(counts.sent, [0, 0, 0], "{at}: sent: {counts:?}");
                }
            }
            // (b)
            let content = format!("q 20 25 255 250 re W n /G gs {} cm /Im Do Q", PAGES[2].1);
            let doc = image_doc_gs("300 300", &content, W, H);
            let (one, counts) = pair(&doc, &mut list(), "(b)");
            assert!(one.is_ok(), "(b): {one:?}");
            assert_eq!(counts.sent, [0, 0, 1], "(b): {counts:?}");
            assert!(counts.composed >= 1, "(b): none composed: {counts:?}");
            // (c): the image's box spans about columns 50–271 and rows 60–270.
            let mut cut = list();
            cut.window = Some(crate::Window {
                x: 100,
                y: 100,
                width: 120,
                height: 120,
            });
            let (one, counts) = pair(&doc, &mut cut, "(c)");
            assert!(one.is_ok(), "(c): {one:?}");
            assert_eq!(counts.sent, [0, 0, 1], "(c): {counts:?}");
            assert!(counts.composed >= 1, "(c): none composed: {counts:?}");
            // (d)
            let page = doc.page(1).unwrap().unwrap();
            let mut full = list();
            full.threads = 1;
            let full = crate::render(&doc, &page, &full).unwrap();
            let mut half = list();
            half.limits.work = full.spent.work / 2;
            let (one, counts) = pair(&doc, &mut half, "(d)");
            assert!(one.is_err(), "(d): half the work does not refuse");
            // A row replays only where the limit lets its whole charge through. The last charge of
            // the page is that of its last row: at the work of the full render every row replays,
            // at one unit less all but the last. The `Limit` error alone cannot show the call
            // site's `left`: the need of a live walk is that of the place it stops at.
            let [all, short] = [0, 1].map(|less| {
                let mut limited = list();
                limited.limits.work = full.spent.work - less;
                let (one, counts) = pair(&doc, &mut limited, "(d) at the whole work");
                assert_eq!(one.is_ok(), less == 0, "(d), {less} less: {one:?}");
                counts
            });
            assert_eq!(
                (all.composed, counts.composed < short.composed),
                (short.composed + 1, true),
                "(d): the rows replayed at the whole work {all:?}, at one less {short:?}, at half {counts:?}"
            );
            // (e)
            for (orientation, cm) in [PAGES[0], PAGES[2]] {
                let at = format!("(e) {orientation:?}");
                let mut band = crate::Options::new(72);
                band.band_rows = 300;
                band.window = Some(crate::Window {
                    x: 100,
                    y: 0,
                    width: 100,
                    height: 300,
                });
                let (one, counts) = pair(&image_page(cm), &mut band, &at);
                assert!(one.is_ok(), "{at}: {one:?}");
                if orientation == Orientation::Skew {
                    assert_eq!(counts.sent, [0, 0, 1], "{at}: {counts:?}");
                    assert!(counts.replayed >= 1, "{at}: none replayed: {counts:?}");
                } else {
                    assert_eq!(counts.sent, [0, 0, 0], "{at}: sent: {counts:?}");
                }
            }
        });
    }

    /// Growth and the bound. (i) With the new targets' production values every row replays. (ii)
    /// With chunks of 2 rows, a window of three times the largest row's count, a chunk cap of
    /// twice it, and the workers held at a barrier after their first chunk's reservation, `made +
    /// reserved` never passes the window and at least one growth is refused. Rollbacks R5 (growth
    /// off on the new targets): (i) fails; R6 (growth without the window check): (ii).
    ///
    ///
    ///
    ///
    #[test]
    fn chunks_grow_within_the_window() {
        within(30, || {
            let placement = placement([2000.0, 100.0, 50.0, 272.0, 0.5, 0.5], 1000, 16);
            assert_eq!(placement.orientation, Orientation::Skew);
            let held = placement.bounds();
            let (j0, j1) = placement.rows_meeting(&held);
            assert_eq!(j1 - j0, 16, "{j0}..{j1}");
            // The draw on 3 workers under `params` with `wait`, every row taken in order: the
            // replayed rows' counts, the largest chunk's bytes, the high-water mark of `made +
            // reserved` and the growths the window refused.
            let run = |params: Params, barrier: bool| {
                let mut draw = Draw::new(
                    placement.clone(),
                    held,
                    u64::MAX,
                    (j0, j1),
                    Params {
                        wait: true,
                        ..params
                    },
                    ifpdf_host::Cancel::new(),
                );
                if barrier {
                    let parties = draw.chunks.min(3) as usize;
                    draw.barrier = Some(std::sync::Barrier::new(parties));
                }
                let draw = Arc::new(draw);
                let mut call = Call::new(None);
                call.send(&draw, 3);
                let mut replay = Replay::new(Arc::clone(&draw));
                let (mut counts, mut chunk) = (Vec::new(), 0u64);
                for j in j0..j1 {
                    if let Some(rec) = replay.take(j, u64::MAX) {
                        counts.push(rec.bytes());
                    }
                    if let Some((_, held)) = &replay.held {
                        chunk = chunk.max(held.bytes);
                    }
                }
                drop(replay);
                drop(call);
                let state = lock(&draw.state);
                (counts, chunk, state.high, state.refused)
            };
            // (i)
            let (counts, chunk, _, _) = run(Params::NEW, false);
            assert_eq!(counts.len(), 16, "rows cut under the production values");
            let row = |c: &u64| (256 << 10..640 << 10).contains(c);
            assert!(
                counts.iter().all(row),
                "a row's count off 256–640 KiB: {counts:?}"
            );
            assert!(chunk > CHUNK_BYTES, "a chunk within 1 MiB: {chunk}");
            // (ii)
            let largest = counts.iter().copied().max().unwrap();
            let params = Params {
                rows: 2,
                window: 3 * largest,
                cap: 2 * largest,
                ..Params::NEW
            };
            let (_, _, high, refused) = run(params, true);
            assert!(
                high <= params.window,
                "{high} past the window {}",
                params.window
            );
            assert!(refused >= 1, "no growth refused");
        });
    }
}
