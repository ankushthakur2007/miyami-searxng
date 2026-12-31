//! A small TTL cache used to avoid re-fetching identical upstream responses.
//!
//! The cache is bounded in size so that a long running instance never grows
//! without limit (upstream SearXNG uses a file based cache which is a common
//! source of memory/disk problems).

use std::time::{Duration, Instant};

use dashmap::DashMap;

/// A bounded, time-to-live cache.
pub struct TtlCache<V: Clone + Send + Sync> {
    entries: DashMap<String, (Instant, V)>,
    ttl: Duration,
    max_entries: usize,
}

impl<V: Clone + Send + Sync> TtlCache<V> {
    /// Create a new cache.
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            entries: DashMap::new(),
            ttl,
            max_entries,
        }
    }

    /// Insert a value.
    pub fn insert(&self, key: impl Into<String>, value: V) {
        if self.entries.len() >= self.max_entries {
            // cheap eviction: drop the expired entries first
            self.evict_expired();
        }
        if self.entries.len() >= self.max_entries {
            // still full? drop a quarter of the entries
            let remove: Vec<String> = self
                .entries
                .iter()
                .take(self.max_entries / 4 + 1)
                .map(|entry| entry.key().clone())
                .collect();
            for key in remove {
                self.entries.remove(&key);
            }
        }
        self.entries.insert(key.into(), (Instant::now(), value));
    }

    /// Get a value if it is still valid.
    pub fn get(&self, key: &str) -> Option<V> {
        let entry = self.entries.get(key)?;
        if entry.0.elapsed() > self.ttl {
            drop(entry);
            self.entries.remove(key);
            return None;
        }
        Some(entry.1.clone())
    }

    /// Number of cached entries (including expired ones).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_expired(&self) {
        let expired: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| entry.value().0.elapsed() > self.ttl)
            .map(|entry| entry.key().clone())
            .collect();
        for key in expired {
            self.entries.remove(&key);
        }
    }
}

impl Default for TtlCache<String> {
    fn default() -> Self {
        Self::new(Duration::from_secs(300), 2048)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_returns() {
        let cache = TtlCache::new(Duration::from_secs(60), 10);
        cache.insert("a", "b".to_string());
        assert_eq!(cache.get("a").as_deref(), Some("b"));
        assert_eq!(cache.get("missing"), None);
    }

    #[test]
    fn expires() {
        let cache = TtlCache::new(Duration::from_millis(1), 10);
        cache.insert("a", "b".to_string());
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(cache.get("a"), None);
    }

    #[test]
    fn keeps_empty_values() {
        let cache = TtlCache::new(Duration::from_secs(60), 10);
        cache.insert("a", String::new());
        assert_eq!(cache.get("a").as_deref(), Some(""));
    }

    #[test]
    fn is_bounded() {
        let cache = TtlCache::new(Duration::from_secs(60), 16);
        for index in 0..64 {
            cache.insert(format!("key-{index}"), index.to_string());
        }
        assert!(cache.len() <= 32, "cache grew to {}", cache.len());
    }
}
