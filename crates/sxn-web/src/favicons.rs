//! Favicons next to the result URLs (upstream `searx/favicons/`).
//!
//! A *resolver* (allesedv, duckduckgo, google, kagi, yandex) knows the
//! favicon of a domain; `/favicon_proxy?authority=<host>&h=<hmac>` asks the
//! resolver of the user through the client that only reaches public
//! addresses, so the browser never talks to the resolver.  The answers
//! (also "no favicon") are cached in memory and, when `favicons.toml` names
//! a `cache_dir`, on disk.
//!
//! `favicons.toml` (upstream's format, next to the settings file or in
//! `/etc/searxng`) sets the cache and the proxy; without a
//! `[favicons.proxy.resolver_map]` the only resolver is the one of
//! `search.favicon_resolver`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use axum::body::Bytes;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};
use sxn_core::engine::EngineResult;
use sxn_core::http::HttpClient;
use sxn_core::preferences::Preferences;
use sxn_core::settings::Settings;

use crate::state::SharedState;

/// The resolvers of upstream `searx/favicons/resolvers.py`.
pub const RESOLVERS: &[&str] = &["allesedv", "duckduckgo", "google", "kagi", "yandex"];

/// The largest favicon the proxy reads from a resolver.
pub const MAX_FAVICON_SIZE: usize = 256 * 1024;

/// The memory cache never holds more than this (upstream keeps its 50 MB on
/// disk; the disk cache of miyami uses `LIMIT_TOTAL_BYTES`).
const MEMORY_LIMIT: usize = 8 * 1024 * 1024;

/// The favicon of a domain without one (upstream `empty_favicon.svg`, in
/// the neutral grey of the interface).
pub const DEFAULT_FAVICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" viewBox="0 0 24 24"><path fill="#85858f" d="M11 20.85a.92.92 0 0 1-1.1.93A10 10 0 0 1 2.06 13c-.06-.55.4-1 .95-1h3a1 1 0 0 1 1 1 3 3 0 0 0 3 3 1 1 0 0 1 1 1v3.85Zm6-1.92c0 .77.83 1.23 1.42.74a10 10 0 0 0 2.03-2.32c.39-.61-.09-1.35-.81-1.35H18a1 1 0 0 0-1 1v1.93ZM12 2a10 10 0 0 1 6.65 2.53c.61.55.17 1.47-.65 1.47h-.15A2.85 2.85 0 0 0 15 8.85c0 .33-.18.62-.47.77l-.08.04a1 1 0 0 1-.9 0l-.08-.04a.85.85 0 0 1-.47-.77A2.85 2.85 0 0 0 10.15 6H10a1 1 0 0 1-1-1V3.2c0-.44.28-.84.7-.94C10.45 2.1 11.22 2 12 2Z"/><path fill="#85858f" d="M3.42 10c-.63 0-1.1-.58-.9-1.18.6-1.8 1.7-3.36 3.12-4.53C6.2 3.82 7 4.26 7 5a3 3 0 0 0 3 3h.15c.47 0 .85.38.85.85 0 1.09.61 2.07 1.58 2.56l.08.04a3 3 0 0 0 2.68 0l.08-.04A2.85 2.85 0 0 0 17 8.85c0-.47.38-.85.85-.85h2.66c.4 0 .77.23.9.6a9.98 9.98 0 0 1 .52 4.6.94.94 0 0 1-.95.8H18a3 3 0 0 0-3 3v3.8c0 .44-.28.84-.7.94l-.2.04a.92.92 0 0 1-1.1-.93V17a3 3 0 0 0-3-3 1 1 0 0 1-1-1 3 3 0 0 0-3-3H3.42Z"/></svg>"##;

/// A favicon (the data and its mime type); `None`: the resolver has none.
pub type Favicon = Option<(Bytes, String)>;

// ----------------------------------------------------------------- config --

