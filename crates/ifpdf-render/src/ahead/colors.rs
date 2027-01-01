//! The rows of an image draw made ahead on the workers of [`super::Call`], in chunks of
//! whole rows, and taken by the calling thread in their order.
//!
//! What a row is belongs to the draw ([`Make`]): the row palettes of an upright image
//! (`crate::image`), a block of the rows of a turned one (its numbers here are those of the
//! blocks, a block is a chunk), or a piece of a batch of mesh pixels (`crate::shading`). This
//! module holds the order of the work alone. The rows are claimed in chunks, in order, by the
//! workers and by the calling thread, which builds the rows of a chunk it claims as it reaches
//! them. A chunk reserves the bound of its rows in the draw's window before a worker claims it,
//! and a claimed chunk always ends with a wake-up, so the calling thread waits for a chunk in work
//! alone, and no worker waits while it holds a claim. A row that was never reached leaves no
//! trace.
//!

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use super::{Job, Params, Queue, lock, room};
use crate::device::Device;

/// The least samples of a draw that goes ahead (D6).
const COLOR_FLOOR: u64 = 1 << 15;
/// The samples of a chunk, about, and its rows at most.
const CHUNK_SAMPLES: u64 = 8192;
const CHUNK_ROWS: u32 = 64;
/// The image rows of a block of a turned draw, at most.
const BLOCK_ROWS: u32 = 512;
/// The bounds of a draw's rows made and in work, at most.
const COLOR_WINDOW: u64 = 32 << 20;
/// The pieces of a mesh batch made and in work, at most.
pub(crate) const MESH_WINDOW: u64 = 6 << 20;
/// The least samples of a batch of the `/Interpolate` filter that goes to the workers: one costs
/// under half a nanosecond there.
const FILTER_FLOOR: u64 = 1 << 18;
/// The rows of a filter batch made and in work, at most, and the bytes of a batch.
const FILTER_WINDOW: u64 = 6 << 20;
const FILTER_BATCH: u64 = 4 << 20;
/// The rows of a draw that go ahead, at most: the list of their numbers holds 4 MiB. The later
/// ones are the calling thread's.
const ROWS: usize = 1 << 20;

impl Params {
    /// The values of a draw's row colours (D6): `floor` counts samples, `rows` is the most rows of
    /// a chunk; the chunk cap and the growth are not used.
    pub(super) const COLOR: Params = Params {
        floor: COLOR_FLOOR,
        rows: CHUNK_ROWS,
        window: COLOR_WINDOW,
        cap: 0,
        grow: false,
        ..Params::BAND
    };
    /// Those of a draw's blocks of turned rows: `rows` is the most image rows of a block; the
    /// floor is the walks' ([`super::reaches`]).
    pub(super) const BLOCK: Params = Params {
        floor: super::FLOOR,
        rows: BLOCK_ROWS,
        ..Params::COLOR
    };
    /// The values of a batch of mesh pixels: its pieces hold no more than the batch is charged.
    ///
    const MESH: Params = Params {
        window: MESH_WINDOW,
        ..Params::COLOR
    };
    /// The values of a batch of rows of the `/Interpolate` filter.
    const FILTER: Params = Params {
        floor: FILTER_FLOOR,
        window: FILTER_WINDOW,
        ..Params::COLOR
    };
}

/// The rows of a draw as a worker makes them.
pub(crate) trait Make: Send + Sync + 'static {
    /// What a worker keeps over the rows it makes.
    type Worker;
    type Row: Send + 'static;

    fn worker(&self) -> Self::Worker;

    /// Row `j`; `None`, an event: this row and every later row of the draw are the calling
    /// thread's. What is the calling thread's alone, with the later rows still ahead, is a value of
    /// [`Make::Row`] that says so.
    fn row(&self, worker: &mut Self::Worker, j: u32) -> Option<Self::Row>;
}

