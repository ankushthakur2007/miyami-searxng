//! Settings handling — a Rust port of SearXNG's `settings.yml` handling.
//!
//! The upstream instance settings are YAML files that are merged on top of
//! the built-in defaults (`use_default_settings`).  The same semantics are
//! implemented here so that an existing `settings.yml` keeps working: an
//! upstream `settings.yml` loads unchanged.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_yaml::Value;

/// The built-in default settings (embedded at compile time).
pub const DEFAULT_SETTINGS_YAML: &str = include_str!("../default_settings.yml");

/// The settings that are accepted (an upstream `settings.yml` loads) but have
/// no effect in miyami, with the reason.  `--check` prints the ones that are
/// set.  Every other setting is used.
pub const IGNORED_SETTINGS: &[(&str, &str)] = &[
    (
        "general.debug",
        "the log level is set with --log-level / SEARXNG_LOG_LEVEL",
    ),
    (
        "general.privacypolicy_url",
        "the templates have no such link",
    ),
    ("general.donation_url", "the templates have no such link"),
    ("search.default_locale", "use ui.default_locale"),
    (
        "server.http_protocol_version",
        "the server speaks HTTP/1.1 and HTTP/2",
    ),
    ("ui.static_path", "the static files are built in"),
    ("ui.templates_path", "the templates are built in"),
    ("ui.static_use_hash", "the static files are built in"),
    ("ui.advanced_search", "not in the templates"),
    ("ui.cache_url", "not in the templates"),
    ("ui.hotkeys", "not in the templates"),
    (
        "outgoing.enable_cookie",
        "the engines always share a cookie jar",
    ),
    ("outgoing.max_retries", "use outgoing.retries"),
    ("checker", "there is no engine checker"),
    ("engines[].enable_http3", "reqwest has no stable HTTP/3"),
];

/// The sections whose keys are checked for typos (the other sections are
/// maps of names).
const CHECKED_SECTIONS: &[&str] = &[
    "general",
    "brand",
    "search",
    "server",
    "ui",
    "preferences",
    "outgoing",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub general: GeneralSettings,
    pub brand: BrandSettings,
    pub search: SearchSettings,
    pub server: ServerSettings,
    pub ui: UiSettings,
    pub preferences: PreferencesSettings,
    pub outgoing: OutgoingSettings,
    /// `valkey.url` (upstream) or a plain URL.
    #[serde(deserialize_with = "url_section")]
    pub valkey: Option<String>,
    /// `redis.url` (deprecated upstream) or a plain URL.
    #[serde(deserialize_with = "url_section")]
    pub redis: Option<String>,
    /// The plugins: upstream's map (`searx.plugins.calculator.SXNGPlugin:
    /// {active: true}`) or a list of `{name, enabled}`.  When the section is
    /// set, its enabled plugins replace `search.plugins`.
    #[serde(deserialize_with = "plugin_list")]
    pub plugins: Vec<PluginSettings>,
    pub checker: Value,
    pub engines: Vec<EngineSettings>,
    pub doi_resolvers: HashMap<String, String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub default_doi_resolver: Option<String>,
    /// The rules of the hostnames plugin (upstream's `hostnames:` section:
    /// `replace`, `remove`, `high_priority`, `low_priority`), as written.
    pub hostnames: Value,
    /// The tab categories (the keys of upstream's map, in order).
    #[serde(deserialize_with = "mapping_keys")]
    pub categories_as_tabs: Vec<String>,
    #[serde(skip)]
    pub use_default_settings: bool,
    /// The keys of the settings that miyami does not know (typos).
    #[serde(skip)]
    pub unknown_keys: Vec<String>,
    /// The settings of [`IGNORED_SETTINGS`] that are set.
    #[serde(skip)]
    pub ignored_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub debug: bool,
    pub instance_name: String,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub privacypolicy_url: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub donation_url: Option<String>,
    /// Also the suffix of [`Settings::searxng_useragent`].
    #[serde(deserialize_with = "flexible_opt_string")]
    pub contact_url: Option<String>,
    pub enable_metrics: bool,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub open_metrics: Option<String>,
    /// Tracks whether the operator explicitly configured upstream's metrics
    /// gate. Legacy miyami settings expose metrics if the key was omitted.
    #[serde(skip)]
    pub open_metrics_configured: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            debug: false,
            instance_name: "SearXNG".into(),
            privacypolicy_url: None,
            donation_url: None,
            contact_url: None,
            enable_metrics: true,
            open_metrics: None,
            open_metrics_configured: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrandSettings {
    #[serde(deserialize_with = "flexible_opt_string")]
    pub docs_url: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub public_instances: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub wiki_url: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub issue_url: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub new_issue_url: Option<String>,
    pub custom: BrandCustom,
    pub pwa_colors: BTreeMap<String, String>,
}

/// `brand.custom` (upstream): the links of the footer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrandCustom {
    pub links: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSettings {
    pub safe_search: u8,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub autocomplete: Option<String>,
    pub autocomplete_min: usize,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub favicon_resolver: Option<String>,
    pub default_lang: String,
    pub languages: Vec<String>,
    pub ban_time_on_fail: u64,
    pub max_ban_time_on_fail: u64,
    pub suspended_times: HashMap<String, u64>,
    pub formats: Vec<String>,
    pub plugins: Vec<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub default_locale: Option<String>,
    pub max_page: usize,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            safe_search: 0,
            autocomplete: Some("duckduckgo".into()),
            autocomplete_min: 4,
            favicon_resolver: None,
            default_lang: "auto".into(),
            languages: Vec::new(),
            ban_time_on_fail: 5,
            max_ban_time_on_fail: 120,
            suspended_times: HashMap::new(),
            formats: vec!["html".into()],
            plugins: Vec::new(),
            default_locale: None,
            max_page: 0,
        }
    }
}

/// The longest suspension of an engine (a huge value in the settings must not
/// overflow the clock).
const MAX_SUSPENSION: u64 = 365 * 24 * 3600;

