//! Engine abstraction: the contract every search engine implements.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_trait::async_trait;

use crate::http::HttpClient;
use crate::model::{Answer, Infobox, SafeSearch, SearchResult, TimeRange};
use crate::settings::EngineSettings;

/// Errors an engine can report.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("timeout")]
    Timeout,
    #[error("http error: {0}")]
    Http(String),
    #[error("access denied")]
    AccessDenied,
    #[error("captcha")]
    Captcha,
    /// A captcha that suspends the engine for its own seconds (upstream
    /// `SearxEngineCaptchaException(suspended_time=...)`).
    #[error("captcha")]
    CaptchaFor(u64),
    #[error("too many requests")]
    TooManyRequests,
    /// A block with its own suspension: the key of `search.suspended_times`
    /// (`cf_SearxEngineCaptcha`, `cf_SearxEngineAccessDenied`,
    /// `recaptcha_SearxEngineCaptcha`).
    #[error("blocked ({0})")]
    Blocked(&'static str),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("no results")]
    NoResults,
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Other(String),
}

impl EngineError {
    /// Short error type used in the JSON output (`unresponsive_engines`).
    pub fn error_type(&self) -> &'static str {
        match self {
            EngineError::Timeout => "timeout",
            EngineError::Http(_) => "http error",
            EngineError::AccessDenied => "access denied",
            EngineError::Captcha | EngineError::CaptchaFor(_) => "captcha",
            EngineError::TooManyRequests => "too many requests",
            EngineError::Blocked(kind) if kind.ends_with("Captcha") => "captcha",
            EngineError::Blocked(_) => "access denied",
            EngineError::Parse(_) => "parse error",
            EngineError::NoResults => "no results",
            EngineError::Unsupported(_) => "unsupported",
            EngineError::Other(_) => "error",
        }
    }
}

pub type EngineResult<T> = Result<T, EngineError>;

/// Everything an engine needs to perform a search.
#[derive(Clone)]
pub struct SearchContext {
    /// The cleaned search query.
    pub query: String,
    /// 1-based page number.
    pub pageno: usize,
    /// Safe-search level.
    pub safesearch: SafeSearch,
    /// Optional time-range filter.
    pub time_range: Option<TimeRange>,
    /// Language code (`en`, `de-DE`, `auto`, `all`).
    pub language: String,
    /// Locale of the client (used to resolve `auto`).
    pub locale: Option<String>,
    /// Shared HTTP client.
    pub http: Arc<HttpClient>,
    /// Absolute search deadline, including time spent waiting for a permit.
    pub deadline: Option<tokio::time::Instant>,
    /// Engine specific parameters (`engine_data-*` form fields).
    pub params: HashMap<String, String>,
    /// Engine specific settings (already resolved).
    pub settings: Arc<EngineSettings>,
}

impl SearchContext {
    /// The time-range value in the format used by most engines.
    pub fn time_range_value(&self) -> Option<&'static str> {
        match self.time_range {
            Some(TimeRange::Day) => Some("day"),
            Some(TimeRange::Week) => Some("week"),
            Some(TimeRange::Month) => Some("month"),
            Some(TimeRange::Year) => Some("year"),
            None => None,
        }
    }

    /// SearXNG's locale of the search (upstream `searxng_locale`: `de`,
    /// `fr-BE`, `all`); `auto` is the locale of the client, else `all`.
    pub fn searxng_locale(&self) -> &str {
        match self.language.as_str() {
            "" | "auto" => self
                .locale
                .as_deref()
                .filter(|locale| !locale.is_empty())
                .unwrap_or("all"),
            language => language,
        }
    }

    /// The `Accept-Language` header upstream sends for the search locale
    /// (`OnlineProcessor.get_params`).
    pub fn accept_language(&self) -> String {
        let locale = self.searxng_locale();
        let mut parts = locale.split(['-', '_']);
        match parts.next() {
            Some(language) if locale != "all" && !language.is_empty() => {
                let territory = parts
                    .find(|part| {
                        (part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
                            || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit()))
                    })
                    .unwrap_or(language)
                    .to_ascii_uppercase();
                format!("{language}-{territory},{language};q=0.9,en;q=0.8")
            }
            _ => "en-US,en;q=0.9".to_string(),
        }
    }
}

/// What an engine supports (upstream's engine module attributes).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Capabilities {
    /// The engine answers more than one page.
    pub paging: bool,
    /// The last page the engine answers (0: `search.max_page`).
    pub max_page: usize,
    /// The engine filters by the safe search level.
    pub safesearch: bool,
    /// The engine filters by a time range.
    pub time_range_support: bool,
    /// The engine gets the `Accept-Language` header of the search locale.
    pub send_accept_language_header: bool,
}

impl Default for Capabilities {
    /// Upstream's defaults (`ENGINE_DEFAULT_ARGS`).
    fn default() -> Self {
        Self {
            paging: false,
            max_page: 0,
            safesearch: false,
            time_range_support: false,
            send_accept_language_header: true,
        }
    }
}

impl Capabilities {
    /// Everything: an engine that does not declare what it supports (the
    /// mock engines of the tests) is never left out.
    pub const ALL: Self = Self {
        paging: true,
        max_page: 0,
        safesearch: true,
        time_range_support: true,
        send_accept_language_header: true,
    };