/// The measures of a draw's rows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Measure {
    /// The samples of a row, by which the rows go in chunks and the draw has a floor; `None`: each
    /// row is a chunk, and the caller asked for the floor.
    pub(crate) samples: Option<u64>,
    /// The bytes of a made row, at most.
    pub(crate) row: u64,
    /// The bytes a worker keeps over its rows.
    pub(crate) worker: u64,
}

/// The rows `rows` of a draw ahead, where the draw goes ahead (D4, D6): a target with workers other
/// than the one-band one without a window, `COLOR_FLOOR` samples, a row within the window, and the
/// room under `limits.memory` above the live bytes for the window and one [`Measure::worker`] a
/// worker. `make` is asked last.
pub(crate) fn start<M: Make>(
    dev: &mut Device<'_>,
    measure: Measure,
    rows: impl Iterator<Item = u32>,
    make: impl FnOnce(&mut Device<'_>) -> Option<M>,
) -> Option<Ahead<M>> {
    let workers = dev.ahead_workers();
    if workers == 0 || dev.ahead_band() {
        return None;
    }
    let params = dev.ahead.over(Params::COLOR);
    if measure.samples == Some(0) || measure.row == 0 || measure.row > params.window {
        return None;
    }
    let need = (params.window).saturating_add((workers as u64).saturating_mul(measure.worker));
    if !room(dev, need) {
        return None;
    }
    let rows: Vec<u32> = rows.take(ROWS).collect();
    let small = |samples| (rows.len() as u64).saturating_mul(samples) < params.floor;
    if rows.is_empty() || measure.samples.is_some_and(small) {
        return None;
    }
    let make = make(dev)?;
    let cancel = dev.cancel.clone();
    let job = (params, measure, rows, make);
    Some(send(&mut dev.ahead, workers, cancel, job))
}

/// The rows of a job sent to the workers of `call`; a row lies within the window.
fn send<M: Make>(
    call: &mut super::Call,
    workers: usize,
    cancel: ifpdf_host::Cancel,
    (params, measure, rows, make): (Params, Measure, Vec<u32>, M),
) -> Ahead<M> {
    let per = measure.samples.map_or(1, |samples| {
        CHUNK_SAMPLES
            .div_ceil(samples)
            .min(u64::from(params.rows.max(1)))
            .min(params.window / measure.row)
            .max(1)
    });
    let draw = Arc::new(Draw {
        make,
        per: per as usize,
        chunks: rows.len().div_ceil(per as usize),
        rows,
        row: measure.row,
        window: params.window,
        wait: params.wait,
        #[cfg(test)]
        fault: params.fault,
        cancel,
        stop: AtomicBool::new(false),
        state: Mutex::new(State {
            next: 0,
            held: 0,
            event: false,
            slots: BTreeMap::new(),
        }),
        room: Condvar::new(),
        done: Condvar::new(),
    });
    call.send(&draw, workers);
    Ahead {
        draw,
        at: 0,
        chunk: None,
        passed: 0,
        over: false,
        taken: 0,
    }
}

/// The workers of a call for the batches of one mesh, whose drawing holds the rest of the device:
/// their number is taken before it ([`hands`]).
pub(crate) struct Hands<'c> {
    pub(crate) call: &'c mut super::Call,
    pub(crate) workers: usize,
}

/// The workers for the batches of a mesh: those of the target, on the one-band one without a window
/// too, where `limits.memory` has the room of [`start`] for them; else 0.
pub(crate) fn hands(dev: &mut Device<'_>, measure: Measure) -> usize {
    roomy(dev, Params::MESH, measure, 0)
}

/// The workers of the target where `limits.memory` has the room of a draw with the values `params`
/// and of `more` bytes, which the draw holds and the live bytes do not count; else 0.
fn roomy(dev: &mut Device<'_>, params: Params, measure: Measure, more: u64) -> usize {
    let workers = dev.ahead_workers();
    let params = dev.ahead.over(params);
    let need = (params.window)
        .saturating_add((workers as u64).saturating_mul(measure.worker))
        .saturating_add(more);
    if workers == 0 || measure.row > params.window || !room(dev, need) {
        return 0;
    }
    workers
}