impl SearchSettings {
    /// How long an engine is suspended after a blocking answer (upstream
    /// `search.suspended_times`, e.g. `SearxEngineCaptcha`); the fallback is
    /// upstream's `settings_defaults.py`.
    pub fn suspended_time(&self, name: &str) -> u64 {
        let fallback = match name {
            "SearxEngineTooManyRequests" => 3600,
            "cf_SearxEngineCaptcha" => 1_296_000,
            "recaptcha_SearxEngineCaptcha" => 604_800,
            _ => 86400,
        };
        self.suspended_times
            .get(name)
            .copied()
            .unwrap_or(fallback)
            .min(MAX_SUSPENSION)
    }

    /// How long an engine is suspended after its n-th failure in a row:
    /// `ban_time_on_fail` per failure, at most `max_ban_time_on_fail`.
    pub fn ban_time(&self, continuous_errors: u64) -> u64 {
        self.ban_time_on_fail
            .saturating_mul(continuous_errors)
            .min(self.max_ban_time_on_fail)
            .min(MAX_SUSPENSION)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerSettings {
    /// A number or a string (upstream accepts both).
    #[serde(deserialize_with = "port_number")]
    pub port: u16,
    pub bind_address: String,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub base_url: Option<String>,
    /// Protect the instance with the rate limiter.
    pub limiter: bool,
    /// Requests per minute and address (0 = unlimited).
    pub rate_limit: u32,
    /// Answer the known crawlers with 403.
    pub bot_filter: bool,
    /// The api keys of the instance (each one has its own quota).
    #[serde(default)]
    pub api_keys: Vec<ApiKeySettings>,
    /// The reverse proxies (addresses or networks) whose `X-Forwarded-For`
    /// and `X-Real-IP` headers are believed.
    pub trusted_proxies: Vec<String>,
    /// Addresses or networks that the limiter never limits.
    pub pass_ip: Vec<String>,
    /// Addresses or networks that are refused (403).
    pub block_ip: Vec<String>,
    pub public_instance: bool,
    pub secret_key: String,
    pub image_proxy: bool,
    pub http_protocol_version: String,
    pub method: String,
    pub default_http_headers: HashMap<String, String>,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            port: 8888,
            bind_address: "127.0.0.1".into(),
            base_url: None,
            limiter: false,
            rate_limit: 60,
            bot_filter: true,
            api_keys: Vec::new(),
            trusted_proxies: vec!["127.0.0.0/8".into(), "::1".into()],
            pass_ip: Vec::new(),
            block_ip: Vec::new(),
            public_instance: false,
            secret_key: "ultrasecretkey".into(),
            image_proxy: false,
            http_protocol_version: "1.0".into(),
            method: "GET".into(),
            default_http_headers: HashMap::new(),
        }
    }
}

impl ServerSettings {
    /// Was `secret_key` changed from the placeholders of the shipped settings?
    pub fn secret_key_is_set(&self) -> bool {
        !matches!(
            self.secret_key.trim(),
            "" | "ultrasecretkey" | "change-me-in-production"
        )
    }

