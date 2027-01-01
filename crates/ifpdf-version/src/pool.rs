//! The parallel step: the conversions of images and font programs and the search of the content on
//! every core, their results in the order of the objects.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// The decoded bytes of the images in work together, or what the search of the content holds. One
/// item larger than it runs alone.
pub(crate) const ROOM: u64 = 512 << 20;

/// The bytes a thread reads of one item before it takes the room, or 8 times the stored bytes where
/// that is more: an ordinary item stays within them.
const SMALL: u64 = 64 << 20;

/// The bytes in work; [`Room::take`] waits until its bytes fit.
pub(crate) struct Room {
    used: Mutex<u64>,
    freed: Condvar,
    /// [`SMALL`], another in a test.
    pub(crate) small: u64,
}

impl Default for Room {
    fn default() -> Room {
        Room {
            used: Mutex::default(),
            freed: Condvar::new(),
            small: SMALL,
        }
    }
}

/// The bytes taken; they are back at the drop.
pub(crate) struct Taken<'a> {
    room: &'a Room,
    bytes: u64,
}

fn lock(mutex: &Mutex<u64>) -> MutexGuard<'_, u64> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Room {
    /// Takes `bytes`, at most [`ROOM`]: more than the room is the whole of it. A thread takes once
    /// at a time, so a wait always ends.
    pub(crate) fn take(&self, bytes: u64) -> Taken<'_> {
        let bytes = bytes.min(ROOM);
        let mut used = lock(&self.used);
        while used.saturating_add(bytes) > ROOM {
            used = self
                .freed
                .wait(used)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *used += bytes;
        Taken { room: self, bytes }
    }

    /// Reads an item of `stored` bytes that may decode to `full` ones: first within a small budget,
    /// which many threads may hold at one time. Where that was `spent`, once more with the full one
    /// in the whole room, which is held to the end of the item: the caller takes no other then. It
    /// gives the reading, its budget and the room.
    pub(crate) fn read<R>(
        &self,
        stored: u64,
        full: u64,
        mut read: impl FnMut(u64) -> R,
        spent: impl Fn(&R) -> bool,
    ) -> (R, u64, Option<Taken<'_>>) {
        let small = self.small.max(stored.saturating_mul(8));
        if small >= full {
            return (read(full), full, None);
        }
        let first = read(small);
        if !spent(&first) {
            return (first, small, None);
        }
        drop(first);
        let taken = self.take(ROOM);
        (read(full), full, Some(taken))
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        let mut used = lock(&self.room.used);
        *used = used.saturating_sub(self.bytes);
        drop(used);
        self.room.freed.notify_all();
    }
}

/// `work` on every item, `threads` at once, each with its own state of `state`. The results are in
/// the order of the items; the error is that of the first item in this order that fails, whatever
/// the threads: an item after a failed one is passed over, one before it is not. That holds where
/// `work` answers by the item alone; a sum over the items (the limit `image_work` of the images)
/// is met by any of them, so such an error names none.
pub(crate) fn each<T, S, R, E>(
    items: &[T],
    threads: usize,
    state: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, &T) -> Result<R, E> + Sync,
) -> Result<Vec<R>, E>
where
    T: Sync,
    R: Send,
    E: Send,
{
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(usize::MAX);
    let run = || {
        let mut out = Vec::new();
        let mut state = state();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(at) else {
                return out;
            };
            if at > failed.load(Ordering::Relaxed) {
                continue;
            }
            let result = work(&mut state, item);
            if result.is_err() {
                failed.fetch_min(at, Ordering::Relaxed);
            }
            out.push((at, result));
        }
    };
    let threads = threads.min(items.len()).max(1);
    let mut found = if threads == 1 {
        run()
    } else {
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
            workers
                .into_iter()
                .flat_map(|worker| match worker.join() {
                    Ok(out) => out,
                    Err(panic) => std::panic::resume_unwind(panic),
                })
                .collect()
        })
    };
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, result)| result).collect()
}
