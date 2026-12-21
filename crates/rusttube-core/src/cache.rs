//! Memory-bounded LRU cache designed for LG webOS 3.5's ~1 GB RAM budget.

use std::borrow::Borrow;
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
        Self {
            max_bytes: max_bytes.max(1024),
            current_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains_key<Q: ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq,
    {
        self.entries.contains_key(key)
    }

    pub fn peek<Q: ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq,
    {
        self.entries.get(key).map(|(v, _)| v)
    }

    pub fn get<Q: ?Sized>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq,
    {
        if !self.entries.contains_key(key) {
            return None;
        }
        let already_mru = self
            .order
            .back()
            .map(|k| k.borrow() == key)
            .unwrap_or(false);
        if !already_mru {
            if let Some(pos) = self.order.iter().position(|k| k.borrow() == key) {
                if let Some(existing) = self.order.remove(pos) {
                    self.order.push_back(existing);
                }
            }
        }
        self.entries.get(key).map(|(v, _)| v)
    }

    pub fn set_max_bytes(&mut self, max_bytes: usize) -> Vec<V> {
        self.set_max_bytes_with_keys(max_bytes)
            .into_iter()
            .map(|(_, v)| v)
            .collect()
    }

    pub fn set_max_bytes_with_keys(&mut self, max_bytes: usize) -> Vec<(K, V)> {
        self.max_bytes = max_bytes.max(1024);
        let mut evicted = Vec::new();
        while self.current_bytes > self.max_bytes {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((val, sz)) = self.entries.remove(&oldest) {
                    self.current_bytes = self.current_bytes.saturating_sub(sz);
                    evicted.push((oldest, val));
                }
            } else {
                break;
            }
        }
        evicted
    }

    pub fn insert(&mut self, key: K, value: V, size_bytes: usize) -> Vec<V> {
        self.insert_with_keys(key, value, size_bytes)
            .into_iter()
            .map(|(_, v)| v)
            .collect()
    }

    pub fn insert_with_keys(&mut self, key: K, value: V, size_bytes: usize) -> Vec<(K, V)> {
        if size_bytes > self.max_bytes {
            return vec![(key, value)];
        }
        let mut evicted = Vec::new();
        if let Some((old_val, old_sz)) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(old_sz);
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
            evicted.push((key.clone(), old_val));
        }
        while self.current_bytes.saturating_add(size_bytes) > self.max_bytes {
            if let Some(oldest) = self.order.pop_front() {
                if let Some((val, sz)) = self.entries.remove(&oldest) {
                    self.current_bytes = self.current_bytes.saturating_sub(sz);
                    evicted.push((oldest, val));
                }
            } else {
                break;
            }
        }
        self.current_bytes = self.current_bytes.saturating_add(size_bytes);
        self.order.push_back(key.clone());
        self.entries.insert(key, (value, size_bytes));
        evicted
    }

    pub fn remove<Q: ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq,
    {
        if let Some((val, sz)) = self.entries.remove(key) {
            self.current_bytes = self.current_bytes.saturating_sub(sz);
            if let Some(pos) = self.order.iter().position(|k| k.borrow() == key) {
                self.order.remove(pos);
            }
            Some(val)
        } else {
            None
        }
    }

    pub fn drain_all(&mut self) -> Vec<V> {
        self.current_bytes = 0;
        self.order.clear();
        self.entries.drain().map(|(_, (v, _))| v).collect()
    }
}


/// Bounded disk-backed LRU cache for encoded thumbnail bytes (pure `std`, atomic writes).
pub struct DiskLruCache {
    dir: std::path::PathBuf,
    max_bytes: u64,
    total_bytes: u64,
    entries: HashMap<String, u64>,
    order: VecDeque<String>,
}