    /// Check the address lists: a typo in a block list must not go unnoticed.
    pub fn validate(&self) -> anyhow::Result<()> {
        for (name, list) in [
            ("trusted_proxies", &self.trusted_proxies),
            ("pass_ip", &self.pass_ip),
            ("block_ip", &self.block_ip),
        ] {
            if let Some(entry) = list
                .iter()
                .find(|entry| crate::http::IpNet::parse(entry).is_none())
            {
                anyhow::bail!("server.{name}: {entry:?} is not an IP address or network");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    #[serde(deserialize_with = "flexible_opt_string")]
    pub static_path: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub templates_path: Option<String>,
    pub static_use_hash: bool,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub default_locale: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub default_theme: Option<String>,
    pub theme_args: HashMap<String, Value>,
    pub center_alignment: bool,
    pub results_on_new_tab: bool,
    pub advanced_search: bool,
    pub query_in_title: bool,
    pub infinite_scroll: bool,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub cache_url: Option<String>,
    pub search_on_category_select: bool,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub hotkeys: Option<String>,
    #[serde(deserialize_with = "flexible_opt_string")]
    pub url_formatting: Option<String>,
}

/// `preferences` (upstream): the preferences the users cannot change.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PreferencesSettings {
    pub lock: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OutgoingSettings {
    pub request_timeout: f64,
    /// The longest search in seconds; `null` (upstream's default): no limit
    /// but the engine timeouts (stored as 0).
    #[serde(deserialize_with = "null_as_zero")]
    pub max_request_timeout: f64,
    /// The concurrent connections of a network (upstream `max_connections`).
    pub pool_connections: usize,
    /// The idle connections that are kept per host.
    pub pool_maxsize: usize,
    /// Seconds an idle connection is kept (default: reqwest's 90).
    pub keepalive_expiry: Option<f64>,
    pub enable_http2: bool,
    /// See [`Settings::searxng_useragent`].
    #[serde(deserialize_with = "flexible_opt_string")]
    pub useragent_suffix: Option<String>,
    /// `true`, `false` or the path of a CA bundle (PEM).
    pub verify: Verify,
    pub max_redirects: usize,
    pub proxies: Option<Proxies>,
    /// Local addresses or networks the requests are sent from, in turn.
    #[serde(deserialize_with = "opt_one_or_many")]
    pub source_ips: Option<Vec<String>>,
    pub using_tor_proxy: bool,
    /// Seconds added to the timeout of the engines that go through Tor.
    pub extra_proxy_timeout: f64,
    /// Named networks the engines refer to (`network: <name>`).
    pub networks: BTreeMap<String, NetworkSettings>,
    pub retries: usize,
    pub max_retries: usize,
    /// The connect timeout in seconds.
    pub pool_timeout: f64,
    pub enable_cookie: bool,
    /// Time to live of the response cache in seconds (0 = disabled).
    pub cache_ttl: f64,
    /// Maximum number of cached responses (bodies over 100 KB are not cached).
    pub cache_entries: usize,
}

impl Default for OutgoingSettings {
    fn default() -> Self {
        Self {
            request_timeout: 3.0,
            max_request_timeout: 10.0,
            pool_connections: 100,
            pool_maxsize: 20,
            keepalive_expiry: None,
            enable_http2: true,
            useragent_suffix: None,
            verify: Verify::default(),
            max_redirects: 30,
            proxies: None,
            source_ips: None,
            using_tor_proxy: false,
            extra_proxy_timeout: 0.0,
            networks: BTreeMap::new(),
            retries: 0,
            max_retries: 0,
            pool_timeout: 5.0,
            enable_cookie: false,
            cache_ttl: 300.0,
            cache_entries: 128,
        }
    }
}

impl OutgoingSettings {
    /// The network every other one starts from (upstream
    /// `network.initialize`, `default_params`): only HTTPS unless
    /// `enable_http`, no retry on an HTTP status.
    pub fn default_network(&self) -> NetworkSettings {
        NetworkSettings {
            enable_http: Some(false),
            verify: Some(self.verify.clone()),
            enable_http2: Some(self.enable_http2),
            max_connections: Some(self.pool_connections),
            local_addresses: self.source_ips.clone(),
            using_tor_proxy: Some(self.using_tor_proxy),
            proxies: self.proxies.clone(),
            max_redirects: Some(self.max_redirects),
            retries: Some(self.retries),
            retry_on_http_error: None,
        }
    }
}

/// `verify`: check the TLS certificates (`true`), do not (`false`), or check
/// them against a CA bundle (a path).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Verify {
    Enabled(bool),
    CaFile(String),
}

impl Default for Verify {
    fn default() -> Self {
        Verify::Enabled(true)
    }
}

/// The proxies of a network: `(pattern, proxy URLs)`, the URLs of a pattern
/// are taken in turn.  Upstream accepts a URL (`all://`) or a map of patterns
/// (`all://`, `http://`, `https://`, requests' `http` / `https`) to a URL or
/// a list of URLs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
pub struct Proxies(pub Vec<(String, Vec<String>)>);

impl<'de> Deserialize<'de> for Proxies {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let patterns = match Value::deserialize(deserializer)? {
            Value::Null => Vec::new(),
            Value::String(url) => vec![("all://".to_string(), vec![url])],
            Value::Mapping(map) => {
                let mut patterns = Vec::new();
                for (pattern, urls) in map {
                    let pattern = pattern
                        .as_str()
                        .ok_or_else(|| D::Error::custom("a proxy pattern must be a string"))?;
                    // requests compatibility (upstream PROXY_PATTERN_MAPPING)
                    let pattern = match pattern.trim_end_matches(':') {
                        scheme @ ("http" | "https" | "socks4" | "socks5" | "socks5h") => {
                            format!("{scheme}://")
                        }
                        _ => pattern.to_string(),
                    };
                    let urls = one_or_many_value(urls).map_err(D::Error::custom)?;
                    patterns.push((pattern, urls));
                }
                patterns
            }
            other => return Err(D::Error::custom(format!("invalid proxies: {other:?}"))),
        };
        Ok(Proxies(patterns))
    }
}

/// `retry_on_http_error`: retry on every HTTP error (`true`), on one status
/// (`403`) or on a list of them (`[403, 429]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RetryOnHttpError {
    All(bool),
    Status(u16),
    Statuses(Vec<u16>),
}

impl RetryOnHttpError {
    /// Is an answer with this status retried (upstream `is_valid_response`)?
    pub fn retries(&self, status: u16) -> bool {
        match self {
            RetryOnHttpError::All(all) => *all && (400..=599).contains(&status),
            RetryOnHttpError::Status(code) => *code == status,
            RetryOnHttpError::Statuses(codes) => codes.contains(&status),
        }
    }
}

/// The settings of a network (upstream `searx.network.Network`): the keys of
/// `outgoing.networks.<name>`, of `engines[].network` and of an engine
/// itself.  A key that is not set comes from `outgoing`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkSettings {
    pub enable_http: Option<bool>,
    pub verify: Option<Verify>,
    pub enable_http2: Option<bool>,
    pub max_connections: Option<usize>,
    #[serde(deserialize_with = "opt_one_or_many")]
    pub local_addresses: Option<Vec<String>>,
    pub using_tor_proxy: Option<bool>,
    pub proxies: Option<Proxies>,
    pub max_redirects: Option<usize>,
    pub retries: Option<usize>,
    pub retry_on_http_error: Option<RetryOnHttpError>,
}

impl NetworkSettings {
    /// These settings with the keys that `over` sets.
    pub fn overlay(&self, over: &NetworkSettings) -> NetworkSettings {
        NetworkSettings {
            enable_http: over.enable_http.or(self.enable_http),
            verify: over.verify.clone().or_else(|| self.verify.clone()),
            enable_http2: over.enable_http2.or(self.enable_http2),
            max_connections: over.max_connections.or(self.max_connections),
            local_addresses: over
                .local_addresses
                .clone()
                .or_else(|| self.local_addresses.clone()),
            using_tor_proxy: over.using_tor_proxy.or(self.using_tor_proxy),
            proxies: over.proxies.clone().or_else(|| self.proxies.clone()),
            max_redirects: over.max_redirects.or(self.max_redirects),
            retries: over.retries.or(self.retries),
            retry_on_http_error: over
                .retry_on_http_error
                .clone()
                .or_else(|| self.retry_on_http_error.clone()),
        }
    }
}

/// `engines[].network`: the name of another network (an engine, a key of
/// `outgoing.networks`, `ipv4` or `ipv6`) or network settings of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EngineNetwork {
    Name(String),
    Own(NetworkSettings),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginSettings {
    pub name: String,
    pub enabled: bool,
    /// Plugin specific configuration (kept as raw YAML).
    pub settings: HashMap<String, Value>,
}

