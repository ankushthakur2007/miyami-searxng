//! The limiter (upstream `searx/limiter.py`): the address lists, the bot
//! detection of [`crate::botdetection`] and miyami's rate limit per minute
//! with the api keys.
//!
//! The counters live in the process; with `valkey.url` they live in valkey
//! and several instances share them.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sxn_core::http::IpNet;
use sxn_core::settings::{ServerSettings, Settings};

use crate::botdetection::{self, Botdetection, Verdict};
use crate::state::SharedState;

/// The paths that are never limited (the health check of the container and
/// the files every page loads).
const EXEMPT_PATHS: &[&str] = &[
    "/healthz",
    "/favicon.ico",
    "/robots.txt",
    "/manifest.json",
    "/manifest.webmanifest",
    "/opensearch.xml",
];

/// The paths a results page loads many times (a favicon per result, the
/// proxied images, a request per keystroke): they pass the bot detection
/// but do not spend the per-minute budget (upstream limits `/search` only).
const UNCOUNTED_PATHS: &[&str] = &["/favicon_proxy", "/image_proxy", "/image", "/autocompleter"];

/// The address lists of the limiter (upstream `botdetection.trusted_proxies`
/// and `botdetection.ip_lists`).
#[derive(Clone, Default)]
pub struct IpLists {
    pub trusted_proxies: Vec<IpNet>,
    pub pass_ip: Vec<IpNet>,
    pub block_ip: Vec<IpNet>,
}

impl IpLists {
    /// Build the lists of the settings (`ServerSettings::validate` refuses
    /// an invalid entry when the settings are loaded).
    pub fn from_settings(server: &ServerSettings) -> Self {
        let parse = |list: &[String]| list.iter().filter_map(|net| IpNet::parse(net)).collect();
        Self {
            trusted_proxies: parse(&server.trusted_proxies),
            pass_ip: parse(&server.pass_ip),
            block_ip: parse(&server.block_ip),
        }
    }
}

/// Is the address in one of the networks?
fn listed(networks: &[IpNet], address: IpAddr) -> bool {
    networks.iter().any(|network| network.contains(address))
}

/// The default: 60 requests per minute and address.
pub const DEFAULT_RATE_LIMIT: u32 = 60;

/// The window of the rate limiter in seconds.
const WINDOW: u64 = 60;

/// User agents that are never served.
///
/// Only the clear crawlers are blocked: `curl` and `wget` are used by humans
/// (and by the health check of the container) and must keep working.
const BLOCKED_AGENTS: &[&str] = &[
    "scrapy",
    "headlesschrome",
    "phantomjs",
    "bot",
    "crawler",
    "spider",
    "slurp",
];

/// The api keys of the instance (the key -> its quota).
pub type ApiKeys = HashMap<String, u32>;

/// The limiter: N requests per address and minute, and the bot detection.
pub struct RateLimiter {
    limit: u32,
    /// The bot detection and the store of the counters.
    pub bots: Botdetection,
}

impl RateLimiter {
    /// A limiter with a limit per minute and address, counting in memory.
    pub fn new(limit: u32) -> Self {
        Self {
            limit,
            bots: Botdetection::new("", false, None),
        }
    }

    /// The limiter of the settings: `server.rate_limit`, the `link_token`
    /// for a public instance (upstream), the counters in `valkey.url`.
    pub fn from_settings(settings: &Settings) -> Self {
        let valkey = settings.valkey.as_deref().or(settings.redis.as_deref());
        Self {
            limit: settings.server.rate_limit,
            bots: Botdetection::new(
                &settings.server.secret_key,
                settings.server.public_instance,
                valkey,
            ),
        }
    }

    /// The limit per minute and address.
    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// Register a request; `None` means it is allowed, the rest is the number
    /// of seconds until the address may try again.
    pub async fn check(&self, address: &str) -> Option<u64> {
        self.check_with(address, self.limit).await
    }

    /// Register a request with a limit of its own (the quota of an api key).
    /// Like upstream's windows a refused request counts too.
    pub async fn check_with(&self, address: &str, limit: u32) -> Option<u64> {
        if limit == 0 {
            return None;
        }
        let name = format!("rate_limit:{address}");
        let count = self
            .bots
            .incr_sliding_window(&name, WINDOW, u64::from(limit))
            .await;
        (count > u64::from(limit)).then_some(WINDOW)
    }

