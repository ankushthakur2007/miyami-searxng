//! Bot detection (upstream `searx/botdetection`): the probes of the HTTP
//! headers, the `ip_limit` windows and the `link_token` that marks a real
//! browser.
//!
//! The counters live in the process or, with `valkey.url`, in valkey: then
//! several instances share them (upstream's sliding window script).

use std::collections::VecDeque;
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::{header, HeaderMap};
use dashmap::DashMap;
use once_cell::sync::Lazy;
use regex::Regex;
use tokio::sync::Mutex;

/// Time (s) of the window of the *burst* requests.
pub const BURST_WINDOW: u64 = 20;
/// Requests of an address in [`BURST_WINDOW`].
pub const BURST_MAX: u64 = 15;
/// Requests of a suspicious address in [`BURST_WINDOW`].
pub const BURST_MAX_SUSPICIOUS: u64 = 2;
/// Time (s) of the longer window.
pub const LONG_WINDOW: u64 = 600;
/// Requests of an address in [`LONG_WINDOW`].
pub const LONG_MAX: u64 = 150;
/// Requests of a suspicious address in [`LONG_WINDOW`].
pub const LONG_MAX_SUSPICIOUS: u64 = 10;
/// Time (s) of the window of the API requests (`format` is not html).
pub const API_WINDOW: u64 = 3600;
/// API requests of an address in [`API_WINDOW`].
pub const API_MAX: u64 = 4;
/// Time (s) an address stays suspicious.
pub const SUSPICIOUS_IP_WINDOW: u64 = 3600 * 24 * 30;
/// Requests of a suspicious address in [`SUSPICIOUS_IP_WINDOW`].
pub const SUSPICIOUS_IP_MAX: u64 = 3;
/// Lifetime (s) of the CSS token.
pub const TOKEN_LIVE_TIME: u64 = 600;
/// Lifetime (s) of the ping of a client.
pub const PING_LIVE_TIME: u64 = 3600;

/// The addresses of the SearXNG organization (`check.searx.space`), passed
/// like upstream's `pass_searxng_org`.
const SEARXNG_ORG: &[&str] = &["167.235.158.251", "2a01:04f8:1c1c:8fc2::/64"];