/// Settings of a single engine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    /// Instance name of the engine (may differ from the engine type).
    pub name: String,
    /// Engine implementation name.
    pub engine: String,
    /// Keyboard shortcut (`!ddg`).
    pub shortcut: Option<String>,
    /// Categories the engine belongs to (a list or a comma separated string).
    #[serde(deserialize_with = "categories")]
    pub categories: Vec<String>,
    /// Engine is disabled.
    pub disabled: bool,
    /// The engine is not loaded at all (upstream `inactive`).
    pub inactive: bool,
    /// Engine timeout in seconds.
    pub timeout: Option<f64>,
    /// Show error messages in the UI.
    pub display_error_messages: bool,
    /// Weight of the engine in the ranking.
    pub weight: f64,
    /// How much we trust the results of the engine (1.0 = normal).
    ///
    /// The trust score is a multiplier of the engine in the ranking: an engine
    /// we trust a lot pushes its results up, an engine we do not trust only
    /// fills the list.
    #[serde(default = "default_trust")]
    pub trust: f64,
    /// Base URL override (the first mirror of a list).
    #[serde(deserialize_with = "base_url")]
    pub base_url: Option<String>,
    /// Every mirror of a `base_url` list (see [`EngineSettings::pick_base_url`]).
    #[serde(skip)]
    pub base_url_mirrors: Vec<String>,
    /// API key.
    pub api_key: Option<String>,
    /// Number of results to request (0 = engine default).
    pub results: Option<usize>,
    /// The network of the engine (see [`Settings::engine_network`]).
    pub network: Option<EngineNetwork>,
    /// The network keys of the engine itself (`proxies`, `retries`, ...).
    #[serde(flatten)]
    pub network_settings: NetworkSettings,
    /// Engine specific extra parameters.
    #[serde(flatten, default)]
    pub extra: std::collections::BTreeMap<String, serde_yaml::Value>,
    /// The engine comes from the built-in defaults: the user's settings do
    /// not name it.
    #[serde(skip)]
    pub builtin: bool,
}

/// An api key of the instance.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ApiKeySettings {
    /// The name of the key (who uses it).
    #[serde(default)]
    pub name: String,
    /// The key itself (sent as `X-API-Key`).
    pub key: String,
    /// The quota of the key: searches per minute.
    #[serde(default = "default_quota")]
    pub quota: u32,
}

/// The default quota of an api key (searches per minute).
fn default_quota() -> u32 {
    60
}

/// The default trust score of an engine.
fn default_trust() -> f64 {
    1.0
}

impl EngineSettings {
    /// The `base_url` of one request: upstream picks one mirror of a list
    /// each time (`random.choice`).
    pub fn pick_base_url(&self) -> Option<&str> {
        use rand::seq::SliceRandom;
        let mirror = self.base_url_mirrors.choose(&mut rand::thread_rng());
        mirror.or(self.base_url.as_ref()).map(String::as_str)
    }

    /// The effective engine type (falls back to the instance name).
    pub fn engine_type(&self) -> &str {
        if self.engine.is_empty() {
            &self.name
        } else {
            &self.engine
        }
    }

    /// The network settings the engine itself sets (a `network` map wins
    /// over the network keys of the engine, like upstream).
    fn own_network(&self) -> &NetworkSettings {
        match &self.network {
            Some(EngineNetwork::Own(network)) => network,
            _ => &self.network_settings,
        }
    }
}

impl Settings {
    /// The settings file (upstream `get_user_cfg_folder`): `path` (the
    /// `--settings` argument or `SEARXNG_SETTINGS_PATH`) is a file, or a
    /// folder with a `settings.yml`; without it `/etc/searxng/settings.yml`
    /// (unless `SEARXNG_DISABLE_ETC_SETTINGS`).  `None`: the defaults.
    pub fn locate(path: Option<&Path>) -> anyhow::Result<Option<PathBuf>> {
        let folder = match path {
            Some(path) if path.is_file() => return Ok(Some(path.to_path_buf())),
            Some(path) if path.is_dir() => path.to_path_buf(),
            Some(path) => anyhow::bail!("{} does not exist", path.display()),
            None => {
                let disabled = std::env::var("SEARXNG_DISABLE_ETC_SETTINGS")
                    .is_ok_and(|value| matches!(value.to_lowercase().as_str(), "1" | "true"));
                if disabled {
                    return Ok(None);
                }
                PathBuf::from("/etc/searxng")
            }
        };
        let file = folder.join("settings.yml");
        Ok(file.is_file().then_some(file))
    }

