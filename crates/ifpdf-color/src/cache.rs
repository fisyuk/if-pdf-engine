//! The page colour conversion cache (brief R7, R14): prepared spaces, functions, profiles and links
//! of the file. Memory by an estimate; beyond `Limits::cache` — LRU eviction by the order of access
//! (deterministic: an access counter, no time); a record larger than the limit — `Limit`.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_model::ObjId;

use crate::Error;

/// The key of a record.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Key {
    /// Space: the address of `Arc<ColorSpace>`; the record holds the `Arc` itself, the address is
    /// not reused while the record is alive.
    Space(usize),
    /// A space without its own object — DeviceGray (0), DeviceRGB (1), DeviceCMYK (2): by kind, not
    /// by address (`g`, `rg`, `k` give a new `Arc` on every operator; diff review of step 4, item
    /// 1).
    Device(u8),
    Function(ObjId),
    Profile(ObjId),
    /// A profile the engine holds, not a file object ([`crate::held_profile`]): by its bytes.
    Held(Arc<[u8]>),
    /// File link: profile bytes, intent, input model.
    Link(Arc<[u8]>, u8, u8),
    /// A record for a target other than 'plates' (brief S1-20, R9): the key of the target and the
    /// key of the record.
    Targeted(Arc<[u8]>, Box<Key>),
    /// Group target link: source bytes, destination bytes, intent, input model.
    TargetLink(Arc<[u8]>, Arc<[u8]>, u8, u8),
}

struct Entry<V> {
    value: V,
    memory: usize,
    tick: u64,
}

pub(crate) struct Cache<V> {
    entries: BTreeMap<Key, Entry<V>>,
    order: BTreeMap<u64, Key>,
    tick: u64,
    total: usize,
    limit: usize,
    peak: usize,
}

impl<V> Cache<V> {
    pub(crate) fn new(limit: usize) -> Cache<V> {
        Cache {
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            total: 0,
            limit,
            peak: 0,
        }
    }

    /// Take a record (an access); the caller puts it back with [`Cache::put`].
    pub(crate) fn take(&mut self, key: &Key) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.tick);
        self.total -= entry.memory;
        Some(entry.value)
    }

    /// Look at a record with an access.
    pub(crate) fn get(&mut self, key: &Key) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.tick);
        entry.tick = tick;
        self.order.insert(tick, key.clone());
        Some(&entry.value)
    }

    /// Put a record: a record larger than the limit — `Limit`; otherwise the oldest ones are
    /// evicted until the sum fits into the limit.
    pub(crate) fn put(&mut self, key: Key, value: V, memory: usize) -> Result<(), Error> {
        if memory > self.limit {
            return Err(Error::Limit {
                what: "cache",
                need: memory as u64,
                limit: self.limit as u64,
            });
        }
        if let Some(old) = self.take(&key) {
            drop(old);
        }
        while self.total + memory > self.limit {
            let Some((&tick, _)) = self.order.iter().next() else {
                break;
            };
            if let Some(key) = self.order.remove(&tick)
                && let Some(entry) = self.entries.remove(&key)
            {
                self.total -= entry.memory;
            }
        }
        self.tick += 1;
        self.order.insert(self.tick, key.clone());
        self.entries.insert(
            key,
            Entry {
                value,
                memory,
                tick: self.tick,
            },
        );
        self.total += memory;
        self.peak = self.peak.max(self.total);
        Ok(())
    }

    /// The largest sum of memory per page.
    pub(crate) fn peak(&self) -> usize {
        self.peak
    }

    /// The sum of the memory of the records now.
    pub(crate) fn total(&self) -> usize {
        self.total
    }
}
