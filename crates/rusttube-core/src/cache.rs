//! Memory-bounded LRU cache designed for LG webOS 3.5's ~1 GB RAM budget.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

pub struct ByteBoundedLru<K, V> {
    max_bytes: usize,
    current_bytes: usize,
    entries: HashMap<K, (V, usize)>,
    order: VecDeque<K>,
}

impl<K: Eq + Hash + Clone, V> ByteBoundedLru<K, V> {
    pub fn new(max_bytes: usize) -> Self {
        Self { max_bytes: max_bytes.max(1024), current_bytes: 0, entries: HashMap::new(), order: VecDeque::new() }
    }
    pub fn current_bytes(&self) -> usize { self.current_bytes }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub fn contains_key(&self, key: &K) -> bool { self.entries.contains_key(key) }
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(v, _)| v)
    }
    pub fn get(&mut self, key: &K) -> Option<&V> {
        if self.entries.contains_key(key) {
            self.order.retain(|k| k != key);
            self.order.push_back(key.clone());
            self.entries.get(key).map(|(v, _)| v)
        } else { None }
    }
    pub fn set_max_bytes(&mut self, max_bytes: usize) -> Vec<V> {
        self.max_bytes = max_bytes.max(1024);
        let mut evicted = Vec::new();
        while self.current_bytes > self.max_bytes {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((val, sz)) = self.entries.remove(&oldest) {
                    self.current_bytes = self.current_bytes.saturating_sub(sz);
                    evicted.push(val);
                }
            } else { break; }
        }
        evicted
    }
    pub fn insert(&mut self, key: K, value: V, size_bytes: usize) -> Vec<V> {
        let mut evicted = Vec::new();
        if let Some((old_val, old_sz)) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(old_sz);
            self.order.retain(|k| k != &key);
            evicted.push(old_val);
        }
        while self.current_bytes + size_bytes > self.max_bytes {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((val, sz)) = self.entries.remove(&oldest) {
                    self.current_bytes = self.current_bytes.saturating_sub(sz);
                    evicted.push(val);
                }
            } else { break; }
        }
        self.current_bytes += size_bytes;
        self.order.push_back(key.clone());
        self.entries.insert(key, (value, size_bytes));
        evicted
    }
    pub fn drain_all(&mut self) -> Vec<V> {
        self.current_bytes = 0;
        self.order.clear();
        self.entries.drain().map(|(_, (v, _))| v).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_lru_eviction_respects_budget() {
        let mut cache = ByteBoundedLru::new(2048);
        cache.insert("a", vec![0u8; 1024], 1024);
        cache.insert("b", vec![0u8; 1024], 1024);
        assert!(cache.get(&"a").is_some());
        let evicted = cache.insert("c", vec![0u8; 1024], 1024);
        assert_eq!(evicted.len(), 1);
        assert!(cache.get(&"b").is_none());
    }
}
