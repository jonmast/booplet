//! A bounded, least-recently-used cache for decoded media handles.
//!
//! Avatars and timeline thumbnails are requested lazily and kept in a small
//! cache so scrolling does not issue a request per bind. The cache is generic
//! over the value type (`Pixels`, a texture handle, a decoded RGBA buffer) so
//! eviction is unit-tested without a display or a GPU.
//!
//! Converted from the GTK app's `media_cache.rs` so both UIs share one policy:
//! failed keys are remembered and never retried in a loop, and the cache is
//! bounded by entry count (the port bounds bytes in the media package).
//!
//! [`WeightedCache`] is the byte-weighted variant for media whose entries vary
//! from tens of kilobytes (an avatar) to megabytes (a bubble); it leaves
//! [`BoundedCache`]'s entry-count behaviour untouched for its existing users.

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

    pub fn clear_failures(&mut self) {
        self.failed.clear();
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

    /// Look up without marking it recently used: a view building a frame asks
    /// for hundreds of handles and must not reorder the LRU as a side effect.
    pub fn peek(&self, key: &str) -> Option<&T> {
        self.map.get(key)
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

    /// Drop every entry whose key starts with `prefix` (the viewer releases its
    /// full-size textures when it closes).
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
        let mut cache: BoundedCache<u32> = BoundedCache::new(2);
        cache.insert("k".into(), 1);
        cache.insert("k".into(), 2);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("k"), Some(&2));
    }

    #[test]
    fn prefix_removal_releases_a_viewer() {
        let mut cache = BoundedCache::new(8);
        cache.insert("media:a:640".into(), 1);
        cache.insert("media:a:1280".into(), 2);
        cache.insert("avatar:a:32".into(), 3);
        assert_eq!(cache.remove_prefix("media:a:"), 2);
        assert_eq!(cache.len(), 1);
        assert!(cache.contains("avatar:a:32"));
    }
}

/// A least-recently-used cache bounded by **decoded bytes**, with an optional
/// entry cap as a safety net.
///
/// [`BoundedCache`] counts entries, which is the right policy for uniformly
/// sized handles (the inbox's procedural avatars). Timeline media is not
/// uniform: a 720 px bubble is megabytes, a 40 px room avatar is tens of
/// kilobytes. Counting entries let a screenful of small avatars evict every
/// bubble one-for-one, so scrolling back refetched the pictures. This cache is
/// the byte-weighted variant; `BoundedCache` keeps its entry-count behaviour.
///
/// The caller supplies each entry's weight (the decoded RGBA bytes it costs,
/// mip chain included). An entry heavier than the whole budget is refused: it
/// would evict everything and still not fit.
pub struct WeightedCache<T> {
    map: HashMap<String, T>,
    order: VecDeque<String>,
    weights: HashMap<String, usize>,
    failed: HashSet<String>,
    total: usize,
    max_entries: usize,
    max_bytes: usize,
    evicted: usize,
}

impl<T> WeightedCache<T> {
    /// `max_entries` is a safety cap; pass [`usize::MAX`] to bound by bytes
    /// only. `max_bytes` is the real budget.
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            weights: HashMap::new(),
            failed: HashSet::new(),
            total: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            evicted: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Decoded bytes held, by the weights the caller supplied.
    pub fn bytes(&self) -> usize {
        self.total
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn evicted(&self) -> usize {
        self.evicted
    }

    pub fn failed(&self, key: &str) -> bool {
        self.failed.contains(key)
    }

    pub fn mark_failed(&mut self, key: String) {
        self.failed.insert(key);
    }

    pub fn clear_failures(&mut self) {
        self.failed.clear();
    }

    /// Look up and mark as recently used.
    pub fn get(&mut self, key: &str) -> Option<&T> {
        if !self.map.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.map.get(key)
    }

    /// Look up without touching the LRU order: a view building a frame asks for
    /// hundreds of handles and must not reorder the cache as a side effect.
    pub fn peek(&self, key: &str) -> Option<&T> {
        self.map.get(key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// Mark `key` recently used. A plan calls this for the rows that are on
    /// screen, so prefetched neighbours (inserted later) cannot push them out.
    pub fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            if let Some(k) = self.order.remove(pos) {
                self.order.push_back(k);
            }
        }
    }

    /// Insert a `weight`-byte entry, evicting least-recently-used entries until
    /// both caps hold. Returns false when the entry alone is over budget.
    pub fn insert(&mut self, key: String, value: T, weight: usize) -> bool {
        let weight = weight.max(1);
        if weight > self.max_bytes {
            self.evicted += 1;
            return false;
        }
        if self.map.contains_key(&key) {
            self.remove(&key);
        }
        self.map.insert(key.clone(), value);
        self.weights.insert(key.clone(), weight);
        self.order.push_back(key);
        self.total = self.total.saturating_add(weight);
        self.evict();
        true
    }

    pub fn remove(&mut self, key: &str) -> Option<T> {
        self.order.retain(|k| k != key);
        if let Some(weight) = self.weights.remove(key) {
            self.total = self.total.saturating_sub(weight);
        }
        self.map.remove(key)
    }

    /// Drop every entry whose key starts with `prefix`.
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

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.weights.clear();
        self.total = 0;
    }