impl DiskLruCache {
    pub fn open(dir: std::path::PathBuf, max_bytes: u64) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let mut cache = Self {
            dir: dir.clone(),
            max_bytes: max_bytes.max(64 * 1024),
            total_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        };
        let mut found: Vec<(std::time::SystemTime, String, u64)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let path = ent.path();
                let name = match ent.file_name().into_string() {
                    Ok(n) => n,
                    Err(_) => continue,
                };
                if name.contains(".tmp.") {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                if !name.ends_with(".bin") {
                    continue;
                }
                if let Ok(meta) = ent.metadata() {
                    if meta.is_file() {
                        let sz = meta.len();
                        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                        found.push((mtime, name, sz));
                    }
                }
            }
        }
        found.sort_by_key(|(mt, _, _)| *mt);
        for (_, name, sz) in found {
            cache.total_bytes = cache.total_bytes.saturating_add(sz);
            cache.order.push_back(name.clone());
            cache.entries.insert(name, sz);
        }
        cache.evict_if_needed();
        cache
    }

    fn key_filename(key: &str) -> String {
        let hex = crate::sha256::sha256_hex(key.as_bytes());
        format!("{}.bin", &hex[..32])
    }

    fn evict_if_needed(&mut self) {
        while self.total_bytes > self.max_bytes {
            if let Some(oldest) = self.order.pop_front() {
                if let Some(sz) = self.entries.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(sz);
                    let _ = std::fs::remove_file(self.dir.join(&oldest));
                }
            } else {
                break;
            }
        }
    }

    pub fn get(&mut self, key: &str) -> Option<Vec<u8>> {
        let fname = Self::key_filename(key);
        if !self.entries.contains_key(&fname) {
            return None;
        }
        let path = self.dir.join(&fname);
        match std::fs::read(&path) {
            Ok(bytes) => {
                let already_mru = self.order.back().map(|k| k == &fname).unwrap_or(false);
                if !already_mru {
                    if let Some(pos) = self.order.iter().position(|k| k == &fname) {
                        if let Some(existing) = self.order.remove(pos) {
                            self.order.push_back(existing);
                        }
                    }
                }
                Some(bytes)
            }
            Err(_) => {
                if let Some(sz) = self.entries.remove(&fname) {
                    self.total_bytes = self.total_bytes.saturating_sub(sz);
                }
                if let Some(pos) = self.order.iter().position(|k| k == &fname) {
                    self.order.remove(pos);
                }
                None
            }
        }
    }

    pub fn put(&mut self, key: &str, bytes: &[u8]) {
        let sz = bytes.len() as u64;
        if sz == 0 || sz > self.max_bytes {
            return;
        }
        let fname = Self::key_filename(key);
        let final_path = self.dir.join(&fname);
        let tmp_name = format!("{}.tmp.{}", fname, std::process::id());
        let tmp_path = self.dir.join(tmp_name);
        let wrote = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp_path)?;
            f.write_all(bytes)?;
            f.flush()?;
            std::fs::rename(&tmp_path, &final_path)?;
            Ok(())
        })();
        if wrote.is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return;
        }
        if let Some(old_sz) = self.entries.remove(&fname) {
            self.total_bytes = self.total_bytes.saturating_sub(old_sz);
            if let Some(pos) = self.order.iter().position(|k| k == &fname) {
                self.order.remove(pos);
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(sz);
        self.order.push_back(fname.clone());
        self.entries.insert(fname, sz);
        self.evict_if_needed();
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lru_eviction_respects_budget() {
        let mut cache = ByteBoundedLru::new(2048);
        cache.insert("a".to_string(), vec![0u8; 1024], 1024);
        cache.insert("b".to_string(), vec![0u8; 1024], 1024);
        assert!(cache.contains_key("a"));
        assert!(cache.get("a").is_some());
        let evicted = cache.insert_with_keys("c".to_string(), vec![0u8; 1024], 1024);
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].0, "b");
        assert!(cache.get("b").is_none());
    }

    #[test]
    fn test_disk_lru_cache_put_get_evict() {
        let dir = std::env::temp_dir().join(format!("rt_disk_lru_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cache = DiskLruCache::open(dir.clone(), 64 * 1024);
        let b1 = vec![1u8; 32 * 1024];
        let b2 = vec![2u8; 32 * 1024];
        let b3 = vec![3u8; 32 * 1024];
        cache.put("k1", &b1);
        cache.put("k2", &b2);
        assert_eq!(cache.get("k1").as_deref(), Some(b1.as_slice()));
        cache.put("k3", &b3);
        // k2 was least recently used and must be evicted
        assert!(cache.get("k2").is_none());
        assert_eq!(cache.get("k1").as_deref(), Some(b1.as_slice()));
        assert_eq!(cache.get("k3").as_deref(), Some(b3.as_slice()));
        assert!(cache.total_bytes() <= 64 * 1024);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