    /// Load the settings from a YAML file.
    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let mut settings = Self::from_yaml(&content)?;
        if let Some(hostnames) = settings.hostnames.as_mapping_mut() {
            let folder = path.parent().unwrap_or_else(|| Path::new("."));
            for key in ["replace", "remove", "high_priority", "low_priority"] {
                let Some(value) = hostnames.get_mut(Value::String(key.to_string())) else {
                    continue;
                };
                if let Some(file) = value.as_str().filter(|file| !file.is_empty()) {
                    let file = folder.join(file);
                    let content = std::fs::read_to_string(&file).with_context(|| {
                        format!("hostnames.{key}: cannot read {}", file.display())
                    })?;
                    *value = serde_yaml::from_str(&content).with_context(|| {
                        format!("hostnames.{key}: invalid YAML in {}", file.display())
                    })?;
                }
            }
        }
        Ok(settings)
    }

    /// Load settings from a YAML string.
    ///
    /// A broken file is an error: it must not start an instance without any
    /// engine (that would look like "every engine is broken").
    pub fn from_yaml(content: &str) -> anyhow::Result<Self> {
        let user: Value = serde_yaml::from_str(content)
            .map_err(|error| anyhow::anyhow!("the settings are not valid YAML: {error}"))?;
        if !user.is_mapping() {
            anyhow::bail!("the settings are empty (or not a map)");
        }
        // upstream `is_use_default_settings`
        let use_defaults = match user.get("use_default_settings") {
            None | Some(Value::Null | Value::Bool(false)) => false,
            Some(Value::Bool(true) | Value::Mapping(_)) => true,
            Some(other) => anyhow::bail!("invalid value for use_default_settings: {other:?}"),
        };

        let open_metrics_configured = user
            .get("general")
            .and_then(|general| general.get("open_metrics"))
            .is_some();
        // the engines the user's file names (the others are the defaults')
        let user_engines: Vec<String> = user
            .get("engines")
            .and_then(Value::as_sequence)
            .into_iter()
            .flatten()
            .filter_map(|engine| Some(engine.get("name")?.as_str()?.to_string()))
            .collect();
        let merged = if use_defaults {
            let defaults: Value = serde_yaml::from_str(DEFAULT_SETTINGS_YAML)
                .map_err(|error| anyhow::anyhow!("the default settings are broken: {error}"))?;
            update_settings(defaults, &user)
        } else {
            user
        };

        let mut settings: Settings = serde_yaml::from_value(merged.clone())?;
        settings.use_default_settings = use_defaults;
        settings.general.open_metrics_configured = open_metrics_configured;
        let raw_engines = merged.get("engines").and_then(Value::as_sequence);
        for (index, engine) in settings.engines.iter_mut().enumerate() {
            engine.builtin = use_defaults && !user_engines.contains(&engine.name);
            let raw = raw_engines.and_then(|engines| engines.get(index)?.get("base_url"));
            if let Some(Value::Sequence(mirrors)) = raw {
                let mirrors = mirrors.iter().filter_map(Value::as_str);
                engine.base_url_mirrors = mirrors.map(str::to_string).collect();
            }
        }
        settings.unknown_keys = unknown_keys(&merged);
        settings.ignored_keys = IGNORED_SETTINGS
            .iter()
            .map(|(path, _)| *path)
            .filter(|path| match path.strip_prefix("engines[].") {
                Some(key) => settings.engines.iter().any(|e| e.extra.contains_key(key)),
                None => lookup(&merged, path).is_some_and(is_set),
            })
            .map(str::to_string)
            .collect();
        for key in &settings.unknown_keys {
            tracing::warn!("settings: unknown key {key} (ignored)");
        }
        settings.apply_env_overrides();
        // upstream: the `plugins` section decides which plugins are loaded
        if merged
            .get("plugins")
            .is_some_and(|plugins| !plugins.is_null())
        {
            settings.search.plugins = settings
                .plugins
                .iter()
                .filter(|plugin| plugin.enabled)
                .map(|plugin| plugin.name.clone())
                .collect();
        }
        settings.prepare_engines()?;
        settings.server.validate()?;
        Ok(settings)
    }

    /// Resolve the networks of the engines (an unknown network is an error:
    /// the engine would bypass its proxy) and drop the engines upstream does
    /// not load: `inactive` ones, `onions` ones without Tor and private ones
    /// (`tokens`, miyami cannot check them).
    fn prepare_engines(&mut self) -> anyhow::Result<()> {
        let request_timeout = self.outgoing.request_timeout;
        let extra = self.outgoing.extra_proxy_timeout;
        let mut keep = Vec::with_capacity(self.engines.len());
        for index in 0..self.engines.len() {
            let tor = self.engine_network(&self.engines[index])?.using_tor_proxy == Some(true);
            let engine = &mut self.engines[index];
            // every request of the engine goes through Tor (upstream adds it
            // to the engines with an onion URL only)
            if tor && extra > 0.0 {
                engine.timeout = Some(engine.timeout.unwrap_or(request_timeout) + extra);
            }
            let private = engine.extra.get("tokens").is_some_and(is_set);
            if private {
                tracing::warn!(
                    "engine {}: private engines (tokens) are not supported, it is not loaded",
                    engine.name
                );
            }
            let onion = !tor
                && engine
                    .categories
                    .iter()
                    .any(|category| category == "onions");
            keep.push(!(engine.inactive || private || onion));
        }
        let mut keep = keep.into_iter();
        self.engines.retain(|_| keep.next().unwrap_or(true));
        Ok(())
    }

    /// The network of an engine (upstream `searx.network.initialize`): the
    /// `outgoing` defaults with the keys of the engine (or of its `network`
    /// map); `network: <name>` takes the network of `outgoing.networks`, of
    /// another engine, `ipv4` or `ipv6`.
    pub fn engine_network(&self, engine: &EngineSettings) -> anyhow::Result<NetworkSettings> {
        let base = self.outgoing.default_network();
        let Some(EngineNetwork::Name(name)) = &engine.network else {
            return Ok(base.overlay(engine.own_network()));
        };
        let local = |address: &str| NetworkSettings {
            local_addresses: Some(vec![address.to_string()]),
            ..NetworkSettings::default()
        };
        let over = match name.as_str() {
            "__DEFAULT__" => NetworkSettings::default(),
            "ipv4" => local("0.0.0.0"),
            "ipv6" => local("::"),
            _ => match self.outgoing.networks.get(name) {
                Some(network) => network.clone(),
                None => self
                    .engines
                    .iter()
                    .find(|other| {
                        other.name == *name
                            && !matches!(other.network, Some(EngineNetwork::Name(_)))
                    })
                    .map(|other| other.own_network().clone())
                    .ok_or_else(|| {
                        anyhow::anyhow!("engine {}: unknown network {name:?}", engine.name)
                    })?,
            },
        };
        Ok(base.overlay(&over))
    }

    /// The User-Agent of the engines that identify themselves (upstream
    /// `searxng_useragent`): `outgoing.useragent_suffix`, else
    /// `general.contact_url`, is appended.
    pub fn searxng_useragent(&self) -> String {
        let suffix = self
            .outgoing
            .useragent_suffix
            .as_deref()
            .filter(|suffix| !suffix.is_empty())
            .or(self.general.contact_url.as_deref())
            .unwrap_or_default();
        let suffix = suffix.strip_prefix("mailto:").unwrap_or(suffix).trim();
        format!("searxng-rs/{} {suffix}", env!("CARGO_PKG_VERSION"))
            .trim()
            .to_string()
    }

    /// Apply the `SEARXNG_*` environment variables (upstream behaviour).
    pub fn apply_env_overrides(&mut self) {
        if let Ok(value) = std::env::var("SEARXNG_BIND_ADDRESS") {
            self.server.bind_address = value;
        }
        if let Ok(value) = std::env::var("SEARXNG_PORT") {
            if let Ok(port) = value.parse() {
                self.server.port = port;
            }
        }
        if let Ok(value) = std::env::var("SEARXNG_SECRET") {
            self.server.secret_key = value;
        }
        if let Ok(value) = std::env::var("SEARXNG_BASE_URL") {
            self.server.base_url = Some(value);
        }
        if let Ok(value) = std::env::var("SEARXNG_LIMITER") {
            self.server.limiter = parses_bool(&value).unwrap_or(self.server.limiter);
        }
        if let Ok(value) = std::env::var("SEARXNG_PUBLIC_INSTANCE") {
            self.server.public_instance =
                parses_bool(&value).unwrap_or(self.server.public_instance);
        }
        if let Ok(value) = std::env::var("SEARXNG_IMAGE_PROXY") {
            self.server.image_proxy = parses_bool(&value).unwrap_or(self.server.image_proxy);
        }
        if let Ok(value) = std::env::var("SEARXNG_METHOD") {
            self.server.method = value;
        }
        if let Ok(value) = std::env::var("SEARXNG_DEBUG") {
            self.general.debug = parses_bool(&value).unwrap_or(self.general.debug);
        }
        if let Ok(value) = std::env::var("SEARXNG_CONTACT_URL") {
            self.general.contact_url = Some(value);
        }
        if let Ok(value) = std::env::var("SEARXNG_VALKEY_URL") {
            self.valkey = Some(value);
        }
        if let Ok(value) = std::env::var("SEARXNG_REDIS_URL") {
            self.redis = Some(value);
        }
    }

    /// Look up the settings of an engine by instance name.
    pub fn engine(&self, name: &str) -> Option<&EngineSettings> {
        self.engines.iter().find(|e| e.name == name)
    }

    /// Is the given output format enabled?
    pub fn format_enabled(&self, format: &str) -> bool {
        self.search.formats.iter().any(|f| f == format)
    }

    /// All shortcuts -> engine name mappings.
    pub fn shortcuts(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for engine in &self.engines {
            if let Some(shortcut) = &engine.shortcut {
                map.insert(shortcut.to_lowercase(), engine.name.clone());
            }
        }
        map
    }
}

