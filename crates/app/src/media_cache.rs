//! Bounded in-memory texture cache.
//!
//! Avatars and timeline thumbnails are requested lazily from the live backend at
//! 2× their display size, decoded on the UI thread, and kept in a small LRU-ish
//! cache so scrolling does not issue a request per bind. The cache is generic
//! over the value type so eviction can be unit-tested without a display.

use std::collections::{HashMap, HashSet, VecDeque};

pub struct BoundedCache<T> {
    map: HashMap<String, T>,
    order: VecDeque<String>,
    failed: HashSet<String>,
    cap: usize,
}

impl<T> BoundedCache<T> {
    pub fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            failed: HashSet::new(),
            cap: cap.max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn failed(&self, key: &str) -> bool {
        self.failed.contains(key)
    }

    pub fn mark_failed(&mut self, key: String) {
        self.failed.insert(key);
    }

    /// Look up and mark as recently used.
    pub fn get(&mut self, key: &str) -> Option<&T> {
        if !self.map.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.map.get(key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    pub fn insert(&mut self, key: String, value: T) {
        if self.map.insert(key.clone(), value).is_none() {
            self.order.push_back(key.clone());
        } else {
            self.touch(&key);
        }
        self.evict();
    }

    pub fn remove(&mut self, key: &str) -> Option<T> {
        self.order.retain(|k| k != key);
        self.map.remove(key)
    }

    /// Drop every entry whose key starts with `prefix` (used by the viewer to
    /// release its full-size textures when it closes).
    pub fn remove_prefix(&mut self, prefix: &str) -> usize {
        let keys: Vec<String> = self
            .map
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        for key in &keys {
            self.remove(key);
        }
        keys.len()
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            if let Some(k) = self.order.remove(pos) {
                self.order.push_back(k);
            }
        }
    }

    fn evict(&mut self) {
        while self.map.len() > self.cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.map.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_and_bounds_memory() {
        let mut cache = BoundedCache::new(3);
        cache.insert("a".into(), 1);
        cache.insert("b".into(), 2);
        cache.insert("c".into(), 3);
        assert_eq!(cache.len(), 3);

        // touch "a" so "b" becomes the oldest
        assert_eq!(cache.get("a"), Some(&1));
        cache.insert("d".into(), 4);

        assert_eq!(cache.len(), 3);
        assert!(cache.contains("a"));
        assert!(!cache.contains("b"));
        assert!(cache.contains("c"));
        assert!(cache.contains("d"));
    }

    #[test]
    fn failed_requests_are_remembered_without_storing_a_value() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(2);
        cache.mark_failed("mxc://bad".into());
        assert!(cache.failed("mxc://bad"));
        assert_eq!(cache.len(), 0);
        assert!(!cache.failed("mxc://good"));
    }

    #[test]
    fn reinsert_does_not_duplicate() {
        let mut cache = BoundedCache::new(2);
        cache.insert("k".into(), 1);
        cache.insert("k".into(), 2);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("k"), Some(&2));
    }
}