impl Hands<'_> {
    /// Whether a batch of `samples` pixels goes to the workers: there are any, and it has the floor.
    pub(crate) fn takes(&self, samples: u64) -> bool {
        self.workers > 0 && samples >= self.call.over(Params::MESH).floor
    }

    /// The pieces `pieces` of a batch sent to the workers.
    pub(crate) fn start<M: Make>(
        &mut self,
        cancel: &ifpdf_host::Cancel,
        measure: Measure,
        pieces: std::ops::Range<u32>,
        make: M,
    ) -> Ahead<M> {
        let job = (
            self.call.over(Params::MESH),
            measure,
            pieces.collect(),
            make,
        );
        send(self.call, self.workers, cancel.clone(), job)
    }

    /// The most bytes and pixels of a batch: these, or a test's.
    pub(crate) fn batch(&self, bytes: u64, pixels: u64) -> (u64, u64) {
        #[cfg(test)]
        if let Some(batch) = self.call.over(Params::MESH).batch {
            return (batch, batch / 10);
        }
        (bytes, pixels)
    }
}

/// The batches of rows of one `/Interpolate` filter: on every target with workers, as those of a
/// mesh ([`hands`]).
pub(crate) struct Batches {
    workers: usize,
    measure: Measure,
    /// The samples of a row that the filter reads.
    samples: u64,
    /// The rows of a batch, at most.
    pub(crate) rows: u32,
}

impl Batches {
    /// The rows of a batch, at most.
    const ROWS: u64 = 1024;

    /// The batches of `rows` rows of `bytes` bytes and `samples` samples each. `None`, the rows go
    /// one by one: no workers, a full batch under the floor or of one row, or no room for the
    /// workers, a batch and the `held` bytes of the filter.
    pub(crate) fn new(
        dev: &mut Device<'_>,
        rows: u32,
        (bytes, samples): (u64, u64),
        measure: Measure,
        held: u64,
    ) -> Option<Batches> {
        let params = dev.ahead.over(Params::FILTER);
        #[cfg(test)]
        let most = params.batch.unwrap_or(FILTER_BATCH);
        #[cfg(not(test))]
        let most = FILTER_BATCH;
        let rows = u64::from(rows).min(Self::ROWS).min(most / bytes.max(1));
        if rows < 2 || rows * samples < params.floor {
            return None;
        }
        let batch = rows * bytes;
        let workers = roomy(dev, Params::FILTER, measure, held.saturating_add(batch));
        (workers > 0).then_some(Batches {
            workers,
            measure,
            samples,
            rows: rows as u32,
        })
    }

    /// The rows `0..rows` of a batch sent to the workers, where it has the floor.
    pub(crate) fn start<M: Make>(
        &self,
        dev: &mut Device<'_>,
        rows: u32,
        make: M,
    ) -> Option<Ahead<M>> {
        let params = dev.ahead.over(Params::FILTER);
        if u64::from(rows) * self.samples < params.floor {
            return None;
        }
        let job = (params, self.measure, (0..rows).collect(), make);
        Some(send(&mut dev.ahead, self.workers, dev.cancel.clone(), job))
    }
}

/// The end of a draw's rows ahead: its workers' chunks dropped, its rows taken counted.
pub(crate) fn end<M: Make>(dev: &mut Device<'_>, ahead: Option<Ahead<M>>) {
    if let Some(ahead) = ahead {
        let counts = &mut dev.ahead.counts;
        counts.colors = counts.colors.saturating_add(ahead.taken);
    }
}

/// A draw's rows ahead, shared by the calling thread and the workers.
struct Draw<M: Make> {
    make: M,
    /// The rows that go ahead, rising.
    rows: Vec<u32>,
    /// The rows of a chunk and the chunks of `rows`.
    per: usize,
    chunks: usize,
    /// [`Measure::row`].
    row: u64,
    window: u64,
    /// [`Params::wait`]: the calling thread claims no chunk.
    wait: bool,
    #[cfg(test)]
    fault: Option<u32>,
    cancel: ifpdf_host::Cancel,
    /// The draw's end, on any exit.
    stop: AtomicBool,
    state: Mutex<State<M::Row>>,
    /// The workers' condition: room in the window, or no chunk to come.
    room: Condvar,
    /// The calling thread's: a claimed chunk ended.
    done: Condvar,
}