fn parses_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// A value that may be `false`, `true` or a string (upstream settings use
/// `false` to disable an optional URL).
fn opt_string(value: Value) -> Result<Option<String>, String> {
    match value {
        Value::Null | Value::Bool(false) => Ok(None),
        Value::Bool(true) => Ok(Some(String::new())),
        Value::String(s) => Ok(Some(s)),
        other => Err(format!("expected a string, got {other:?}")),
    }
}

fn flexible_opt_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    opt_string(Value::deserialize(d)?).map_err(D::Error::custom)
}

/// An engine `base_url`; upstream also accepts a list of mirrors.
fn base_url<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Value::deserialize(d)? {
        // the first mirror; `base_url_mirrors` keeps them all
        Value::Sequence(mirrors) => match mirrors.into_iter().next() {
            Some(first) => opt_string(first),
            None => Ok(None),
        },
        value => opt_string(value),
    }
    .map_err(D::Error::custom)
}

/// A string or a list of strings (a string is one entry).
fn one_or_many_value(value: Value) -> Result<Vec<String>, String> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::String(one) => Ok(vec![one]),
        value => Vec::<String>::deserialize(value).map_err(|error| error.to_string()),
    }
}

fn opt_one_or_many<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let list = one_or_many_value(Value::deserialize(d)?).map_err(D::Error::custom)?;
    Ok((!list.is_empty()).then_some(list))
}

/// Engine categories: a list or a comma separated string (upstream
/// `update_engine_attributes`).
fn categories<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::String(text) => Ok(text
            .split(',')
            .map(str::trim)
            .filter(|category| !category.is_empty())
            .map(str::to_string)
            .collect()),
        value => one_or_many_value(value).map_err(D::Error::custom),
    }
}

/// A port number or a string with one.
fn port_number<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    match Value::deserialize(d)? {
        Value::String(text) => text.trim().parse().map_err(D::Error::custom),
        value => u16::deserialize(value).map_err(D::Error::custom),
    }
}

/// A number, `null` is 0.
fn null_as_zero<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Option::<f64>::deserialize(d).map(Option::unwrap_or_default)
}

/// `valkey: {url: ...}` (upstream), or the URL itself.
fn url_section<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::Mapping(mut section) => opt_string(section.remove("url").unwrap_or(Value::Null)),
        value => opt_string(value),
    }
    .map_err(D::Error::custom)
}

/// The keys of a map (`categories_as_tabs`), or a list.
fn mapping_keys<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::Mapping(map) => map
            .into_iter()
            .map(|(key, _)| {
                key.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| D::Error::custom("a key must be a string"))
            })
            .collect(),
        value => one_or_many_value(value).map_err(D::Error::custom),
    }
}

/// The plugins: upstream's map of `module.Class: {active: bool}` or a list
/// of [`PluginSettings`].
fn plugin_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PluginSettings>, D::Error> {
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::Mapping(map) => map
            .into_iter()
            .map(|(fqn, config)| {
                let fqn = fqn
                    .as_str()
                    .ok_or_else(|| D::Error::custom("a plugin name must be a string"))?;
                let mut settings: HashMap<String, Value> = match config {
                    Value::Null => HashMap::new(),
                    config => serde_yaml::from_value(config).map_err(D::Error::custom)?,
                };
                let enabled = settings
                    .remove("active")
                    .and_then(|active| active.as_bool())
                    .unwrap_or(false);
                Ok(PluginSettings {
                    name: plugin_name(fqn).to_string(),
                    enabled,
                    settings,
                })
            })
            .collect(),
        value => serde_yaml::from_value(value).map_err(D::Error::custom),
    }
}