/// `favicons.toml` (upstream `FaviconConfig`).
#[derive(Debug, Clone)]
pub struct FaviconConfig {
    /// `Cache-Control: max-age` of the proxy answers.
    pub max_age: u64,
    /// The key of the HMAC of the proxy URLs (default: `server.secret_key`).
    pub secret_key: Option<String>,
    /// Timeout of the resolvers (default: `outgoing.request_timeout`).
    pub resolver_timeout: Option<f64>,
    /// `[favicons.proxy.resolver_map]`: the name users choose -> resolver.
    pub resolver_map: Option<Vec<(String, &'static str)>>,
    /// `[favicons.cache]`.
    pub cache: CacheConfig,
}

/// `[favicons.cache]` (upstream `FaviconCacheConfig`).
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// `HOLD_TIME`: seconds a cached answer is used.
    pub hold_time: u64,
    /// `LIMIT_TOTAL_BYTES` of the cache.
    pub limit_total_bytes: usize,
    /// `BLOB_MAX_BYTES`: a larger favicon is not cached.
    pub blob_max_bytes: usize,
    /// `MAINTENANCE_PERIOD` (seconds) of the disk cache.
    pub maintenance_period: u64,
    /// `MAINTENANCE_MODE = "auto"` (`"off"`: an external process cleans up).
    pub maintenance: bool,
    /// The folder of the disk cache (miyami: there is no SQLite database;
    /// `db_type = "mem"` turns it off).
    pub cache_dir: Option<PathBuf>,
}

impl Default for FaviconConfig {
    fn default() -> Self {
        Self {
            max_age: 60 * 60 * 24 * 7,
            secret_key: None,
            resolver_timeout: None,
            resolver_map: None,
            cache: CacheConfig::default(),
        }
    }
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            hold_time: 60 * 60 * 24 * 30,
            limit_total_bytes: 50 * 1024 * 1024,
            blob_max_bytes: 20 * 1024,
            maintenance_period: 60 * 60,
            maintenance: true,
            cache_dir: None,
        }
    }
}

impl FaviconConfig {
    /// Read `favicons.toml`; `cfg_schema` must be 1 (upstream `from_toml_file`).
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let values = parse_toml(text)?;
        let get = |key: &str| values.get(&format!("favicons.{key}")).map(String::as_str);
        let number = |key: &str| -> Result<Option<u64>, String> {
            get(key)
                .map(|value| {
                    value
                        .replace('_', "")
                        .parse::<u64>()
                        .map_err(|_| format!("{key}: {value} is not a number"))
                })
                .transpose()
        };
        if get("cfg_schema") != Some("1") {
            return Err(format!(
                "config schema version 1 is needed, version {} is given",
                get("cfg_schema").unwrap_or("none")
            ));
        }
        let mut config = Self::default();
        let cache = &mut config.cache;
        config.max_age = number("proxy.max_age")?.unwrap_or(config.max_age);
        config.secret_key = get("proxy.secret_key").map(str::to_string);
        config.resolver_timeout = number("proxy.resolver_timeout")?.map(|seconds| seconds as f64);
        cache.hold_time = number("cache.HOLD_TIME")?.unwrap_or(cache.hold_time);
        cache.limit_total_bytes =
            number("cache.LIMIT_TOTAL_BYTES")?.map_or(cache.limit_total_bytes, |n| n as usize);
        cache.blob_max_bytes =
            number("cache.BLOB_MAX_BYTES")?.map_or(cache.blob_max_bytes, |n| n as usize);
        cache.maintenance_period =
            number("cache.MAINTENANCE_PERIOD")?.unwrap_or(cache.maintenance_period);
        cache.maintenance = get("cache.MAINTENANCE_MODE") != Some("off");
        if get("cache.db_type") != Some("mem") {
            cache.cache_dir = get("cache.cache_dir").map(PathBuf::from);
        }
        // "name" = "searx.favicons.resolvers.<resolver>"
        let mut map: Vec<(String, &'static str)> = Vec::new();
        for (key, value) in &values {
            let Some(name) = key.strip_prefix("favicons.proxy.resolver_map.") else {
                continue;
            };
            let function = value.rsplit('.').next().unwrap_or_default();
            match RESOLVERS.iter().find(|resolver| **resolver == function) {
                Some(resolver) => map.push((name.to_string(), resolver)),
                None => return Err(format!("resolver {value} is not implemented")),
            }
        }
        if values.contains_key("favicons.proxy.resolver_map") || !map.is_empty() {
            map.sort();
            config.resolver_map = Some(map);
        }
        Ok(config)
    }
}