    /// Forget the addresses that are idle (the in-memory counters).
    pub fn cleanup(&self) {
        self.bots.cleanup();
    }
}

/// The address of the client (upstream `botdetection.trusted_proxies`).
///
/// The proxy headers are only believed when the connection comes from a
/// trusted proxy: then the right-most `X-Forwarded-For` address that is not
/// itself a trusted proxy is the client (the left part can be forged by the
/// client), else `X-Real-IP`.  A header with an invalid address is ignored.
pub fn client_address(request: &Request, trusted_proxies: &[IpNet]) -> Option<IpAddr> {
    let ConnectInfo(peer) = request.extensions().get::<ConnectInfo<SocketAddr>>()?;
    let peer = peer.ip().to_canonical();
    if !listed(trusted_proxies, peer) {
        return Some(peer);
    }

    // one invalid address and the whole header is ignored (upstream)
    let forwarded: Vec<IpAddr> = request
        .headers()
        .get_all("x-forwarded-for")
        .iter()
        .flat_map(|value| value.to_str().unwrap_or("invalid").split(','))
        .map(|address| address.trim().parse::<IpAddr>().ok())
        .collect::<Option<Vec<IpAddr>>>()
        .unwrap_or_default();
    if let Some(first) = forwarded.first() {
        let client = forwarded
            .iter()
            .rev()
            .map(|address| address.to_canonical())
            .find(|address| !listed(trusted_proxies, *address))
            .unwrap_or(first.to_canonical());
        return Some(client);
    }

    let real_ip = request
        .headers()
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<IpAddr>().ok());
    Some(real_ip.map_or(peer, |address| address.to_canonical()))
}

/// The key of an address in the limiter: an IPv6 client gets a /48 (upstream
/// `ipv6_prefix`), it can pick any address of its network.
fn limit_key(address: IpAddr) -> String {
    match address {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => {
            let network = Ipv6Addr::from(u128::from(address) & !(u128::MAX >> 48));
            format!("{network}/48")
        }
    }
}

/// Is the path one that is never limited?
fn is_exempt(path: &str) -> bool {
    path.starts_with("/static/") || path.starts_with("/logo/") || EXEMPT_PATHS.contains(&path)
}

/// The token of `/client<token>.css` (upstream `client_token`).
fn link_token_of(path: &str) -> Option<&str> {
    path.strip_prefix("/client")?.strip_suffix(".css")
}

/// Is the user agent a bot we do not answer?
pub fn is_blocked_agent(request: &Request) -> bool {
    let Some(agent) = request.headers().get(header::USER_AGENT) else {
        // no user agent: not a crawler, but it is rate limited
        return false;
    };
    let Ok(agent) = agent.to_str() else {
        return true;
    };
    let agent = agent.to_lowercase();
    BLOCKED_AGENTS.iter().any(|blocked| agent.contains(blocked))
}

