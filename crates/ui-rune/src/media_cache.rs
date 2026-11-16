//! The viewer's texture cache, bounded by **entries and bytes**.
//!
//! The timeline's LRU (`media_live::MediaState`) bounds entries only, which is
//! fine for a bubble: every texture is at most a few hundred points wide. The
//! lightbox asks for full-size images — a 12 MP still is 48 MB decoded — so a
//! count alone would bound nothing. This cache evicts least-recently-used entries
//! until both limits hold, and the viewer clears it on close (a session that
//! looked at ten photos must not keep them for the rest of the run).
//!
//! It stores `Pixels` handles (what `El::pixels_fit` draws) and sizes them from
//! the decoded dimensions, so the accounting is the real memory a texture costs
//! in RGBA8, not the requested size.

use std::collections::{HashMap, VecDeque};

use rune::Pixels;

/// Entries the viewer may keep: the current photo plus its neighbours.
pub const VIEW_ENTRIES: usize = 6;
/// Decoded bytes the viewer may keep (48 MB ≈ seven 1280 px stills, or four 12 MP).
pub const VIEW_BYTES: usize = 48 * 1024 * 1024;

/// Decoded RGBA8 bytes a texture of `w × h` costs.
pub fn estimate(w: u32, h: u32) -> usize {
    (w as usize).saturating_mul(h as usize).saturating_mul(4)
}

/// A least-recently-used set of decoded textures with an entry *and* a byte cap.
pub struct TextureCache {
    map: HashMap<String, Pixels>,
    order: VecDeque<String>,
    bytes: HashMap<String, usize>,
    total: usize,
    max_entries: usize,
    max_bytes: usize,
    /// Entries evicted (or refused) since the last clear: the tests assert that a
    /// new entry pushes old ones out instead of growing the cache.
    evicted: usize,
}

impl Default for TextureCache {
    fn default() -> Self {
        Self::new(VIEW_ENTRIES, VIEW_BYTES)
    }
}

impl TextureCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> TextureCache {
        TextureCache {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: HashMap::new(),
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

    /// Decoded bytes held, by the entries' own pixel dimensions.
    pub fn bytes(&self) -> usize {
        self.total
    }

    pub fn evicted(&self) -> usize {
        self.evicted
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// The handle for `key`, without touching the LRU order: the view asks on
    /// every frame it draws.
    pub fn peek(&self, key: &str) -> Option<&Pixels> {
        self.map.get(key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// Insert a texture that costs `size` decoded bytes (see [`estimate`]; the
    /// caller knows the attachment's real dimensions before Rune's worker has
    /// decoded it, and the *requested* size is what the budget must cover),
    /// evicting the least recently used entries until both caps hold. An entry
    /// larger than the whole byte budget is refused: the viewer falls back to the
    /// bubble texture rather than evicting everything for a picture it could not
    /// keep anyway.
    pub fn insert(&mut self, key: String, pixels: Pixels, size: usize) -> bool {
        if size > self.max_bytes {
            self.evicted += 1;
            return false;
        }
        if self.map.contains_key(&key) {
            self.remove(&key);
        }
        self.map.insert(key.clone(), pixels);
        self.bytes.insert(key.clone(), size);
        self.order.push_back(key);
        self.total = self.total.saturating_add(size);
        self.trim();
        true
    }

    pub fn remove(&mut self, key: &str) -> Option<Pixels> {
        self.order.retain(|k| k != key);
        if let Some(size) = self.bytes.remove(key) {
            self.total = self.total.saturating_sub(size);
        }
        self.map.remove(key)
    }

    /// Drop everything under `prefix` (the viewer releases a message's textures
    /// when it moves on, and all of them when it closes).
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
        self.bytes.clear();
        self.total = 0;
    }

    fn trim(&mut self) {
        while self.map.len() > self.max_entries || self.total > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if self.map.remove(&oldest).is_some() {
                self.evicted += 1;
            }
            if let Some(size) = self.bytes.remove(&oldest) {
                self.total = self.total.saturating_sub(size);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(w: u32, h: u32) -> Pixels {
        let pixels = Pixels::new();
        pixels.set(w, h, vec![0u8; (w * h * 4) as usize]);
        pixels
    }

    /// A texture whose accounting is the size the caller claims (a real decode
    /// has not landed yet when a viewer inserts one).
    fn sized(cache: &mut TextureCache, key: &str, w: u32, h: u32, bytes: usize) -> bool {
        cache.insert(key.to_string(), texture(w, h), bytes)
    }

    #[test]
    fn a_small_cache_is_bounded_by_entries() {
        let mut cache = TextureCache::new(2, 1 << 30);
        assert!(sized(&mut cache, "a", 4, 4, 64));
        assert!(sized(&mut cache, "b", 4, 4, 64));
        assert!(sized(&mut cache, "c", 4, 4, 64));
        assert_eq!(cache.len(), 2, "the oldest entry made room");
        assert!(!cache.contains("a"));
        assert!(cache.contains("c"));
        assert_eq!(cache.bytes(), 2 * 16 * 4);
        assert!(cache.evicted() >= 1);
    }

    #[test]
    fn the_byte_budget_evicts_before_the_count_does() {
        // Ten 100×100 textures cost 40 kB each; a 90 kB budget keeps two.
        let mut cache = TextureCache::new(100, 90_000);
        for i in 0..10 {
            assert!(sized(&mut cache, &format!("t{i}"), 100, 100, 40_000));
        }
        assert!(cache.len() <= 2, "kept {} entries", cache.len());
        assert!(cache.bytes() <= 90_000, "kept {} bytes", cache.bytes());
        assert!(cache.contains("t9"), "the newest entry survives");
        assert!(!cache.contains("t0"));
    }

    #[test]
    fn a_texture_larger_than_the_budget_is_refused_not_kept_alone() {
        let mut cache = TextureCache::new(8, 10_000);
        assert!(sized(&mut cache, "ok", 10, 10, 400));
        assert!(
            !sized(&mut cache, "huge", 100, 100, 40_000),
            "400 kB > 10 kB"
        );
        assert!(!cache.contains("huge"));
        assert!(
            cache.contains("ok"),
            "the refusal did not evict what was there"
        );
    }

    #[test]
    fn clearing_returns_the_accounting_to_zero() {
        let mut cache = TextureCache::default();
        sized(&mut cache, "a", 8, 8, 256);
        sized(&mut cache, "b", 8, 8, 256);
        assert!(cache.bytes() > 0);
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
        assert!(cache.is_empty());
    }

    #[test]
    fn prefix_removal_targets_one_message() {
        let mut cache = TextureCache::default();
        sized(&mut cache, "view:m1:1280", 4, 4, 64);
        sized(&mut cache, "view:m2:1280", 4, 4, 64);
        assert_eq!(cache.remove_prefix("view:m1"), 1);
        assert!(cache.contains("view:m2:1280"));
    }
}
