//! Shared application state.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use sxn_core::preferences::Preferences;
use sxn_core::settings::{SearchSettings, Settings};
use sxn_engines::EngineRegistry;
use tera::Tera;

use crate::limiter::RateLimiter;
use crate::plugins::PluginRegistry;
use crate::search::SearchService;

/// From this many empty answers in a row on, an engine is listed on
/// `/stats/errors` (a broken parser looks like an engine that finds nothing).
pub const EMPTY_STREAK_ALERT: u64 = 3;

/// Statistics of a single engine.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct EngineStats {
    /// Engine name.
    pub name: String,
    /// Number of successful calls.
    pub success: u64,
    /// Number of failed calls.
    pub errors: u64,
    /// Accumulated response time.
    pub total_time: f64,
    /// The last error message.
    pub last_error: Option<String>,
    /// Wall clock time of the last call.
    pub last_call: Option<f64>,
    /// Number of successful calls that returned nothing.
    pub empty: u64,
    /// Number of the last successful calls in a row that returned nothing.
    pub empty_streak: u64,
    /// Number of failures in a row that suspended the engine (upstream
    /// `SuspendedStatus.continuous_errors`, every one makes the ban longer).
    pub continuous_errors: u64,
    /// Why the engine is suspended (only while it is).
    pub suspended: Option<String>,
    #[serde(skip)]
    suspended_until: Option<Instant>,
}

impl EngineStats {
    /// The reason of the suspension, while the engine is suspended.
    fn suspension(&self) -> Option<&str> {
        let until = self.suspended_until?;
        (Instant::now() < until).then_some(self.suspended.as_deref().unwrap_or_default())
    }
}

/// Global statistics of the instance.
#[derive(Debug, Default)]
pub struct Stats {
    engines: DashMap<String, EngineStats>,
    /// Number of searches performed.
    pub total_searches: AtomicU64,
    /// Number of failed engine calls.
    pub total_errors: AtomicU64,
    /// Total time spent in the engines.
    pub total_time: AtomicU64,
}

impl Stats {
    /// The statistics of an engine (created on first use).
    fn entry(&self, engine: &str) -> dashmap::mapref::one::RefMut<'_, String, EngineStats> {
        self.engines
            .entry(engine.to_string())
            .or_insert_with(|| EngineStats {
                name: engine.to_string(),
                ..Default::default()
            })
    }

    /// Record a successful engine call (`empty`: it returned nothing); a
    /// success ends the suspension of the engine (upstream `resume`).
    pub fn record_success(&self, engine: &str, duration: f64, empty: bool) {
        let mut entry = self.entry(engine);
        entry.success += 1;
        entry.total_time += duration;
        entry.last_call = Some(duration);
        entry.last_error = None;
        if empty {
            entry.empty += 1;
            entry.empty_streak += 1;
        } else {
            entry.empty_streak = 0;
        }
        entry.continuous_errors = 0;
        entry.suspended = None;
        entry.suspended_until = None;
    }

    /// Suspend an engine (upstream `SuspendedStatus.suspend`): for `seconds`,
    /// or by default for `ban_time_on_fail` per failure in a row.
    pub fn suspend(
        &self,
        engine: &str,
        reason: &str,
        seconds: Option<u64>,
        settings: &SearchSettings,
    ) {
        let mut entry = self.entry(engine);
        entry.continuous_errors += 1;
        let seconds = seconds.unwrap_or_else(|| settings.ban_time(entry.continuous_errors));
        tracing::debug!("engine '{engine}' is suspended for {seconds}s ({reason})");
        entry.suspended = Some(reason.to_string());
        entry.suspended_until = Some(Instant::now() + Duration::from_secs(seconds));
    }

    /// Why the engine is suspended, while it is.
    pub fn suspended(&self, engine: &str) -> Option<String> {
        let entry = self.engines.get(engine)?;
        entry.suspension().map(str::to_string)
    }

    /// Record a failed engine call.
    pub fn record_error(&self, engine: &str, duration: f64, error: &str) {
        let mut entry = self.entry(engine);
        entry.errors += 1;
        entry.total_time += duration;
        entry.last_call = Some(duration);
        entry.last_error = Some(error.to_string());
        self.total_errors.fetch_add(1, Ordering::Relaxed);
    }

    /// Record a search.
    pub fn record_search(&self) {
        self.total_searches.fetch_add(1, Ordering::Relaxed);
    }

    /// The statistics of all engines (sorted by name).
    pub fn engines(&self) -> Vec<EngineStats> {
        let mut stats: Vec<EngineStats> = self
            .engines
            .iter()
            .map(|entry| {
                let mut stats = entry.value().clone();
                stats.suspended = entry.suspension().map(str::to_string);
                stats
            })
            .collect();
        stats.sort_by(|a, b| a.name.cmp(&b.name));
        stats
    }
}