/// The `section.key = value` pairs of a TOML file: the part of TOML that
/// `favicons.toml` uses (tables, numbers and strings).  An empty table is
/// listed as `section = ""`.
fn parse_toml(text: &str) -> Result<HashMap<String, String>, String> {
    let unquote = |value: &str| {
        let value = value.trim();
        value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value)
            .to_string()
    };
    let mut values = HashMap::new();
    let mut section = String::new();
    for (number, line) in text.lines().enumerate() {
        let line = strip_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            values.insert(section.clone(), String::new());
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {}: expected key = value", number + 1));
        };
        values.insert(format!("{section}.{}", unquote(key)), unquote(value));
    }
    Ok(values)
}

/// A line without its `# comment` (a `#` in a string stays).
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (index, c) in line.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (c, Some(open)) if c == open => quote = None,
            ('#', None) => return &line[..index],
            _ => {}
        }
    }
    line
}

/// The configuration: `favicons.toml` in the folder of the settings
/// (upstream `get_user_cfg_folder`), else in `/etc/searxng`, else the
/// defaults.
static CONFIG: Lazy<FaviconConfig> = Lazy::new(|| {
    // shortcut: only SEARXNG_SETTINGS_PATH is seen, not --settings; pass the
    // folder from main.rs if the flag is used for favicons.toml
    let folder = match std::env::var_os("SEARXNG_SETTINGS_PATH").map(PathBuf::from) {
        Some(path) if path.is_dir() => path,
        Some(path) => path.parent().map(Path::to_path_buf).unwrap_or_default(),
        None => PathBuf::from("/etc/searxng"),
    };
    let file = folder.join("favicons.toml");
    let Ok(text) = std::fs::read_to_string(&file) else {
        return FaviconConfig::default();
    };
    FaviconConfig::from_toml(&text).unwrap_or_else(|error| {
        tracing::error!("{}: {error} (the defaults are used)", file.display());
        FaviconConfig::default()
    })
});

/// The cache of the favicons of the instance.
static CACHE: Lazy<FaviconCache> = Lazy::new(|| FaviconCache::new(CONFIG.cache.clone()));

/// The cache of the instance.
pub fn cache() -> &'static FaviconCache {
    &CACHE
}

/// The key of the HMAC of the proxy URLs.
pub fn secret(settings: &Settings) -> String {
    CONFIG
        .secret_key
        .clone()
        .unwrap_or_else(|| settings.server.secret_key.clone())
}

/// The resolvers users can choose: the resolver map of `favicons.toml`, else
/// the resolver of `search.favicon_resolver` (upstream `CFG.resolver_map`).
pub fn resolvers(settings: &Settings) -> Vec<(String, &'static str)> {
    CONFIG.resolver_map.clone().unwrap_or_else(|| {
        settings
            .search
            .favicon_resolver
            .as_deref()
            .and_then(|name| RESOLVERS.iter().find(|resolver| **resolver == name))
            .map(|resolver| vec![(resolver.to_string(), *resolver)])
            .unwrap_or_default()
    })
}

