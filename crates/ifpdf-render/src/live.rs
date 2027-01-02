//! A list of values that live as long as their holders, in the order they came.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

/// The most entries that every sweep looks at all of.
const FEW: usize = 16;

/// Values by their holders. A [`Weak`] of an entry keeps the address of its holder taken, so an
/// address names one holder as long as the entry stands.
pub(crate) struct Live<H, T> {
    /// By their numbers, each one more than the last: a sweep moves none.
    entries: BTreeMap<usize, (Weak<H>, T)>,
    /// The number of the last entry of each holder, by its address.
    at: HashMap<usize, usize>,
    next: usize,
    /// How many entries the last full sweep left.
    left: usize,
    /// The entries the sweeps looked at.
    #[cfg(test)]
    pub(crate) seen: u64,
}

impl<H, T> Live<H, T> {
    pub(crate) fn new() -> Live<H, T> {
        Live {
            entries: BTreeMap::new(),
            at: HashMap::new(),
            next: 0,
            left: 0,
            #[cfg(test)]
            seen: 0,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// A value of `holder`, which from here on answers for it; its number.
    pub(crate) fn push(&mut self, holder: Weak<H>, value: T) -> usize {
        let number = self.next;
        self.next += 1;
        self.at.insert(holder.as_ptr() as usize, number);
        self.entries.insert(number, (holder, value));
        number
    }

    /// The number of the last entry of `holder`.
    pub(crate) fn number(&self, holder: &Arc<H>) -> Option<usize> {
        self.at.get(&(Arc::as_ptr(holder) as usize)).copied()
    }

    pub(crate) fn get(&self, number: usize) -> Option<&T> {
        self.entries.get(&number).map(|(_, value)| value)
    }

    pub(crate) fn get_mut(&mut self, number: usize) -> Option<&mut T> {
        self.entries.get_mut(&number).map(|(_, value)| value)
    }

    /// The last value of `holder`.
    pub(crate) fn of(&self, holder: &Arc<H>) -> Option<&T> {
        self.get(self.number(holder)?)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.at.clear();
        self.left = 0;
    }

    /// All values, in the order they came.
    pub(crate) fn into_values(self) -> impl Iterator<Item = T> {
        self.entries.into_values().map(|(_, value)| value)
    }

    /// Drops entries whose holder is gone and gives their numbers and values to `dead`. Holders die
    /// in the order of `Q`, the newest first, so it goes from the newest entry back until it meets
    /// two live ones in a row: under one, a dead one may lie that a `gs` of the same level
    /// replaced. It looks at all of them while they are few, and when they have doubled since it
    /// did so last, so the list is never longer than twice what was alive then.
    pub(crate) fn sweep(&mut self, mut dead: impl FnMut(usize, T)) {
        let len = self.entries.len();
        let whole = len <= FEW || len >= self.left.saturating_mul(2);
        let mut alive = 0;
        let mut gone = Vec::new();
        for (&number, (holder, _)) in self.entries.iter().rev() {
            #[cfg(test)]
            {
                self.seen += 1;
            }
            if holder.strong_count() == 0 {
                gone.push(number);
                alive = 0;
                continue;
            }
            alive += 1;
            if alive == 2 && !whole {
                break;
            }
        }
        for number in gone {
            let Some((holder, value)) = self.entries.remove(&number) else {
                continue;
            };
            let at = holder.as_ptr() as usize;
            if self.at.get(&at) == Some(&number) {
                self.at.remove(&at);
            }
            dead(number, value);
        }
        if whole {
            self.left = self.entries.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random, the same in every run.
    fn random(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        *seed >> 33
    }

    /// 1,000 live holders and 10,000 sweeps: a sweep looks at the newest two, not at all of them,
    /// and the last entry of a holder is found in one step.
    #[test]
    fn sweep_does_not_walk_the_live() {
        let mut live = Live::new();
        let holders: Vec<Arc<usize>> = (0..1000).map(Arc::new).collect();
        for holder in &holders {
            live.push(Arc::downgrade(holder), **holder);
            live.sweep(|_, _| panic!("none is dead"));
        }
        let built = live.seen;
        assert!(built <= 8 * 1000, "{built}");
        for _ in 0..10_000 {
            live.sweep(|_, _| panic!("none is dead"));
        }
        let swept = live.seen - built;
        assert!(swept <= 2 * 10_000 + 1000, "{swept}");
        assert!(holders.iter().all(|h| live.of(h) == Some(&**h)));
    }

    /// Random `q`, `Q` and replacements of the value of a level: with at most 16 entries each sweep
    /// drops what a scan of all would at the same call.
    #[test]
    fn few_die_at_once() {
        let mut seed = 7;
        for _ in 0..200 {
            let mut live = Live::new();
            let mut levels: Vec<Option<Arc<u64>>> = vec![None];
            for step in 0..200 {
                match random(&mut seed) % 3 {
                    0 if levels.iter().flatten().count() < 15 => levels.push(None),
                    1 if levels.len() > 1 => drop(levels.pop()),
                    _ => {
                        let holder = Arc::new(step);
                        live.push(Arc::downgrade(&holder), step);
                        if let Some(level) = levels.last_mut() {
                            *level = Some(holder);
                        }
                    }
                }
                live.sweep(|_, _| {});
                let alive: Vec<u64> = levels.iter().flatten().map(|h| **h).collect();
                let left: Vec<u64> = live.entries.values().map(|(_, v)| *v).collect();
                assert_eq!(left, alive);
            }
        }
    }

    /// Past 16 entries `q`, `Q` and one replacement at the top level are seen at once; a dead entry
    /// under two live ones waits, and goes once the list has doubled.
    #[test]
    fn many_die_in_their_order() {
        let mut live = Live::new();
        let mut levels = Vec::new();
        let add = |live: &mut Live<u64, u64>, levels: &mut Vec<Arc<u64>>, v| {
            let holder = Arc::new(v);
            live.push(Arc::downgrade(&holder), v);
            levels.push(holder);
        };
        for v in 0..40 {
            add(&mut live, &mut levels, v);
            live.sweep(|_, _| {});
        }
        let replaced = levels.pop();
        add(&mut live, &mut levels, 100);
        drop(replaced);
        let mut dead = Vec::new();
        live.sweep(|_, v| dead.push(v));
        assert_eq!(dead, [39], "the one that was replaced, under its successor");
        for expect in [100, 38, 37] {
            drop(levels.pop());
            let mut dead = Vec::new();
            live.sweep(|_, v| dead.push(v));
            assert_eq!(dead, [expect]);
        }
        // Dead in the middle: no order of `Q` gives it.
        drop(levels.remove(5));
        live.sweep(|_, _| panic!("under live ones"));
        let mut dead = Vec::new();
        for v in 200..300 {
            add(&mut live, &mut levels, v);
            live.sweep(|_, v| dead.push(v));
        }
        assert_eq!(dead, [5]);
        assert_eq!(live.entries.len(), levels.len());
    }
}