/// `searx.plugins.calculator.SXNGPlugin` -> `calculator` (the module).
fn plugin_name(fqn: &str) -> &str {
    let module = fqn.rsplit_once('.').map_or(fqn, |(module, _)| module);
    module.rsplit('.').next().unwrap_or(module)
}

/// Recursively merge `overlay` into `base` (overlay wins; upstream
/// `update_dict`).
pub fn merge_values(mut base: Value, overlay: Value) -> Value {
    match (&mut base, overlay) {
        (Value::Mapping(base_map), Value::Mapping(overlay_map)) => {
            for (key, overlay_value) in overlay_map {
                match base_map.get_mut(&key) {
                    Some(base_value) => {
                        let merged = merge_values(base_value.clone(), overlay_value);
                        base_map.insert(key, merged);
                    }
                    None => {
                        base_map.insert(key, overlay_value);
                    }
                }
            }
            base
        }
        (_, overlay) => overlay,
    }
}

/// Merge the user settings into the defaults (upstream
/// `settings_loader.update_settings`): the sections are merged key by key,
/// `categories_as_tabs` (when not empty) and `plugins` are replaced; the
/// default engines are filtered by `use_default_settings.engines.remove` /
/// `keep_only`, a user engine updates the default engine of the same name or
/// is appended.
fn update_settings(mut defaults: Value, user: &Value) -> Value {
    let Some(user_map) = user.as_mapping() else {
        return defaults;
    };
    for (key, value) in user_map {
        if matches!(key.as_str(), Some("use_default_settings" | "engines")) {
            continue;
        }
        let replace = match key.as_str() {
            Some("categories_as_tabs") => value.as_mapping().is_some_and(|tabs| !tabs.is_empty()),
            Some("plugins") => !value.is_null(),
            _ => false,
        };
        let merged = match defaults.get(key) {
            Some(default) if !replace => merge_values(default.clone(), value.clone()),
            _ => value.clone(),
        };
        if let Some(map) = defaults.as_mapping_mut() {
            map.insert(key.clone(), merged);
        }
    }

    let options = user
        .get("use_default_settings")
        .and_then(|options| options.get("engines"));
    let names = |list: Option<&Value>| list.and_then(Value::as_sequence).cloned();
    let remove = names(options.and_then(|options| options.get("remove")));
    let keep_only = names(options.and_then(|options| options.get("keep_only")));
    let user_engines = user.get("engines").and_then(Value::as_sequence);
    if user.get("engines").is_none() && remove.is_none() && keep_only.is_none() {
        return defaults;
    }
    let mut engines = defaults
        .get("engines")
        .and_then(Value::as_sequence)
        .cloned()
        .unwrap_or_default();
    let name = |engine: &Value| engine.get("name").cloned().unwrap_or(Value::Null);
    if let Some(remove) = remove {
        engines.retain(|engine| !remove.contains(&name(engine)));
    }
    if let Some(keep_only) = keep_only {
        engines.retain(|engine| keep_only.contains(&name(engine)));
    }
    for user_engine in user_engines.into_iter().flatten() {
        match engines
            .iter_mut()
            .find(|engine| name(engine) == name(user_engine))
        {
            Some(engine) => *engine = merge_values(engine.clone(), user_engine.clone()),
            None => engines.push(user_engine.clone()),
        }
    }
    if let Some(map) = defaults.as_mapping_mut() {
        map.insert("engines".into(), Value::Sequence(engines));
    }
    defaults
}

/// Does a value set something (not `null`, `false`, `""` or empty)?  A map
/// sets its keys (`general:` of `categories_as_tabs`), unless every value is
/// unset (`valkey: {url: false}`).
fn is_set(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Sequence(list) => !list.is_empty(),
        Value::Mapping(map) => map.values().any(|value| value.is_null() || is_set(value)),
        _ => true,
    }
}

/// The value at a dotted path (`ui.hotkeys`).
fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |value, key| value.get(key))
}