/// The api key of a request (the header or the parameter).
pub fn api_key_of(request: &Request) -> Option<String> {
    if let Some(value) = request.headers().get("x-api-key") {
        if let Ok(value) = value.to_str() {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    let query = request.uri().query()?;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key == "api_key" || key == "apikey" {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// The answer of the limiter: an HTML page (in the language of the
/// interface) for a browser, JSON otherwise.
fn too_many_requests(state: &SharedState, request: &Request, retry: u64) -> Response {
    let html = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"));
    let page = html.then(|| {
        let fields = serde_json::json!({ "retry": retry });
        crate::routes::render_bare(state, request, "limited.html", fields)
    });
    let mut response = if let Some(Ok(page)) = page {
        (
            StatusCode::TOO_MANY_REQUESTS,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            page,
        )
            .into_response()
    } else {
        (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::CONTENT_TYPE, "application/json")],
            format!("{{\"error\":\"too many requests, try again in {retry}s\"}}"),
        )
            .into_response()
    };
    if let Ok(value) = HeaderValue::from_str(&retry.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

/// The middleware (upstream `limiter.filter_request`).
///
/// The order is upstream's: the pass list wins over everything, then the
/// block list, the bot detection and the windows; miyami's crawler filter
/// (`server.bot_filter`), its rate limit and its api keys come with them.
/// `/search-api` is miyami's API: it has the rate limit and the api keys,
/// not the probes of a browser.
pub async fn limit(
    state: SharedState,
    lists: Arc<IpLists>,
    request: Request,
    next: Next,
) -> Response {
    let limiter = state.limiter.as_ref();
    let bot_filter = state.settings.server.bot_filter;
    let api_keys = &state.api_keys;
    let path = request.uri().path().to_string();
    let address = client_address(&request, &lists.trusted_proxies);
    if let Some(token) = link_token_of(&path) {
        if let (Some(limiter), Some(address)) = (limiter, address) {
            let network = limit_key(address);
            limiter.bots.ping(&network, request.headers(), token).await;
        }
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/css"),
                (header::CACHE_CONTROL, "no-store, max-age=0"),
            ],
            "",
        )
            .into_response();
    }
    if is_exempt(&path) {
        return next.run(request).await;
    }
    if let Some(address) = address {
        if listed(&lists.pass_ip, address) || botdetection::is_searxng_org(address) {
            return next.run(request).await;
        }
        if listed(&lists.block_ip, address) {
            tracing::debug!("{address} is on the block list");
            return (
                StatusCode::FORBIDDEN,
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                "this address is blocked\n",
            )
                .into_response();
        }
    }

    if bot_filter && is_blocked_agent(&request) {
        return (
            StatusCode::FORBIDDEN,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "this instance does not answer automated requests\n",
        )
            .into_response();
    }

    let Some(limiter) = limiter else {
        return next.run(request).await;
    };
    // upstream does not limit link-local clients
    if address.is_some_and(botdetection::is_link_local) {
        return next.run(request).await;
    }

    // an api key has its own quota; an unknown key is refused
    let mut limit = limiter.limit();
    let network = address.map_or_else(|| "unknown".to_string(), limit_key);
    let mut identity = network.clone();
    let mut with_key = false;
    if !api_keys.is_empty() {
        if let Some(key) = api_key_of(&request) {
            match api_keys.get(&key) {
                Some(quota) => {
                    limit = *quota;
                    identity = format!("key:{key}");
                    with_key = true;
                }
                None => {
                    return (
                        StatusCode::FORBIDDEN,
                        [(header::CONTENT_TYPE, "application/json")],
                        "{\"error\":\"unknown api key\"}",
                    )
                        .into_response();
                }
            }
        }
    }

    // the bot detection, for the anonymous clients of the web interface
    if !with_key && path != "/search-api" {
        let query = request.uri().query().unwrap_or_default();
        let verdict = limiter
            .bots
            .filter_request(&network, &path, query, request.headers(), bot_filter)
            .await;
        match verdict {
            Some(Verdict::TooMany(reason)) => {
                tracing::debug!("BLOCK {network}: {reason}");
                return too_many_requests(&state, &request, botdetection::BURST_WINDOW);
            }
            Some(Verdict::Redirect(reason)) => {
                tracing::debug!("REDIRECT {network}: {reason}");
                return (
                    StatusCode::FOUND,
                    [
                        (header::LOCATION, "/"),
                        (header::CACHE_CONTROL, "no-store, max-age=0"),
                    ],
                )
                    .into_response();
            }
            None => {}
        }
    }

    if UNCOUNTED_PATHS.contains(&path.as_str()) {
        return next.run(request).await;
    }
    match limiter.check_with(&identity, limit).await {
        Some(retry) => too_many_requests(&state, &request, retry),
        None => {
            let mut response = next.run(request).await;
            if let Ok(value) = HeaderValue::from_str(&limit.to_string()) {
                response.headers_mut().insert("x-ratelimit-limit", value);
            }
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn allows_until_the_limit_is_reached() {
        let limiter = RateLimiter::new(3);
        assert!(limiter.check("1.2.3.4").await.is_none());
        assert!(limiter.check("1.2.3.4").await.is_none());
        assert!(limiter.check("1.2.3.4").await.is_none());
        let retry = limiter
            .check("1.2.3.4")
            .await
            .expect("the limit must be reached");
        assert!(retry >= 1);
        // another address has its own budget
        assert!(limiter.check("5.6.7.8").await.is_none());
    }

    #[tokio::test]
    async fn a_limit_of_zero_disables_the_limiter() {
        let limiter = RateLimiter::new(0);
        assert!(limiter.check("1.2.3.4").await.is_none());
        assert!(limiter.check("1.2.3.4").await.is_none());
    }

    #[tokio::test]
    async fn the_counters_live_in_memory_without_valkey() {
        let settings = Settings::from_yaml("use_default_settings: false\n").unwrap();
        let limiter = RateLimiter::from_settings(&settings);
        assert_eq!(limiter.bots.backend(), "memory");
        assert!(!limiter.bots.link_token);
        // the windows are pruned
        limiter.check("1.2.3.4").await;
        limiter.cleanup();
        assert_eq!(
            limiter
                .bots
                .incr_sliding_window("rate_limit:1.2.3.4", WINDOW, 60)
                .await,
            2
        );
    }

    /// A request from `peer` with the given headers.
    fn request_from(peer: &str, headers: &[(&str, &str)]) -> Request {
        let mut builder = axum::http::Request::builder().uri("/search");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let peer: IpAddr = peer.parse().unwrap();
        builder
            .extension(ConnectInfo(SocketAddr::new(peer, 4321)))
            .body(axum::body::Body::empty())
            .unwrap()
    }

    fn address(peer: &str, headers: &[(&str, &str)]) -> String {
        let trusted = IpLists::from_settings(&ServerSettings::default()).trusted_proxies;
        client_address(&request_from(peer, headers), &trusted)
            .map(|address| address.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn the_proxy_headers_of_an_untrusted_peer_are_ignored() {
        assert_eq!(
            address("203.0.113.9", &[("x-forwarded-for", "1.2.3.4")]),
            "203.0.113.9"
        );
        assert_eq!(
            address("203.0.113.9", &[("x-real-ip", "1.2.3.4")]),
            "203.0.113.9"
        );
        // an IPv4-mapped peer is the IPv4 address
        assert_eq!(address("::ffff:203.0.113.9", &[]), "203.0.113.9");
    }

    #[test]
    fn a_trusted_proxy_gives_the_right_most_untrusted_address() {
        // the client forged the first entry, the proxy appended the real one
        assert_eq!(
            address("127.0.0.1", &[("x-forwarded-for", "6.6.6.6, 1.2.3.4")]),
            "1.2.3.4"
        );
        // a chain of trusted proxies is skipped
        assert_eq!(
            address("::1", &[("x-forwarded-for", "1.2.3.4, 127.0.0.2")]),
            "1.2.3.4"
        );
        // only trusted proxies: the first one
        assert_eq!(
            address("127.0.0.1", &[("x-forwarded-for", "127.0.0.3, 127.0.0.2")]),
            "127.0.0.3"
        );
        assert_eq!(address("127.0.0.1", &[("x-real-ip", "1.2.3.4")]), "1.2.3.4");
        // an invalid header is ignored
        assert_eq!(
            address(
                "127.0.0.1",
                &[
                    ("x-forwarded-for", "1.2.3.4, nonsense"),
                    ("x-real-ip", "5.6.7.8")
                ]
            ),
            "5.6.7.8"
        );
        assert_eq!(address("127.0.0.1", &[]), "127.0.0.1");
    }

    #[test]
    fn an_ipv6_client_is_limited_by_its_network() {
        assert_eq!(
            limit_key("2001:4860:1234:5678::1".parse().unwrap()),
            "2001:4860:1234::/48"
        );
        assert_eq!(limit_key("1.2.3.4".parse().unwrap()), "1.2.3.4");
    }

    #[test]
    fn the_assets_are_exempt() {
        assert!(is_exempt("/healthz"));
        assert!(is_exempt("/static/style.css"));
        assert!(is_exempt("/robots.txt"));
        assert!(!is_exempt("/search"));
        assert!(!is_exempt("/staticx"));
        assert_eq!(link_token_of("/client1234abcd.css"), Some("1234abcd"));
        assert_eq!(link_token_of("/clients"), None);
    }
}