/// What the bot detection decides about a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Too many requests (429), with the reason for the log.
    TooMany(&'static str),
    /// Back to the start page (302).
    Redirect(&'static str),
}

/// upstream `http_accept`: a browser accepts HTML.
pub fn http_accept(headers: &HeaderMap) -> Option<Verdict> {
    let accept = header_value(headers, header::ACCEPT);
    let html = accept.split(',').any(|item| {
        let mime = item.split(';').next().unwrap_or_default().trim();
        ["text/html", "text/*", "*/*"]
            .iter()
            .any(|accepted| mime.eq_ignore_ascii_case(accepted))
    });
    (!html).then_some(Verdict::TooMany(
        "HTTP header Accept did not contain text/html",
    ))
}

/// upstream `http_accept_encoding`: a browser accepts gzip or deflate.
pub fn http_accept_encoding(headers: &HeaderMap) -> Option<Verdict> {
    let encoding = header_value(headers, header::ACCEPT_ENCODING);
    let compressed = encoding
        .split(',')
        .any(|item| matches!(item.trim(), "gzip" | "deflate"));
    (!compressed).then_some(Verdict::TooMany(
        "HTTP header Accept-Encoding did not contain gzip nor deflate",
    ))
}

/// upstream `http_accept_language`: a browser sends its languages.
pub fn http_accept_language(headers: &HeaderMap) -> Option<Verdict> {
    let language = header_value(headers, header::ACCEPT_LANGUAGE);
    language
        .trim()
        .is_empty()
        .then_some(Verdict::TooMany("missing HTTP header Accept-Language"))
}

/// upstream `http_connection`: `Connection: close` is a bot.  Upstream's
/// limiter does not run this probe (a reverse proxy may send it), neither
/// does miyami's.
pub fn http_connection(headers: &HeaderMap) -> Option<Verdict> {
    (header_value(headers, header::CONNECTION).trim() == "close")
        .then_some(Verdict::TooMany("HTTP header 'Connection=close"))
}

/// upstream `http_user_agent`: the user agents of known bots and libraries
/// (matched at the start, like Python's `re.match`); none is "unknown".
pub fn http_user_agent(headers: &HeaderMap) -> Option<Verdict> {
    static USER_AGENT: Lazy<Regex> = Lazy::new(|| {
        let farside =
            regex::escape("Mozilla/5.0 (compatible; Farside/0.1.0; +https://farside.link)");
        Regex::new(&format!(
            "^(unknown\
             |[Cc][Uu][Rr][Ll]|[wW]get|Scrapy|splash|JavaFX|FeedFetcher|python-requests|Go-http-client|Java|Jakarta|okhttp\
             |HttpClient|Jersey|Python|libwww-perl|Ruby|SynHttpClient|UniversalFeedParser|Googlebot|GoogleImageProxy\
             |bingbot|Baiduspider|yacybot|YandexMobileBot|YandexBot|Yahoo! Slurp|MJ12bot|AhrefsBot|archive.org_bot|msnbot\
             |MJ12bot|SeznamBot|linkdexbot|Netvibes|SMTBot|zgrab|James BOT|Sogou|Abonti|Pixray|Spinn3r|SemrushBot|Exabot\
             |ZmEu|BLEXBot|bitlybot|HeadlessChrome\
             |{farside}|.*PetalBot.*)"
        ))
        .expect("valid regex")
    });
    let agent = headers
        .get(header::USER_AGENT)
        .map_or("unknown", |value| value.to_str().unwrap_or_default());
    USER_AGENT
        .is_match(agent)
        .then_some(Verdict::TooMany("bot detected, HTTP header User-Agent"))
}

/// upstream `http_sec_fetch`: a browser that knows the `Sec-Fetch-*`
/// headers sends `Sec-Fetch-Mode` (only over HTTPS).  Like upstream only the
/// mode decides: its checks of `Sec-Fetch-Site` and `Sec-Fetch-Dest` have no
/// effect.
pub fn http_sec_fetch(headers: &HeaderMap, secure: bool) -> Option<Verdict> {
    if !secure || !is_browser_supported(&header_value(headers, header::USER_AGENT)) {
        return None;
    }
    let mode = header_value(headers, "sec-fetch-mode");
    (!matches!(mode.as_str(), "navigate" | "cors"))
        .then_some(Verdict::Redirect("invalid Sec-Fetch-Mode"))
}

/// Does the browser send the `Sec-Fetch-*` headers (Chrome >= 80, Firefox
/// >= 90, Safari >= 16.4)?
fn is_browser_supported(user_agent: &str) -> bool {
    static CHROME: Lazy<Regex> = Lazy::new(|| Regex::new(r"chrome/(\d+)").expect("valid regex"));
    static FIREFOX: Lazy<Regex> = Lazy::new(|| Regex::new(r"firefox/(\d+)").expect("valid regex"));
    static SAFARI: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"version/(\d+)\.(\d+)").expect("valid regex"));
    let agent = user_agent.to_lowercase();
    let number = |captures: &regex::Captures, group| {
        captures
            .get(group)
            .and_then(|value| value.as_str().parse::<u32>().ok())
            .unwrap_or(0)
    };
    if let Some(captures) = CHROME.captures(&agent) {
        return number(&captures, 1) >= 80;
    }
    if let Some(captures) = FIREFOX.captures(&agent) {
        return number(&captures, 1) >= 90;
    }
    if let Some(captures) = SAFARI.captures(&agent) {
        let (major, minor) = (number(&captures, 1), number(&captures, 2));
        return major > 16 || (major == 16 && minor >= 4);
    }
    false
}

/// A header as text (empty when it is missing).
fn header_value(headers: &HeaderMap, name: impl header::AsHeaderName) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