/// The keys of the settings (top level and in [`CHECKED_SECTIONS`]) that
/// are not settings of miyami.
fn unknown_keys(settings: &Value) -> Vec<String> {
    let known = serde_yaml::to_value(Settings::default()).unwrap_or_default();
    let mut unknown = Vec::new();
    for (key, section) in settings.as_mapping().into_iter().flatten() {
        let name = key.as_str().unwrap_or("?");
        let Some(known_section) = known.get(key) else {
            if name != "use_default_settings" {
                unknown.push(name.to_string());
            }
            continue;
        };
        if !CHECKED_SECTIONS.contains(&name) {
            continue;
        }
        for (key, _) in section.as_mapping().into_iter().flatten() {
            if known_section.get(key).is_none() {
                unknown.push(format!("{name}.{}", key.as_str().unwrap_or("?")));
            }
        }
    }
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_defaults() {
        let settings = Settings::from_yaml("use_default_settings: true").unwrap();
        assert_eq!(settings.server.port, 8888);
        assert!(!settings.engines.is_empty());
    }

    #[test]
    fn the_suspension_times_follow_upstream() {
        let yaml = "use_default_settings: false\nsearch:\n  ban_time_on_fail: 5\n  max_ban_time_on_fail: 12\n  suspended_times:\n    SearxEngineCaptcha: 99999999999999999\n";
        let search = Settings::from_yaml(yaml).unwrap().search;
        assert_eq!(search.ban_time(1), 5);
        assert_eq!(search.ban_time(2), 10);
        assert_eq!(search.ban_time(3), 12);
        assert_eq!(search.ban_time(u64::MAX), 12);
        // a huge value is capped, a missing one is upstream's default
        assert_eq!(search.suspended_time("SearxEngineCaptcha"), MAX_SUSPENSION);
        assert_eq!(search.suspended_time("SearxEngineTooManyRequests"), 3600);
        assert_eq!(search.suspended_time("SearxEngineAccessDenied"), 86400);
    }

    #[test]
    fn user_settings_win() {
        let settings =
            Settings::from_yaml("use_default_settings: true\nserver:\n  port: 9999\n").unwrap();
        assert_eq!(settings.server.port, 9999);
    }

    #[test]
    fn parses_engines() {
        let yaml = "use_default_settings: false\nengines:\n  - name: my ddg\n    engine: duckduckgo\n    shortcut: my\n    categories: [general]\n";
        let settings = Settings::from_yaml(yaml).unwrap();
        assert_eq!(settings.engines.len(), 1);
        assert_eq!(settings.engines[0].engine_type(), "duckduckgo");
        assert_eq!(
            settings.shortcuts().get("my").map(String::as_str),
            Some("my ddg")
        );
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;

    #[test]
    fn the_default_settings_have_engines() {
        let settings = Settings::from_yaml("use_default_settings: true").unwrap();
        assert!(
            settings.engines.len() > 10,
            "the default settings have only {} engines",
            settings.engines.len()
        );
        assert!(!settings.engines[0].name.is_empty());
    }

    #[test]
    fn the_user_engines_are_merged_by_name() {
        let defaults = Settings::from_yaml("use_default_settings: true").unwrap();
        let yaml = "use_default_settings: true\nengines:\n  - name: mine\n    engine: duckduckgo\n    categories: [general]\n  - name: google\n    shortcut: gg\n";
        let settings = Settings::from_yaml(yaml).unwrap();
        // upstream update_settings: a new engine is appended, a known one updated
        assert_eq!(settings.engines.len(), defaults.engines.len() + 1);
        assert_eq!(settings.engines.last().unwrap().name, "mine");
        let google = settings.engine("google").unwrap();
        assert_eq!(google.shortcut.as_deref(), Some("gg"));
        assert_eq!(google.engine, "google");
    }

    #[test]
    fn keep_only_and_remove_filter_the_default_engines() {
        let yaml = "use_default_settings:\n  engines:\n    keep_only: [google, bing, wikipedia]\n    remove: [bing]\nengines:\n  - name: mine\n    engine: duckduckgo\n";
        let settings = Settings::from_yaml(yaml).unwrap();
        let names: Vec<&str> = settings.engines.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["wikipedia", "google", "mine"]);
        assert!(settings.use_default_settings);
        assert!(Settings::from_yaml("use_default_settings: 3").is_err());
    }

    #[test]
    fn reads_the_engines_of_a_yaml_file() {
        let yaml = "engines:\n  - name: duckduckgo\n    engine: duckduckgo\n    shortcut: ddg\n    categories: [general]\n    disabled: false\n";
        let settings = Settings::from_yaml(yaml).unwrap();
        assert_eq!(settings.engines.len(), 1);
        assert_eq!(settings.engines[0].name, "duckduckgo");
        assert_eq!(settings.engines[0].engine_type(), "duckduckgo");
        assert_eq!(settings.engines[0].categories, vec!["general".to_string()]);
    }
}

#[cfg(test)]
mod deploy_tests {
    use super::*;

    #[test]
    fn the_address_lists_are_checked() {
        let settings =
            Settings::from_yaml("server:\n  pass_ip: ['172.16.0.0/12', 'fe80::/10']\n").unwrap();
        assert_eq!(settings.server.pass_ip.len(), 2);
        // the default trusts only the local reverse proxy
        assert_eq!(settings.server.trusted_proxies, ["127.0.0.0/8", "::1"]);
        let error = Settings::from_yaml("server:\n  block_ip: ['257.1.1.1']\n").unwrap_err();
        assert!(error.to_string().contains("server.block_ip"), "{error}");
    }

    #[test]
    fn the_placeholder_secret_is_not_a_secret() {
        let mut server = ServerSettings::default();
        assert!(!server.secret_key_is_set());
        server.secret_key = "change-me-in-production".into();
        assert!(!server.secret_key_is_set());
        server.secret_key = "4f9d0c1e8a".into();
        assert!(server.secret_key_is_set());
    }

    #[test]
    fn a_broken_settings_file_is_an_error() {
        // a duplicate key (a very common mistake) must not start an instance
        // without any engine
        let yaml = "server:\n  port: 8080\n  port: 9090\n";
        assert!(Settings::from_yaml(yaml).is_err());
        assert!(Settings::from_yaml("").is_err());
    }

    #[test]
    fn hostnames_rules_load_relative_to_settings_file() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hostnames/settings.yml");
        let settings = Settings::from_file(&path).unwrap();
        assert_eq!(
            settings.hostnames,
            serde_yaml::from_str::<Value>(
                r#"
replace:
  '^(www\.)?example\.com$': example.org
remove: ['^bad\.example$']
high_priority: ['^preferred\.example$']
low_priority: ['^low\.example$']
"#,
            )
            .unwrap()
        );
        let path = path.with_file_name("missing.yml");
        let error = Settings::from_file(&path).unwrap_err();
        assert!(error.to_string().contains("hostnames.replace"), "{error}");
    }

    #[test]
    fn the_implicit_default_metrics_setting_keeps_legacy_exposure() {
        let settings = Settings::from_yaml("use_default_settings: true").unwrap();
        assert_eq!(settings.general.open_metrics.as_deref(), Some(""));
        assert!(!settings.general.open_metrics_configured);
        let settings =
            Settings::from_yaml("use_default_settings: true\ngeneral:\n  open_metrics: ''\n")
                .unwrap();
        assert!(settings.general.open_metrics_configured);
    }

    #[test]
    fn the_deployed_settings_have_engines() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/settings.yml");
        let settings = Settings::from_file(&path).unwrap();
        assert!(
            settings.engines.len() > 10,
            "the deployed settings have only {} engines",
            settings.engines.len()
        );
    }
}
