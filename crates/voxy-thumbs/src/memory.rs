//! Byte-bounded LRU of finished thumbnails (design note §7).

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// Something whose memory cost is known.
pub trait ByteSize {
    fn byte_size(&self) -> u64;
}

impl<T: ByteSize> ByteSize for std::sync::Arc<T> {
    fn byte_size(&self) -> u64 {
        (**self).byte_size()
    }
}

/// An LRU cache bounded by the total [`ByteSize`] of its values. An entry
/// larger than the whole budget is not kept.
#[derive(Debug)]
pub struct ByteLru<K, V> {
    limit: u64,
    used: u64,
    tick: u64,
    entries: HashMap<K, (V, u64, u64)>,
    /// Last use → key, oldest first.
    order: BTreeMap<u64, K>,
}

impl<K: Hash + Eq + Clone, V: ByteSize + Clone> ByteLru<K, V> {
    pub fn new(limit_bytes: u64) -> Self {
        ByteLru {
            limit: limit_bytes,
            used: 0,
            tick: 0,
            entries: HashMap::new(),
            order: BTreeMap::new(),
        }
    }

    pub fn limit(&self) -> u64 {
        self.limit
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// The value for `key`, marking it most recently used.
    pub fn get(&mut self, key: &K) -> Option<V> {
        let tick = self.next_tick();
        let (value, _, last) = self.entries.get_mut(key)?;
        self.order.remove(last);
        *last = tick;
        self.order.insert(tick, key.clone());
        Some(value.clone())
    }

    /// Whether `key` is cached, without changing its age.
    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Inserts (or replaces) `key`, then evicts the oldest entries until the
    /// total fits the budget.
    pub fn insert(&mut self, key: K, value: V) {
        self.remove(&key);
        let size = value.byte_size();
        if size > self.limit {
            return;
        }
        let tick = self.next_tick();
        self.used += size;
        self.order.insert(tick, key.clone());
        self.entries.insert(key, (value, size, tick));
        while self.used > self.limit {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some((_, size, _)) = self.entries.remove(&oldest) {
                self.used -= size;
            }
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let (value, size, tick) = self.entries.remove(key)?;
        self.order.remove(&tick);
        self.used -= size;
        Some(value)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Blob(u64);
    impl ByteSize for Blob {
        fn byte_size(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn byte_bound_is_respected() {
        let mut lru = ByteLru::new(100);
        for i in 0..50u32 {
            lru.insert(i, Blob(30));
            assert!(lru.used() <= 100, "{}", lru.used());
        }
        assert_eq!(lru.len(), 3);
        assert_eq!(lru.used(), 90);
    }

    #[test]
    fn evicts_least_recently_used_first() {
        let mut lru = ByteLru::new(100);
        lru.insert("a", Blob(40));
        lru.insert("b", Blob(40));
        // Touch "a": "b" is now the oldest.
        assert_eq!(lru.get(&"a"), Some(Blob(40)));
        lru.insert("c", Blob(40));
        assert!(lru.contains(&"a"));
        assert!(!lru.contains(&"b"));
        assert!(lru.contains(&"c"));
    }

    #[test]
    fn replacing_updates_size_and_oversized_is_dropped() {
        let mut lru = ByteLru::new(100);
        lru.insert(1, Blob(60));
        lru.insert(1, Blob(10));
        assert_eq!(lru.used(), 10);
        lru.insert(2, Blob(101));
        assert!(!lru.contains(&2));
        assert_eq!(lru.used(), 10);
        assert_eq!(lru.remove(&1), Some(Blob(10)));
        assert!(lru.is_empty());
        assert_eq!(lru.used(), 0);
    }
}