    /// The keys of the engine settings override the defaults (upstream sets
    /// every key of `settings.yml` on the engine module).
    pub fn with_settings(mut self, settings: &EngineSettings) -> Self {
        let flag = |key: &str| settings.extra.get(key).and_then(|value| value.as_bool());
        self.paging = flag("paging").unwrap_or(self.paging);
        self.safesearch = flag("safesearch").unwrap_or(self.safesearch);
        self.time_range_support = flag("time_range_support").unwrap_or(self.time_range_support);
        self.send_accept_language_header =
            flag("send_accept_language_header").unwrap_or(self.send_accept_language_header);
        if let Some(max_page) = settings.extra.get("max_page").and_then(|v| v.as_u64()) {
            self.max_page = max_page as usize;
        }
        self
    }

    /// Is the engine asked for this page and time range (upstream
    /// `EngineProcessor.get_params`)?  Without paging only the first page,
    /// never a page beyond `max_page` (the engine's, else the instance's
    /// `max_page`), and no time range the engine cannot filter by.
    pub fn accepts(&self, pageno: usize, time_range: bool, max_page: usize) -> bool {
        let max_page = if self.max_page > 0 {
            self.max_page
        } else {
            max_page
        };
        (pageno <= 1 || self.paging)
            && (max_page == 0 || pageno <= max_page)
            && (!time_range || self.time_range_support)
    }
}

/// What an engine returns.
#[derive(Debug, Default)]
pub struct EngineResponse {
    /// Search results.
    pub results: Vec<SearchResult>,
    /// Query suggestions.
    pub suggestions: Vec<String>,
    /// Spelling corrections.
    pub corrections: Vec<String>,
    /// Computed answers.
    pub answers: Vec<Answer>,
    /// Knowledge panels.
    pub infoboxes: Vec<Infobox>,
    /// Engine-specific continuation data for the next page.
    pub engine_data: BTreeMap<String, String>,
}

impl EngineResponse {
    /// Create a response that only contains results.
    pub fn with_results(results: Vec<SearchResult>) -> Self {
        Self {
            results,
            ..Default::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
            && self.suggestions.is_empty()
            && self.corrections.is_empty()
            && self.answers.is_empty()
            && self.infoboxes.is_empty()
    }
}

/// A search engine.
#[async_trait]
pub trait Engine: Send + Sync {
    /// Instance name of the engine (as configured in `settings.yml`).
    fn name(&self) -> &str;

    /// The engine implementation type.
    fn engine_type(&self) -> &str {
        self.name()
    }

    /// Categories this engine belongs to.
    fn categories(&self) -> &[String];

    /// Weight of the engine in the result ranking (1.0 = normal).
    fn weight(&self) -> f64 {
        1.0
    }

    /// Does the engine understand the web search operators (`site:`,
    /// `"phrase"`, `-word`, `filetype:`, `intitle:`, `inurl:`)?  Those engines
    /// get the query with its operators, the others only the plain words.
    fn supports_operators(&self) -> bool {
        false
    }

    /// Is the engine asked for this query?  The currency and dictionary
    /// engines only answer their own syntax (`10 usd in eur`, `en-de word`);
    /// for any other query they are not asked at all (upstream: the
    /// processor's `get_params` returns `None`).
    fn accepts_query(&self, _query: &str) -> bool {
        true
    }

    /// Perform a search.
    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_is_only_asked_what_it_supports() {
        let none = Capabilities::default();
        assert!(none.accepts(1, false, 0));
        assert!(!none.accepts(2, false, 0));
        assert!(!none.accepts(1, true, 0));
        let paging = Capabilities {
            paging: true,
            max_page: 5,
            ..Default::default()
        };
        assert!(paging.accepts(5, false, 3));
        assert!(!paging.accepts(6, false, 0));
        // without a max_page of its own the instance's max_page counts
        assert!(!Capabilities::ALL.accepts(4, true, 3));
        assert!(Capabilities::ALL.accepts(3, true, 3));
    }

    #[test]
    fn the_settings_override_the_capabilities() {
        let settings: EngineSettings =
            serde_yaml::from_str("name: x\npaging: true\nmax_page: 7\nsafesearch: false").unwrap();
        let capabilities = Capabilities::ALL.with_settings(&settings);
        assert!(capabilities.paging && !capabilities.safesearch);
        assert!(capabilities.time_range_support);
        assert_eq!(capabilities.max_page, 7);
    }

    #[test]
    fn the_accept_language_header_follows_the_locale() {
        let settings: EngineSettings = serde_yaml::from_str("name: x").unwrap();
        let mut ctx = SearchContext {
            query: "q".into(),
            pageno: 1,
            safesearch: SafeSearch::Off,
            time_range: None,
            language: "de-CH".into(),
            locale: None,
            http: Arc::new(HttpClient::new(&Default::default()).unwrap()),
            deadline: None,
            params: HashMap::new(),
            settings: Arc::new(settings),
        };
        assert_eq!(ctx.accept_language(), "de-CH,de;q=0.9,en;q=0.8");
        ctx.language = "fr".into();
        assert_eq!(ctx.accept_language(), "fr-FR,fr;q=0.9,en;q=0.8");
        ctx.language = "auto".into();
        assert_eq!(ctx.searxng_locale(), "all");
        assert_eq!(ctx.accept_language(), "en-US,en;q=0.9");
        ctx.locale = Some("it".into());
        assert_eq!(ctx.searxng_locale(), "it");
    }
}