/// The names of the resolvers (for the preferences).
pub fn resolver_names(settings: &Settings) -> Vec<String> {
    resolvers(settings)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// The resolver the user chose, if it is one of the instance.
pub fn active_resolver(
    settings: &Settings,
    preferences: &Preferences,
) -> Option<(String, &'static str)> {
    let name = preferences.favicon_resolver.as_deref()?;
    resolvers(settings)
        .into_iter()
        .find(|(resolver, _)| resolver == name)
}

// -------------------------------------------------------------- resolvers --

/// The URL a resolver is asked for the favicon of `authority`.
pub fn resolver_url(resolver: &str, authority: &str) -> String {
    match resolver {
        "allesedv" => format!("https://f1.allesedv.com/32/{authority}"),
        "duckduckgo" => format!("https://icons.duckduckgo.com/ip2/{authority}.ico"),
        // www.google.com/s2/favicons redirects here
        "google" => format!(
            "https://t1.gstatic.com/faviconV2?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&url=https://{authority}&size=32"
        ),
        "kagi" => format!("https://news.kagi.com/api/favicon-proxy?domain={authority}&quality=fast"),
        _ => format!("https://favicon.yandex.net/favicon/{authority}"),
    }
}

/// Is the answer of a resolver a favicon?  Upstream's rules (allesedv sends a
/// GIF for "none", yandex a 1x1 PNG of 70 bytes), and only images up to
/// [`MAX_FAVICON_SIZE`].
pub fn accept(resolver: &str, status: u16, mime: Option<&str>, body: Vec<u8>) -> Favicon {
    let mime = mime?.trim();
    let ok = status == 200
        && !body.is_empty()
        && body.len() <= MAX_FAVICON_SIZE
        && mime.starts_with("image/")
        && match resolver {
            "allesedv" => mime != "image/gif",
            "yandex" => body.len() > 70,
            _ => true,
        };
    ok.then(|| (Bytes::from(body), mime.to_string()))
}

/// Ask a resolver (through the client of the user URLs).
async fn fetch(
    http: &HttpClient,
    resolver: &str,
    authority: &str,
    timeout: Duration,
) -> EngineResult<Favicon> {
    let headers = [
        ("User-Agent", sxn_core::http::random_user_agent()),
        ("Accept", "image/*"),
    ];
    let url = resolver_url(resolver, authority);
    let response = http.get_public(&url, &headers, timeout).await?;
    let status = response.status().as_u16();
    if status != 200 {
        return Ok(None);
    }
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = sxn_core::http::read_body(response, MAX_FAVICON_SIZE).await?;
    Ok(accept(resolver, status, mime.as_deref(), body))
}

/// The favicon of `authority`: from the cache, else from the resolver
/// (upstream `search_favicon`).  A failed request is not cached (upstream
/// caches it as "no favicon" for `HOLD_TIME`).
async fn search_favicon(
    state: &SharedState,
    name: &str,
    resolver: &str,
    authority: &str,
) -> Favicon {
    if let Some(favicon) = CACHE.get(name, authority).await {
        return favicon;
    }
    let seconds = CONFIG
        .resolver_timeout
        .unwrap_or(state.settings.outgoing.request_timeout);
    let timeout = Duration::from_secs_f64(seconds.clamp(0.5, 30.0));
    match fetch(&state.search.http, resolver, authority, timeout).await {
        Ok(favicon) => {
            CACHE.set(name, authority, favicon.clone()).await;
            favicon
        }
        Err(error) => {
            tracing::debug!("favicon of {authority} from {resolver}: {error}");
            None
        }
    }
}

// ------------------------------------------------------------------ proxy --

/// `/favicon_proxy?authority=<host>&h=<hmac>` (upstream `favicon_proxy`).
pub async fn proxy(
    state: &SharedState,
    preferences: &Preferences,
    params: &HashMap<String, String>,
) -> Response {
    let authority = params
        .get("authority")
        .map(String::as_str)
        .unwrap_or_default();
    // an RFC 3986 authority (miyami: a host and a port, nothing else)
    let valid = !authority.is_empty()
        && authority
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c));
    let signature = params.get("h").map(String::as_str).unwrap_or_default();
    if !valid || !crate::routes::is_hmac_of(&secret(&state.settings), authority, signature) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some((name, resolver)) = active_resolver(&state.settings, preferences) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let max_age = HeaderValue::from_str(&format!("max-age={}", CONFIG.max_age))
        .unwrap_or_else(|_| HeaderValue::from_static("max-age=604800"));
    match search_favicon(state, &name, resolver, authority).await {
        Some((data, mime)) => (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_str(&mime)
                        .unwrap_or_else(|_| HeaderValue::from_static("image/x-icon")),
                ),
                (header::CACHE_CONTROL, max_age),
                // an SVG opened on its own must not run scripts on this origin
                (
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(
                        "default-src 'none'; style-src 'unsafe-inline'; sandbox",
                    ),
                ),
            ],
            data,
        )
            .into_response(),
        None => (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("image/svg+xml"),
                ),
                (header::CACHE_CONTROL, max_age),
            ],
            DEFAULT_FAVICON,
        )
            .into_response(),
    }
}