/// The state shared by all handlers.
pub struct AppState {
    /// The instance settings.
    pub settings: Arc<Settings>,
    /// The engine registry.
    pub engines: Arc<EngineRegistry>,
    /// The search service.
    pub search: Arc<SearchService>,
    /// The template engine.
    pub templates: Tera,
    /// The statistics (shared with the search service, which records them).
    pub stats: Arc<Stats>,
    /// The preferences of a user without a cookie (from the settings).
    pub default_preferences: Preferences,
    /// The plugins (built once, the settings never change while running).
    pub plugins: PluginRegistry,
    /// The rate limiter (only used when `server.limiter` is on).
    pub limiter: Option<Arc<RateLimiter>>,
    /// The api keys of the instance (the key -> its quota).
    pub api_keys: Arc<crate::limiter::ApiKeys>,
    /// Start time of the instance.
    pub started: Instant,
    /// The instance version.
    pub version: String,
}

impl AppState {
    /// Create the application state.
    pub fn new(
        settings: Arc<Settings>,
        engines: Arc<EngineRegistry>,
        search: Arc<SearchService>,
        mut templates: Tera,
        version: String,
    ) -> Self {
        // the filter needs the secret key, so it is registered here
        templates.register_filter(
            "image_proxify",
            crate::routes::image_proxify_filter(settings.server.secret_key.clone()),
        );
        templates.register_filter(
            "favicon_url",
            crate::favicons::favicon_url_filter(crate::favicons::secret(&settings)),
        );
        // upstream: a public instance always has the limiter
        let limiter = (settings.server.limiter || settings.server.public_instance)
            .then(|| Arc::new(RateLimiter::from_settings(&settings)));

        let api_keys: crate::limiter::ApiKeys = settings
            .server
            .api_keys
            .iter()
            .map(|key| (key.key.clone(), key.quota))
            .collect();

        // the engines that are off by default are off for a user without cookies
        let mut default_preferences = Preferences::from_settings(&settings);
        default_preferences.disabled_engines = engines.default_disabled_pairs();

        Self {
            plugins: PluginRegistry::from_settings(&settings),
            limiter,
            api_keys: Arc::new(api_keys),
            default_preferences,
            stats: search.stats.clone(),
            settings,
            engines,
            search,
            templates,
            started: Instant::now(),
            version,
        }
    }
}

/// The shared state type used by the axum handlers.
pub type SharedState = Arc<AppState>;

#[cfg(test)]
mod tests {
    use super::*;

    /// The seconds left of the suspension of an engine.
    fn left(stats: &Stats, engine: &str) -> u64 {
        let until = stats.engines.get(engine).unwrap().suspended_until.unwrap();
        until
            .saturating_duration_since(Instant::now())
            .as_secs_f64()
            .round() as u64
    }

    #[test]
    fn the_suspension_grows_up_to_the_maximum_and_a_success_ends_it() {
        let settings = SearchSettings {
            ban_time_on_fail: 5,
            max_ban_time_on_fail: 12,
            ..Default::default()
        };
        let stats = Stats::default();
        assert_eq!(stats.suspended("e"), None);

        for expected in [5, 10, 12, 12] {
            stats.suspend("e", "timeout", None, &settings);
            assert_eq!(left(&stats, "e"), expected);
        }
        assert_eq!(stats.suspended("e").as_deref(), Some("timeout"));
        assert_eq!(stats.engines()[0].continuous_errors, 4);

        // a fixed time (CAPTCHA) still counts as an error in a row
        stats.suspend("e", "captcha", Some(3600), &settings);
        assert_eq!(left(&stats, "e"), 3600);
        assert_eq!(stats.engines()[0].suspended.as_deref(), Some("captcha"));

        stats.record_success("e", 0.1, false);
        assert_eq!(stats.suspended("e"), None);
        assert_eq!(stats.engines()[0].continuous_errors, 0);
        stats.suspend("e", "timeout", None, &settings);
        assert_eq!(left(&stats, "e"), 5);
    }

    #[test]
    fn an_expired_suspension_is_not_reported() {
        let stats = Stats::default();
        stats.suspend("e", "timeout", Some(0), &SearchSettings::default());
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(stats.suspended("e"), None);
        assert_eq!(stats.engines()[0].suspended, None);
    }

    #[test]
    fn empty_answers_in_a_row_are_counted() {
        let stats = Stats::default();
        for _ in 0..3 {
            stats.record_success("e", 0.1, true);
        }
        // an error does not end the streak, a result does
        stats.record_error("e", 0.1, "timeout");
        let engine = &stats.engines()[0];
        assert_eq!((engine.empty, engine.empty_streak), (3, 3));
        stats.record_success("e", 0.1, false);
        let engine = &stats.engines()[0];
        assert_eq!(
            (engine.empty, engine.empty_streak, engine.success),
            (3, 0, 4)
        );
    }
}