struct State<R> {
    /// The next chunk to claim.
    next: usize,
    /// The bounds of the rows made, not passed yet, and of those in work.
    held: u64,
    /// A worker met an event: no chunk is claimed any more.
    event: bool,
    /// The chunks workers claimed that the calling thread has not taken.
    slots: BTreeMap<usize, Slot<R>>,
}

enum Slot<R> {
    Work,
    Done(Chunk<R>),
}

/// The rows of a chunk from its first one on; the rows it lacks are the calling thread's.
struct Chunk<R> {
    rows: Vec<Option<R>>,
    /// Its last row was an event.
    event: bool,
}

impl<R> Chunk<R> {
    const NONE: Chunk<R> = Chunk {
        rows: Vec::new(),
        event: false,
    };
}

impl<M: Make> Draw<M> {
    /// The rows of chunk `k`.
    fn rows_of(&self, k: usize) -> &[u32] {
        let start = k.saturating_mul(self.per);
        let end = start.saturating_add(self.per).min(self.rows.len());
        self.rows.get(start..end).unwrap_or_default()
    }

    fn bound(&self, rows: usize) -> u64 {
        (rows as u64).saturating_mul(self.row)
    }

    fn over(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.cancel.is_cancelled()
    }

    /// The next chunk claimed for a worker, its bound reserved in the window first; `None` once
    /// none is left for the workers.
    fn claim(&self) -> Option<usize> {
        let mut state = lock(&self.state);
        loop {
            if self.over() || state.event || state.next >= self.chunks {
                return None;
            }
            let k = state.next;
            let bound = self.bound(self.rows_of(k).len());
            if state.held.saturating_add(bound) <= self.window {
                state.held += bound;
                state.next = k + 1;
                state.slots.insert(k, Slot::Work);
                return Some(k);
            }
            state = (self.room)
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The rows of chunk `k`, to its first event, or to the draw's end.
    fn chunk(&self, k: usize, worker: &mut M::Worker) -> Chunk<M::Row> {
        let rows = self.rows_of(k);
        let mut chunk = Chunk {
            rows: Vec::with_capacity(rows.len()),
            event: false,
        };
        for &j in rows {
            if self.over() {
                break;
            }
            #[cfg(test)]
            assert!(self.fault != Some(j), "the test's fault at row {j}");
            let row = self.make.row(worker, j);
            chunk.event = row.is_none();
            if chunk.event {
                break;
            }
            chunk.rows.push(row);
        }
        chunk
    }
}

impl<M: Make> Job for Draw<M> {
    fn chunks(&self) -> usize {
        self.chunks
    }

    fn work(&self, _: &Queue) {
        let mut worker: Option<M::Worker> = None;
        while let Some(k) = self.claim() {
            // A panic gives the chunk up: the calling thread builds its rows, and panics there.
            // What the worker kept may miss a row's marks: made anew.
            let made = catch_unwind(AssertUnwindSafe(|| {
                self.chunk(k, worker.get_or_insert_with(|| self.make.worker()))
            }));
            if made.is_err() {
                worker = None;
            }
            let chunk = made.unwrap_or(Chunk::NONE);
            let missed = self.rows_of(k).len().saturating_sub(chunk.rows.len());
            let mut state = lock(&self.state);
            state.event |= chunk.event;
            state.held = state.held.saturating_sub(self.bound(missed));
            state.slots.insert(k, Slot::Done(chunk));
            // The draw ended: nobody takes the chunk.
            let dropped = (self.stop.load(Ordering::Acquire)).then(|| state.slots.remove(&k));
            drop(state);
            drop(dropped);
            self.done.notify_all();
            if missed > 0 {
                self.room.notify_all();
            }
        }
    }
}

/// The calling thread's side of a draw's rows ahead.
pub(crate) struct Ahead<M: Make> {
    draw: Arc<Draw<M>>,
    /// The place in `draw.rows` of the row in hand.
    at: usize,
    /// The chunk of the row in hand and its number.
    chunk: Option<(usize, Chunk<M::Row>)>,
    /// The rows of the chunk in hand whose bounds left the window.
    passed: usize,
    /// Every row from here on is the calling thread's.
    over: bool,
    /// The rows taken.
    taken: u64,
}

impl<M: Make> Ahead<M> {
    /// Row `j`, reached in order, from the workers; `None`: the calling thread builds it.
    pub(crate) fn take(&mut self, j: u32) -> Option<M::Row> {
        while (self.draw.rows.get(self.at)).is_some_and(|&row| row < j) {
            self.at += 1;
        }
        if self.over || self.draw.rows.get(self.at) != Some(&j) {
            return None;
        }
        let (k, r) = (self.at / self.draw.per, self.at % self.draw.per);
        if self.chunk.as_ref().is_none_or(|&(held, _)| held != k) {
            self.pass(usize::MAX);
            self.chunk = Some((k, self.claimed(k)));
            self.passed = 0;
        }
        self.pass(r);
        let (_, chunk) = self.chunk.as_mut()?;
        let row = chunk.rows.get_mut(r).and_then(Option::take);
        match row {
            Some(_) => self.taken += 1,
            None if chunk.event => self.over = true,
            None => {}
        }
        row
    }

    /// Every row from here on is the calling thread's: it met what a worker calls an event.
    pub(crate) fn give_up(&mut self) {
        self.over = true;
        self.draw.stop.store(true, Ordering::Release);
        self.draw.room.notify_all();
    }

    /// The bounds of the rows before row `r` of the chunk in hand leave the window.
    fn pass(&mut self, r: usize) {
        let Some((_, chunk)) = &self.chunk else {
            return;
        };
        let r = r.min(chunk.rows.len());
        if r > self.passed {
            let bound = self.draw.bound(r - self.passed);
            self.passed = r;
            let mut state = lock(&self.draw.state);
            state.held = state.held.saturating_sub(bound);
            // Workers that wait for room wake together, for many chunks and not for each one. What
            // is claimed passes here, so the window always gets to its half.
            let wake = state.held <= self.draw.window / 2;
            drop(state);
            if wake {
                self.draw.room.notify_all();
            }
        }
    }

    /// Chunk `k`: claimed here where no worker did, its rows then built as they are reached; else
    /// waited for until its worker ends it.
    fn claimed(&self, k: usize) -> Chunk<M::Row> {
        let draw = &*self.draw;
        let mut state = lock(&draw.state);
        loop {
            // With `wait` (tests) a chunk is the workers' as long as they claim any.
            let theirs = draw.wait && !state.event && !draw.over();
            if state.next <= k && !theirs {
                state.next = k + 1;
                return Chunk::NONE;
            }
            if let Some(Slot::Done(chunk)) = match state.slots.get(&k) {
                Some(Slot::Work) => None,
                None if state.next <= k => None,
                _ => Some(state.slots.remove(&k).unwrap_or(Slot::Done(Chunk::NONE))),
            } {
                return chunk;
            }
            // The time limit is for `wait` alone: a cancelled call's workers claim nothing more.
            state = match draw.done.wait_timeout(state, Duration::from_millis(10)) {
                Ok((state, _)) => state,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

impl<M: Make> Drop for Ahead<M> {
    fn drop(&mut self) {
        let draw = &*self.draw;
        draw.stop.store(true, Ordering::Release);
        let mut state = lock(&draw.state);
        let slots = std::mem::take(&mut state.slots);
        state.next = draw.chunks;
        drop(state);
        drop((slots, self.chunk.take()));
        draw.room.notify_all();
    }
}

#[cfg(test)]
mod tests;