/// The URL of the favicon of `authority` (upstream `favicon_url`; miyami
/// always links the proxy, the browser caches its answers for `max_age`).
pub fn favicon_url(secret: &str, authority: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("authority", authority)
        .append_pair("h", &crate::routes::new_hmac(secret, authority))
        .finish();
    format!("/favicon_proxy?{query}")
}

/// The tera filter `favicon_url`: the favicon URL of the host (and port) of
/// a result URL, empty for an URL without a host.
pub fn favicon_url_filter(
    secret: String,
) -> impl Fn(&tera::Value, &HashMap<String, tera::Value>) -> tera::Result<tera::Value> + Send + Sync
{
    move |value, _| {
        let authority = url::Url::parse(value.as_str().unwrap_or_default())
            .ok()
            .and_then(|url| {
                let host = url.host_str()?.to_string();
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host,
                })
            });
        Ok(tera::Value::String(
            authority.map_or_else(String::new, |authority| favicon_url(&secret, &authority)),
        ))
    }
}

// ------------------------------------------------------------------ cache --

/// The favicon cache (upstream `FaviconCache`): in memory, bounded by
/// `LIMIT_TOTAL_BYTES` (at most 8 MiB), and optionally in a folder.
pub struct FaviconCache {
    config: CacheConfig,
    memory: Mutex<Memory>,
    last_maintenance: Mutex<Instant>,
}

#[derive(Default)]
struct Memory {
    entries: HashMap<String, (Favicon, Instant)>,
    bytes: usize,
}

/// What an entry of the memory cache costs (the key and the overhead too, so
/// many "no favicon" answers are bounded as well).
fn entry_size(key: &str, favicon: &Favicon) -> usize {
    key.len()
        + 64
        + favicon
            .as_ref()
            .map_or(0, |(data, mime)| data.len() + mime.len())
}