    fn evict(&mut self) {
        while self.map.len() > self.max_entries || self.total > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if self.map.remove(&oldest).is_some() {
                self.evicted += 1;
            }
            if let Some(weight) = self.weights.remove(&oldest) {
                self.total = self.total.saturating_sub(weight);
            }
        }
    }
}

#[cfg(test)]
mod weighted_tests {
    use super::*;

    #[test]
    fn bytes_bound_the_cache_not_the_entry_count() {
        // 100 bubbles of 1 MB cannot all stay; 1,000 tiny avatars can.
        let mut cache: WeightedCache<u32> = WeightedCache::new(usize::MAX, 4 << 20);
        for i in 0..100 {
            cache.insert(format!("bubble-{i}"), i, 1 << 20);
        }
        assert!(cache.bytes() <= 4 << 20, "kept {} bytes", cache.bytes());
        assert_eq!(cache.len(), 4, "the four most recent bubbles");
        for i in 0..1_000 {
            cache.insert(format!("avatar-{i}"), i, 4 << 10);
        }
        assert!(cache.bytes() <= 4 << 20);
        assert!(
            cache.evicted() >= 100,
            "the bubbles made room as the avatars arrived"
        );
    }

    #[test]
    fn a_small_texture_does_not_evict_a_big_one_before_the_budget_is_full() {
        let mut cache: WeightedCache<u32> = WeightedCache::new(usize::MAX, 10 << 20);
        cache.insert("bubble".into(), 1, 8 << 20);
        for i in 0..100 {
            cache.insert(format!("avatar-{i}"), i, 16 << 10);
        }
        assert!(
            cache.contains("bubble"),
            "1.6 MB of avatars must not evict an 8 MB bubble from a 10 MB budget"
        );
        assert!(cache.bytes() <= 10 << 20);
    }

    #[test]
    fn touching_keeps_an_on_screen_texture_through_a_prefetch_burst() {
        let mut cache: WeightedCache<u32> = WeightedCache::new(usize::MAX, 3 << 20);
        cache.insert("visible".into(), 1, 1 << 20);
        cache.insert("prefetch-a".into(), 2, 1 << 20);
        // The plan refreshes the visible rows: they are what the reader sees.
        cache.touch("visible");
        cache.insert("prefetch-b".into(), 3, 1 << 20);
        cache.insert("prefetch-c".into(), 4, 1 << 20);
        assert!(cache.contains("visible"), "the on-screen row survives");
        assert!(!cache.contains("prefetch-a"), "the oldest prefetch went");
        assert!(cache.bytes() <= 3 << 20);
    }

    #[test]
    fn an_entry_larger_than_the_budget_is_refused() {
        let mut cache: WeightedCache<u32> = WeightedCache::new(usize::MAX, 1 << 20);
        assert!(cache.insert("ok".into(), 1, 1 << 19));
        assert!(
            !cache.insert("huge".into(), 2, 2 << 20),
            "over budget alone"
        );
        assert!(cache.contains("ok"), "the refusal evicted nothing");
        assert_eq!(cache.bytes(), 1 << 19);
    }

    #[test]
    fn the_entry_cap_is_only_a_safety_net() {
        let mut cache: WeightedCache<u32> = WeightedCache::new(2, 1 << 30);
        for i in 0..3 {
            cache.insert(format!("tiny-{i}"), i, 1);
        }
        assert_eq!(cache.len(), 2, "the safety cap still bounds the map");
        assert_eq!(cache.bytes(), 2);
    }
}
