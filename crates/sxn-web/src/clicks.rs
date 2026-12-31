//! The click-through prior: the results that people click are the relevant ones.
//!
//! Every click on a result is counted (the interface sends a beacon to
//! `/click`).  A result that was clicked before gets a bonus in the ranking.
//! The counter is per URL and per host, so a site that everybody clicks is
//! not pushed to the top by a single popular page.

use std::sync::Arc;

use dashmap::DashMap;
use sxn_core::util::dedup_key;

/// How much a click is worth at most (the bonus never grows without a limit).
const MAX_BONUS: f64 = 0.6;
/// How much a click of the host is worth at most.
const MAX_HOST_BONUS: f64 = 0.25;
/// How many urls and hosts the store keeps (the memory of the instance is
/// not given away to whoever sends clicks).
const MAX_URLS: usize = 50_000;
const MAX_HOSTS: usize = 10_000;

/// The clicks of the instance.
#[derive(Clone, Default)]
pub struct ClickStore {
    urls: Arc<DashMap<String, u32>>,
    hosts: Arc<DashMap<String, u32>>,
}

impl ClickStore {
    /// Create an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a click on a url.
    pub fn record(&self, url: &str) {
        if url.is_empty() {
            return;
        }
        // the page, not the spelling of its URL (http/https, www., m.)
        count(&self.urls, dedup_key(url), MAX_URLS);
        if let Some(host) = host_of(url) {
            count(&self.hosts, host, MAX_HOSTS);
        }
    }

    /// The number of clicks on a url.
    pub fn clicks(&self, url: &str) -> u32 {
        self.urls
            .get(&dedup_key(url))
            .map(|count| *count)
            .unwrap_or(0)
    }

    /// The bonus of a result: the clicks of the url and of the host.
    pub fn bonus(&self, url: &str) -> f64 {
        let url_clicks = self.clicks(url) as f64;
        let host_clicks = host_of(url)
            .and_then(|host| self.hosts.get(&host).map(|count| *count))
            .unwrap_or(0) as f64;

        let url_bonus = MAX_BONUS * (1.0 + url_clicks).ln() / 4.0;
        let host_bonus = MAX_HOST_BONUS * (1.0 + host_clicks).ln() / 4.0;
        (url_bonus + host_bonus).min(MAX_BONUS + MAX_HOST_BONUS)
    }

    /// The number of distinct urls that were clicked.
    pub fn len(&self) -> usize {
        self.urls.len()
    }

    /// Were there any clicks?
    pub fn is_empty(&self) -> bool {
        self.urls.is_empty()
    }
}

/// Count a click of a key; a full map first halves every counter and drops
/// the ones that reach 0, so the rarely clicked (and the old) keys go first.
fn count(map: &DashMap<String, u32>, key: String, max: usize) {
    if map.len() >= max && !map.contains_key(&key) {
        map.retain(|_, clicks| {
            *clicks /= 2;
            *clicks > 0
        });
    }
    *map.entry(key).or_insert(0) += 1;
}

/// The host of a url (without the `www.`).
pub fn host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_gives_a_bonus() {
        let store = ClickStore::new();
        assert_eq!(store.bonus("https://example.com/a"), 0.0);
        store.record("https://example.com/a");
        assert!(store.bonus("https://example.com/a") > 0.0);
        assert_eq!(store.clicks("https://example.com/a"), 1);
        // the same page in another spelling
        assert_eq!(store.clicks("http://www.example.com/a/"), 1);
    }

    #[test]
    fn the_bonus_is_capped() {
        let store = ClickStore::new();
        for _ in 0..1000 {
            store.record("https://example.com/a");
        }
        assert!(store.bonus("https://example.com/a") <= MAX_BONUS + MAX_HOST_BONUS);
    }

    #[test]
    fn the_store_is_bounded() {
        let store = ClickStore::new();
        for _ in 0..3 {
            store.record("https://popular.example/");
        }
        for i in 0..MAX_URLS + 10 {
            store.record(&format!("https://site{i}.example/page"));
        }
        assert!(store.len() <= MAX_URLS, "{} urls", store.len());
        assert!(
            store.hosts.len() <= MAX_HOSTS,
            "{} hosts",
            store.hosts.len()
        );
        // the url that was clicked more than once survived the eviction
        assert!(store.clicks("https://popular.example/") >= 1);
        // the last click was counted
        assert_eq!(
            store.clicks(&format!("https://site{}.example/page", MAX_URLS + 9)),
            1
        );
    }

    #[test]
    fn finds_the_host() {
        assert_eq!(
            host_of("https://www.example.com/page").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("not a url"), None);
    }
}