/// The file of a cache entry: a hash, so nothing of the request reaches the
/// file system.
fn file_name(key: &str) -> String {
    Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Is this a file of the cache (64 hex digits, or one being written)?
fn is_cache_file(name: &str) -> bool {
    let hash = name.split('.').next().unwrap_or_default();
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

impl FaviconCache {
    /// An empty cache.
    pub fn new(config: CacheConfig) -> Self {
        Self {
            config,
            memory: Mutex::new(Memory::default()),
            last_maintenance: Mutex::new(Instant::now()),
        }
    }

    /// The cached answer of `resolver` for `authority`, `None` if there is
    /// none (or it is older than `HOLD_TIME`).
    pub async fn get(&self, resolver: &str, authority: &str) -> Option<Favicon> {
        let key = format!("{resolver}:{authority}");
        let hold = Duration::from_secs(self.config.hold_time);
        {
            let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((favicon, stored)) = memory.entries.get(&key) {
                if stored.elapsed() < hold {
                    return Some(favicon.clone());
                }
            }
        }
        let path = self.config.cache_dir.as_ref()?.join(file_name(&key));
        let modified = tokio::fs::metadata(&path).await.ok()?.modified().ok()?;
        if modified.elapsed().map_or(true, |age| age >= hold) {
            return None;
        }
        let content = tokio::fs::read(&path).await.ok()?;
        let newline = content.iter().position(|b| *b == b'\n')?;
        let mime = String::from_utf8_lossy(&content[..newline]).into_owned();
        let favicon =
            (!mime.is_empty()).then(|| (Bytes::from(content[newline + 1..].to_vec()), mime));
        self.remember(key, favicon.clone());
        Some(favicon)
    }

    /// Cache an answer; a favicon over `BLOB_MAX_BYTES` is not cached.
    pub async fn set(&self, resolver: &str, authority: &str, favicon: Favicon) {
        if favicon
            .as_ref()
            .is_some_and(|(data, _)| data.len() > self.config.blob_max_bytes)
        {
            return;
        }
        let key = format!("{resolver}:{authority}");
        self.remember(key.clone(), favicon.clone());
        let Some(folder) = self.config.cache_dir.clone() else {
            return;
        };
        // mime \n data; "no favicon" is an empty mime
        let mut content = Vec::new();
        if let Some((data, mime)) = &favicon {
            content.extend_from_slice(mime.as_bytes());
            content.push(b'\n');
            content.extend_from_slice(data);
        } else {
            content.push(b'\n');
        }
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let name = file_name(&key);
        let temporary = folder.join(format!(
            "{name}.{}.{}",
            std::process::id(),
            WRITES.fetch_add(1, Ordering::Relaxed)
        ));
        let written = async {
            tokio::fs::create_dir_all(&folder).await?;
            tokio::fs::write(&temporary, &content).await?;
            tokio::fs::rename(&temporary, folder.join(&name)).await
        };
        if let Err(error) = written.await {
            tracing::debug!("favicon cache {}: {error}", folder.display());
            let _ = tokio::fs::remove_file(&temporary).await;
        }
        self.maybe_maintain(folder);
    }

    /// Keep an entry in memory, drop the oldest ones over the limit.
    fn remember(&self, key: String, favicon: Favicon) {
        let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        memory.bytes += entry_size(&key, &favicon);
        if let Some((old, _)) = memory
            .entries
            .insert(key.clone(), (favicon, Instant::now()))
        {
            memory.bytes -= entry_size(&key, &old);
        }
        let limit = self.config.limit_total_bytes.min(MEMORY_LIMIT);
        if memory.bytes <= limit {
            return;
        }
        let mut by_age: Vec<(Instant, String)> = memory
            .entries
            .iter()
            .map(|(key, (_, stored))| (*stored, key.clone()))
            .collect();
        by_age.sort();
        for (_, key) in by_age {
            if memory.bytes <= limit * 3 / 4 {
                break;
            }
            if let Some((favicon, _)) = memory.entries.remove(&key) {
                memory.bytes -= entry_size(&key, &favicon);
            }
        }
    }

    /// The number of entries and the bytes of the memory cache.
    pub fn memory_usage(&self) -> (usize, usize) {
        let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        (memory.entries.len(), memory.bytes)
    }

    /// Run the maintenance of the disk cache once per `MAINTENANCE_PERIOD`
    /// (upstream `MAINTENANCE_MODE = "auto"`).
    fn maybe_maintain(&self, folder: PathBuf) {
        if !self.config.maintenance {
            return;
        }
        {
            let mut last = self
                .last_maintenance
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if last.elapsed() < Duration::from_secs(self.config.maintenance_period) {
                return;
            }
            *last = Instant::now();
        }
        let hold = Duration::from_secs(self.config.hold_time);
        let limit = self.config.limit_total_bytes as u64;
        tokio::task::spawn_blocking(move || maintain(&folder, hold, limit));
    }
}

/// Drop the cache files older than `hold`, then the oldest ones over `limit`
/// bytes (upstream `FaviconCacheSQLite.maintenance`).  Only the files of the
/// cache are touched.
pub fn maintain(folder: &Path, hold: Duration, limit: u64) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() || !is_cache_file(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if modified.elapsed().is_ok_and(|age| age >= hold) {
            let _ = std::fs::remove_file(entry.path());
        } else {
            files.push((modified, metadata.len(), entry.path()));
        }
    }
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    files.sort();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_are_stripped_outside_strings() {
        assert_eq!(strip_comment("a = 1 # x"), "a = 1 ");
        assert_eq!(strip_comment("a = \"#1\" # x"), "a = \"#1\" ");
    }

    #[test]
    fn only_cache_files_are_maintained() {
        assert!(is_cache_file(&file_name("duckduckgo:example.org")));
        assert!(is_cache_file(&format!("{}.12.3", file_name("x"))));
        assert!(!is_cache_file("settings.yml"));
    }
}