/// Is the address one of the SearXNG organization?
pub fn is_searxng_org(address: IpAddr) -> bool {
    SEARXNG_ORG
        .iter()
        .filter_map(|net| sxn_core::http::IpNet::parse(net))
        .any(|net| net.contains(address))
}

/// Is the address link-local (upstream does not limit those)?
pub fn is_link_local(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => address.is_link_local(),
        IpAddr::V6(address) => address.segments()[0] & 0xffc0 == 0xfe80,
    }
}

/// The CSS token of the current window (upstream `get_token`).  It is
/// derived from the secret, so the instances that share a secret share the
/// token without asking valkey.
pub fn link_token(secret: &str) -> String {
    token_of(secret, unix_time() / TOKEN_LIVE_TIME)
}

/// Is the token the one of this or of the last window?  (a page rendered
/// just before the token changed still works)
pub fn token_is_valid(secret: &str, token: &str) -> bool {
    let window = unix_time() / TOKEN_LIVE_TIME;
    token == token_of(secret, window) || token == token_of(secret, window.saturating_sub(1))
}

fn token_of(secret: &str, window: u64) -> String {
    let mut token = hex(&crate::routes::hmac_sha256(
        secret.as_bytes(),
        format!("link_token:{window}").as_bytes(),
    ));
    token.truncate(16);
    token
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// upstream `secret_hash`: the HMAC-SHA256 of the secret with the name as
/// key (the keys in valkey do not show addresses).
fn secret_hash(secret: &str, name: &str) -> String {
    hex(&crate::routes::hmac_sha256(
        name.as_bytes(),
        secret.as_bytes(),
    ))
}

/// The upstream sliding window (`valkeylib.INCR_SLIDING_WINDOW`).
const INCR_SLIDING_WINDOW: &str = r"
local expire = tonumber(ARGV[1])
local name = KEYS[1]
local current_time = redis.call('TIME')

redis.call('ZREMRANGEBYSCORE', name, 0, current_time[1] - expire)
redis.call('ZADD', name, current_time[1], current_time[1] .. current_time[2])
local result = redis.call('ZCOUNT', name, 0, current_time[1] + 1)
redis.call('EXPIRE', name, expire)
return result
";

/// Where the counters live.
enum Store {
    Memory {
        /// name -> (window, the hits inside the window)
        windows: DashMap<String, (Duration, VecDeque<Instant>)>,
        /// key -> expiry
        flags: DashMap<String, Instant>,
    },
    Valkey {
        client: redis::Client,
        /// A `MultiplexedConnection` never reconnects: a failed command
        /// drops it, the next one connects again.
        connection: Mutex<Option<redis::aio::MultiplexedConnection>>,
    },
}

/// The state of the bot detection.
pub struct Botdetection {
    store: Store,
    secret: String,
    /// The `link_token` method (on for a public instance).
    pub link_token: bool,
}

impl Botdetection {
    /// The bot detection; with a valkey URL the counters live in valkey.
    pub fn new(secret: &str, link_token: bool, valkey: Option<&str>) -> Self {
        let store = valkey
            .filter(|url| !url.is_empty())
            .and_then(|url| {
                // the redis client knows the redis:// schemes
                let url = match url.strip_prefix("valkey") {
                    Some(rest) => format!("redis{rest}"),
                    None => url.to_string(),
                };
                match redis::Client::open(url) {
                    Ok(client) => Some(Store::Valkey {
                        client,
                        connection: Mutex::new(None),
                    }),
                    Err(error) => {
                        tracing::error!(
                            "valkey.url is invalid ({error}), the limiter counts in memory"
                        );
                        None
                    }
                }
            })
            .unwrap_or_else(|| Store::Memory {
                windows: DashMap::new(),
                flags: DashMap::new(),
            });
        Self {
            store,
            secret: secret.to_string(),
            link_token,
        }
    }

    /// The name of the backend ("memory" or "valkey").
    pub fn backend(&self) -> &'static str {
        match self.store {
            Store::Memory { .. } => "memory",
            Store::Valkey { .. } => "valkey",
        }
    }

    /// The connection to valkey (made on first use, again after a failure).
    async fn connection(&self) -> Option<redis::aio::MultiplexedConnection> {
        let Store::Valkey { client, connection } = &self.store else {
            return None;
        };
        let mut cached = connection.lock().await;
        if let Some(connection) = cached.as_ref() {
            return Some(connection.clone());
        }
        // a valkey that does not answer must not hold up the requests
        let connect = tokio::time::timeout(
            Duration::from_secs(2),
            client.get_multiplexed_async_connection(),
        );
        match connect.await {
            Ok(Ok(connection)) => Some(cached.insert(connection).clone()),
            Ok(Err(error)) => {
                tracing::warn!("valkey: {error}, the request is not limited");
                None
            }
            Err(_) => {
                tracing::warn!("valkey: connection timed out, the request is not limited");
                None
            }
        }
    }

    /// A command failed: the next one connects again (valkey-py's pool
    /// reconnects on demand, a `MultiplexedConnection` does not).
    async fn failed(&self, error: &redis::RedisError) {
        tracing::warn!("valkey: {error}");
        if let Store::Valkey { connection, .. } = &self.store {
            *connection.lock().await = None;
        }
    }

    /// Count a hit in the sliding window `name` and return the hits inside
    /// the window (upstream `incr_sliding_window`).  A request is never
    /// refused because valkey fails.
    pub async fn incr_sliding_window(&self, name: &str, window: u64, max: u64) -> u64 {
        match &self.store {
            Store::Memory { windows, .. } => {
                let now = Instant::now();
                let window = Duration::from_secs(window);
                let mut entry = windows
                    .entry(name.to_string())
                    .or_insert_with(|| (window, VecDeque::new()));
                let hits = &mut entry.1;
                while hits
                    .front()
                    .is_some_and(|hit| now.duration_since(*hit) >= window)
                {
                    hits.pop_front();
                }
                hits.push_back(now);
                // shortcut: only max + 1 hits are kept, that decides "> max"
                // exactly; a key counted with a larger max later is lenient
                while hits.len() as u64 > max.saturating_add(1) {
                    hits.pop_front();
                }
                hits.len() as u64
            }
            Store::Valkey { .. } => {
                static SCRIPT: Lazy<redis::Script> =
                    Lazy::new(|| redis::Script::new(INCR_SLIDING_WINDOW));
                let Some(mut connection) = self.connection().await else {
                    return 0;
                };
                let key = format!("SearXNG_counter_{}", secret_hash(&self.secret, name));
                let result: redis::RedisResult<u64> = SCRIPT
                    .key(key)
                    .arg(window)
                    .invoke_async(&mut connection)
                    .await;
                match result {
                    Ok(hits) => hits,
                    Err(error) => {
                        // the request is not limited
                        self.failed(&error).await;
                        0
                    }
                }
            }
        }
    }

    /// Forget a counter (upstream `drop_counter`).
    async fn drop_counter(&self, name: &str) {
        match &self.store {
            Store::Memory { windows, .. } => {
                windows.remove(name);
            }
            Store::Valkey { .. } => {
                if let Some(mut connection) = self.connection().await {
                    let key = format!("SearXNG_counter_{}", secret_hash(&self.secret, name));
                    let result: redis::RedisResult<()> = redis::cmd("DEL")
                        .arg(key)
                        .query_async(&mut connection)
                        .await;
                    if let Err(error) = result {
                        self.failed(&error).await;
                    }
                }
            }
        }
    }

    /// Is the flag set?  (`None`: valkey failed)
    async fn has_flag(&self, key: &str) -> Option<bool> {
        match &self.store {
            Store::Memory { flags, .. } => Some(
                flags
                    .get(key)
                    .is_some_and(|expiry| *expiry > Instant::now()),
            ),
            Store::Valkey { .. } => {
                let mut connection = self.connection().await?;
                let result: redis::RedisResult<bool> = redis::cmd("EXISTS")
                    .arg(key)
                    .query_async(&mut connection)
                    .await;
                if let Err(error) = &result {
                    self.failed(error).await;
                }
                result.ok()
            }
        }
    }

    /// Set a flag for `seconds`.
    async fn set_flag(&self, key: &str, seconds: u64) {
        match &self.store {
            Store::Memory { flags, .. } => {
                flags.insert(
                    key.to_string(),
                    Instant::now() + Duration::from_secs(seconds),
                );
            }
            Store::Valkey { .. } => {
                if let Some(mut connection) = self.connection().await {
                    let result: redis::RedisResult<()> = redis::cmd("SET")
                        .arg(key)
                        .arg(1)
                        .arg("EX")
                        .arg(seconds)
                        .query_async(&mut connection)
                        .await;
                    if let Err(error) = result {
                        self.failed(&error).await;
                    }
                }
            }
        }
    }

    /// Forget the windows and flags that ran out (memory only).
    pub fn cleanup(&self) {
        if let Store::Memory { windows, flags } = &self.store {
            let now = Instant::now();
            windows.retain(|_, (window, hits)| {
                hits.back()
                    .is_some_and(|hit| now.duration_since(*hit) < *window)
            });
            flags.retain(|_, expiry| *expiry > now);
        }
    }

    /// The key of the ping of a client: its network, its languages and its
    /// user agent (upstream `get_ping_key`, "a browser session").
    fn ping_key(&self, network: &str, headers: &HeaderMap) -> String {
        let session = format!(
            "{network}{}{}",
            header_value(headers, header::ACCEPT_LANGUAGE),
            header_value(headers, header::USER_AGENT)
        );
        format!(
            "SearXNG_limiter.ping[{}]",
            secret_hash(&self.secret, &session)
        )
    }

    /// The browser loaded the CSS of the page (`/client<token>.css`,
    /// upstream `ping`).
    pub async fn ping(&self, network: &str, headers: &HeaderMap, token: &str) {
        if token_is_valid(&self.secret, token) {
            let key = self.ping_key(network, headers);
            self.set_flag(&key, PING_LIVE_TIME).await;
        }
    }

    /// Has this client not loaded the CSS of a page lately?  A ping that is
    /// found lives on (upstream `is_suspicious` with `renew`).
    pub async fn is_suspicious(&self, network: &str, headers: &HeaderMap) -> bool {
        let key = self.ping_key(network, headers);
        match self.has_flag(&key).await {
            Some(true) => {
                self.set_flag(&key, PING_LIVE_TIME).await;
                false
            }
            Some(false) => true,
            // valkey failed: not suspicious, nothing is refused
            None => false,
        }
    }

    /// upstream `ip_limit`: the windows of an address.
    pub async fn ip_limit(&self, network: &str, api: bool, headers: &HeaderMap) -> Option<Verdict> {
        if api {
            let name = format!("ip_limit.API_WINDOW:{network}");
            if self.incr_sliding_window(&name, API_WINDOW, API_MAX).await > API_MAX {
                return Some(Verdict::TooMany("too many request in API_WINDOW"));
            }
        }
        let burst = format!("ip_limit.BURST_WINDOW{network}");
        let long = format!("ip_limit.LONG_WINDOW{network}");
        if self.link_token {
            let suspicious_ip = format!("ip_limit.SUSPICIOUS_IP_WINDOW{network}");
            if !self.is_suspicious(network, headers).await {
                // the address is no longer suspicious
                self.drop_counter(&suspicious_ip).await;
                return None;
            }
            let count = self
                .incr_sliding_window(&suspicious_ip, SUSPICIOUS_IP_WINDOW, SUSPICIOUS_IP_MAX)
                .await;
            if count > SUSPICIOUS_IP_MAX {
                return Some(Verdict::Redirect(
                    "too many request in SUSPICIOUS_IP_WINDOW",
                ));
            }
            let count = self
                .incr_sliding_window(&burst, BURST_WINDOW, BURST_MAX_SUSPICIOUS)
                .await;
            if count > BURST_MAX_SUSPICIOUS {
                return Some(Verdict::TooMany(
                    "too many request in BURST_WINDOW (BURST_MAX_SUSPICIOUS)",
                ));
            }
            let count = self
                .incr_sliding_window(&long, LONG_WINDOW, LONG_MAX_SUSPICIOUS)
                .await;
            if count > LONG_MAX_SUSPICIOUS {
                return Some(Verdict::TooMany(
                    "too many request in LONG_WINDOW (LONG_MAX_SUSPICIOUS)",
                ));
            }
            return None;
        }
        if self
            .incr_sliding_window(&burst, BURST_WINDOW, BURST_MAX)
            .await
            > BURST_MAX
        {
            return Some(Verdict::TooMany(
                "too many request in BURST_WINDOW (BURST_MAX)",
            ));
        }
        if self.incr_sliding_window(&long, LONG_WINDOW, LONG_MAX).await > LONG_MAX {
            return Some(Verdict::TooMany(
                "too many request in LONG_WINDOW (LONG_MAX)",
            ));
        }
        None
    }

    /// upstream `limiter.filter_request` after the address lists: the user
    /// agent of every request; the headers and the windows of `/search`.
    /// `probes`: the header probes run (`server.bot_filter`).
    pub async fn filter_request(
        &self,
        network: &str,
        path: &str,
        query: &str,
        headers: &HeaderMap,
        probes: bool,
    ) -> Option<Verdict> {
        if probes {
            if let Some(verdict) = http_user_agent(headers) {
                return Some(verdict);
            }
        }
        if path != "/search" {
            return None;
        }
        if probes {
            // https only behind a proxy that says so
            let secure = header_value(headers, "x-forwarded-proto")
                .split(',')
                .next()
                .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
            let verdict = http_accept(headers)
                .or_else(|| http_accept_encoding(headers))
                .or_else(|| http_accept_language(headers))
                .or_else(|| http_sec_fetch(headers, secure));
            if verdict.is_some() {
                return verdict;
            }
        }
        // upstream reads the format of the URL (`request.args`)
        let api = url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == "format")
            .is_some_and(|(_, format)| format != "html");
        self.ip_limit(network, api, headers).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// A valkey that answers 1 to every script and drops its first
    /// connection after the first script (a restart of valkey).
    async fn restarting_valkey() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut first = true;
            while let Ok((socket, _)) = listener.accept().await {
                let restart = std::mem::take(&mut first);
                tokio::spawn(async move {
                    let (reader, mut writer) = socket.into_split();
                    let mut reader = BufReader::new(reader);
                    let mut line = String::new();
                    // a command: `*<n>`, then n times `$<length>` and the argument
                    while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let count: usize = line.trim().trim_start_matches('*').parse().unwrap_or(0);
                        let mut command = String::new();
                        for index in 0..count * 2 {
                            line.clear();
                            let _ = reader.read_line(&mut line).await;
                            if index == 1 {
                                command = line.trim().to_uppercase();
                            }
                        }
                        let script = command == "EVALSHA";
                        let reply: &[u8] = if script { b":1\r\n" } else { b"+OK\r\n" };
                        if writer.write_all(reply).await.is_err() || (script && restart) {
                            return;
                        }
                        line.clear();
                    }
                });
            }
        });
        format!("redis://{address}")
    }

    #[tokio::test]
    async fn valkey_is_connected_again_after_a_restart() {
        let bots = Botdetection::new("secret", false, Some(&restarting_valkey().await));
        assert_eq!(bots.backend(), "valkey");
        let count = || bots.incr_sliding_window("rate_limit:x", 60, 10);
        let counts = tokio::time::timeout(Duration::from_secs(10), async {
            // the second request may pass unlimited, the third is counted
            // again (before: never again until a restart of miyami)
            (count().await, count().await, count().await)
        })
        .await
        .expect("valkey answers");
        assert_eq!((counts.0, counts.2), (1, 1), "{counts:?}");
    }
}
