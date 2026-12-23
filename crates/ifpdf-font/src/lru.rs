//! An LRU with a capacity in bytes. The eviction order is by an access counter, deterministic.
//!

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

struct Item<V> {
    value: V,
    weight: usize,
    stamp: u64,
}

pub(crate) struct Lru<K, V> {
    map: HashMap<K, Item<V>>,
    order: BTreeMap<u64, K>,
    clock: u64,
    bytes: usize,
}

impl<K: Clone + Eq + Hash, V> Lru<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: BTreeMap::new(),
            clock: 0,
            bytes: 0,
        }
    }

    /// Bytes in the cache.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// A value with an access mark.
    pub(crate) fn get(&mut self, key: &K) -> Option<&mut V> {
        let item = self.map.get_mut(key)?;
        self.order.remove(&item.stamp);
        self.clock += 1;
        item.stamp = self.clock;
        self.order.insert(self.clock, key.clone());
        Some(&mut item.value)
    }

    pub(crate) fn insert(&mut self, key: K, value: V, weight: usize) {
        self.remove(&key);
        self.clock += 1;
        self.order.insert(self.clock, key.clone());
        self.bytes += weight;
        self.map.insert(
            key,
            Item {
                value,
                weight,
                stamp: self.clock,
            },
        );
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        let item = self.map.remove(key)?;
        self.order.remove(&item.stamp);
        self.bytes -= item.weight;
        Some(item.value)
    }

    /// Evict the oldest while the bytes exceed `capacity`; `keep` is not evicted.
    pub(crate) fn shrink(&mut self, capacity: usize, keep: Option<&K>) {
        while self.bytes > capacity {
            let victim = self.order.values().find(|k| keep != Some(*k)).cloned();
            match victim {
                Some(k) => {
                    self.remove(&k);
                }
                None => break,
            }
        }
    }
}
