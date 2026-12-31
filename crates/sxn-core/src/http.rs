//! Shared HTTP client used by all engines.
//!
//! A port of upstream's `searx/network`: an engine sends its requests through
//! a *network* (the `outgoing` settings, overridden by the engine or named in
//! `outgoing.networks`): its proxies and source addresses are taken in turn,
//! failed requests are retried, TLS is checked (`verify`), and only HTTPS is
//! allowed unless `enable_http`.  Engines with equal network settings share
//! one network (and its connections).  Everything else (timeouts, the body
//! cap, the response cache) is handled here so that every engine behaves the
//! same way.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use rand::seq::SliceRandom;
use reqwest::header::{CONTENT_TYPE, SERVER};
use reqwest::Method;
use tokio::sync::{OnceCell, Semaphore};

use crate::cache::TtlCache;
use crate::engine::{EngineError, EngineResult};
use crate::settings::{NetworkSettings, OutgoingSettings, RetryOnHttpError, Settings, Verify};

/// Bodies bigger than this are not cached (they would fill the memory box).
const MAX_CACHED_BODY: usize = 100 * 1024;

/// The largest engine response that is read (a bigger one is an error).
const MAX_BODY: usize = 10 * 1024 * 1024;

/// The largest error page that is searched for a block (Cloudflare, ...).
const MAX_ERROR_BODY: usize = 256 * 1024;

/// How many redirects a user supplied URL follows.
const MAX_REDIRECTS: usize = 5;

/// The clients a network keeps (one per source address and proxy choice); a
/// network of more source addresses builds them again when needed.
const MAX_CLIENTS: usize = 1024;

/// A small pool of realistic browser user agents.
pub const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:133.0) Gecko/20100101 Firefox/133.0",
    "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15",
];

/// The body of a request.
#[derive(Debug, Clone)]
enum Payload {
    Empty,
    Form(Vec<(String, String)>),
    Json(serde_json::Value),
    /// A body as it is (the generic engines' `request_body`).
    Raw(String),
}

/// The HTTP client of the engines.
///
/// The requests go through a [`Network`]: the default one, or the one of an
/// engine ([`HttpClient::for_engine`]).  A separate client fetches the URLs
/// that users supply (`/image_proxy`, `/preview`, `/feed`): it only connects
/// to public addresses.
#[derive(Clone)]
pub struct HttpClient {
    /// The network of the requests.
    network: Arc<Network>,
    /// The networks of the engines (by engine name).
    engines: Arc<HashMap<String, Arc<Network>>>,
    public: reqwest::Client,
    outgoing: Arc<OutgoingSettings>,
    /// See [`Settings::searxng_useragent`].
    useragent: Arc<str>,
    /// Cache of the response bodies (shared by all networks).
    cache: Arc<TtlCache<String>>,
    /// Number of requests that were answered from the cache.
    cache_hits: Arc<std::sync::atomic::AtomicU64>,
    /// The headers of every request of this client ([`HttpClient::with_header`]).
    headers: Arc<Vec<(String, String)>>,
    /// Answers the requests instead of the network ([`HttpClient::mocked`]).
    mock: Option<Arc<MockAnswer>>,
}

/// A request that a mocked client ([`HttpClient::mocked`]) got.
#[derive(Debug, Clone, PartialEq)]
pub struct MockRequest {
    pub method: String,
    pub url: String,
    /// The headers of the request and of the client.
    pub headers: Vec<(String, String)>,
    /// The form (URL-encoded), JSON or raw body; empty for a GET.
    pub body: String,
}

impl MockRequest {
    /// The value of a header (the name in any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        headers
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The status and body a mocked client answers to a request.
type MockAnswer = dyn Fn(&MockRequest) -> (u16, String) + Send + Sync;

impl HttpClient {
    /// Build a client from the `outgoing` settings section: every request
    /// goes through the default network.
    pub fn new(outgoing: &OutgoingSettings) -> anyhow::Result<Self> {
        let network = Arc::new(Network::new(&outgoing.default_network(), outgoing)?);

        // no cookie jar: the pages users ask for must not see the cookies of
        // the engines; the proxy of a round is the first one of each pattern
        let first: Vec<(&str, &str)> = network
            .proxies
            .iter()
            .map(|(pattern, urls)| (pattern.as_str(), urls[0].as_str()))
            .collect();
        let proxy_hosts = network
            .proxies
            .iter()
            .flat_map(|(_, urls)| urls)
            .filter_map(|url| reqwest::Url::parse(url).ok())
            .filter_map(|url| url.host_str().map(str::to_string))
            .collect();
        let mut builder_public = reqwest::Client::builder()
            .user_agent(random_user_agent())
            .timeout(network.timeout)
            .connect_timeout(network.connect_timeout)
            .tcp_nodelay(true)
            .danger_accept_invalid_certs(!network.verify)
            .dns_resolver(Arc::new(PublicResolver { proxy_hosts }))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if !is_public_target(attempt.url()) {
                    attempt.error("redirect to an address that is not public")
                } else {
                    attempt.follow()
                }
            }));
        for certificate in &network.certificates {
            builder_public = builder_public.add_root_certificate(certificate.clone());
        }
        // shortcut: behind a proxy the proxy resolves the target name and the
        // resolver never sees it; the caller's pre-check (is_public_url) is
        // the only DNS check then
        for proxy in reqwest_proxies(&first, true)? {
            builder_public = builder_public.proxy(proxy);
        }
        let public = builder_public.build()?;

        let cache = Arc::new(TtlCache::new(
            Duration::from_secs_f64(outgoing.cache_ttl.max(0.0)),
            outgoing.cache_entries.max(16),
        ));
        tracing::debug!(
            "the response cache keeps {} entries of at most {} bytes",
            outgoing.cache_entries,
            MAX_CACHED_BODY
        );
        if outgoing.cache_ttl <= 0.0 {
            // a TTL of 0 disables the cache
            tracing::debug!("the response cache is disabled");
        }

        Ok(Self {
            network,
            engines: Arc::new(HashMap::new()),
            public,
            outgoing: Arc::new(outgoing.clone()),
            useragent: Settings::default().searxng_useragent().into(),
            cache,
            cache_hits: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            headers: Arc::new(Vec::new()),
            mock: None,
        })
    }

    /// A client that sends nothing: `answer` gets every request and gives
    /// the status and the body of its answer (the offline engine tests).
    pub fn mocked(answer: impl Fn(&MockRequest) -> (u16, String) + Send + Sync + 'static) -> Self {
        let mut client = Self::new(&OutgoingSettings::default()).expect("the default network");
        client.mock = Some(Arc::new(answer));
        client
    }

    /// Build a client from the settings: the default network and the
    /// networks of the engines (one per distinct network settings).  A broken
    /// network (proxy, source address, CA file) is an error.
    pub fn from_settings(settings: &Settings) -> anyhow::Result<Self> {
        let mut client = Self::new(&settings.outgoing)?;
        let mut built: HashMap<NetworkSettings, Arc<Network>> = HashMap::new();
        built.insert(settings.outgoing.default_network(), client.network.clone());
        let mut engines = HashMap::new();
        for engine in &settings.engines {
            let config = settings.engine_network(engine)?;
            let network = match built.get(&config) {
                Some(network) => network.clone(),
                None => {
                    let network = Network::new(&config, &settings.outgoing)
                        .with_context(|| format!("the network of the engine {}", engine.name))?;
                    built.entry(config).or_insert(Arc::new(network)).clone()
                }
            };
            engines.insert(engine.name.clone(), network);
        }
        client.engines = Arc::new(engines);
        client.useragent = settings.searxng_useragent().into();
        Ok(client)
    }

    /// The client of an engine: its network, the shared cache.
    pub fn for_engine(&self, name: &str) -> Arc<HttpClient> {
        let mut client = self.clone();
        if let Some(network) = self.engines.get(name) {
            client.network = network.clone();
        }
        Arc::new(client)
    }

    /// This client with a header for every request (upstream's online
    /// processor adds `Accept-Language`); a header of the request itself
    /// wins.
    pub fn with_header(&self, name: &str, value: &str) -> HttpClient {
        let mut headers = (*self.headers).clone();
        headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
        headers.push((name.to_string(), value.to_string()));
        HttpClient {
            headers: Arc::new(headers),
            ..self.clone()
        }
    }

    /// A header of every request of this client.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        headers
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The headers of a request: its own and the ones of the client.
    fn all_headers<'a>(&'a self, headers: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut all = headers.to_vec();
        for (name, value) in self.headers.iter() {
            if !headers
                .iter()
                .any(|(own, _)| own.eq_ignore_ascii_case(name))
            {
                all.push((name, value));
            }
        }
        all
    }

    /// The User-Agent of the engines that identify themselves (upstream
    /// `searxng_useragent`, with `outgoing.useragent_suffix`).
    pub fn searxng_useragent(&self) -> &str {
        &self.useragent
    }

    /// The number of requests that were served from the cache.
    pub fn cache_hits(&self) -> u64 {
        self.cache_hits.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The number of cached responses.
    pub fn cache_size(&self) -> usize {
        self.cache.len()
    }

    /// The outgoing settings.
    pub fn outgoing(&self) -> &OutgoingSettings {
        &self.outgoing
    }

    /// GET `url` and return the body as text.
    pub async fn get_text(&self, url: &str) -> EngineResult<String> {
        self.get_text_with_headers(url, &[]).await
    }

    /// GET `url` with additional headers and return the body as text.
    pub async fn get_text_with_headers(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> EngineResult<String> {
        let headers = &self.all_headers(headers);
        let key = cache_key(Method::GET, url, headers);
        if self.outgoing.cache_ttl > 0.0 {
            if let Some(cached) = self.cache.get(&key) {
                self.cache_hits
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Ok(cached);
            }
        }

        let body = self
            .execute(Method::GET, url, headers, Payload::Empty, &[])
            .await?;
        if self.outgoing.cache_ttl > 0.0 && body.len() <= MAX_CACHED_BODY {
            self.cache.insert(key, body.clone());
        }
        Ok(body)
    }

    /// GET `url` and decode the body as JSON.
    pub async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> EngineResult<T> {
        self.get_json_with_headers(url, &[]).await
    }

    /// GET `url` with additional headers and decode the body as JSON.
    pub async fn get_json_with_headers<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> EngineResult<T> {
        let text = self.get_text_with_headers(url, headers).await?;
        serde_json::from_str(&text).map_err(|e| EngineError::Parse(e.to_string()))
    }

    /// POST a form encoded body.
    pub async fn post_form(
        &self,
        url: &str,
        form: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> EngineResult<String> {
        let form: Vec<(String, String)> = form
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        let headers = &self.all_headers(headers);

        let key = cache_key_with_payload(Method::POST, url, headers, &form);
        if self.outgoing.cache_ttl > 0.0 {
            if let Some(cached) = self.cache.get(&key) {
                self.cache_hits
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Ok(cached);
            }
        }

        let body = self
            .execute(Method::POST, url, headers, Payload::Form(form), &[])
            .await?;
        if self.outgoing.cache_ttl > 0.0 && body.len() <= MAX_CACHED_BODY {
            self.cache.insert(key, body.clone());
        }
        Ok(body)
    }

    /// POST a JSON body.
    pub async fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        body: &serde_json::Value,
        headers: &[(&str, &str)],
    ) -> EngineResult<T> {
        let headers = &self.all_headers(headers);
        let text = self
            .execute(Method::POST, url, headers, Payload::Json(body.clone()), &[])
            .await?;
        serde_json::from_str(&text).map_err(|e| EngineError::Parse(e.to_string()))
    }

    /// Send a request with an optional raw body (the generic engines); an
    /// answer whose status is in `no_result` has an empty body (upstream
    /// `no_result_for_http_status`).
    pub async fn request(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
        no_result: &[u16],
    ) -> EngineResult<String> {
        let payload = body.map_or(Payload::Empty, Payload::Raw);
        let headers = &self.all_headers(headers);
        self.execute(method, url, headers, payload, no_result).await
    }

    /// GET a URL and return the status and the body of any answer (upstream
    /// `raise_for_httperror = False`: the engine reads an error answer).
    pub async fn get_any_status(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> EngineResult<(u16, String)> {
        let headers = &self.all_headers(headers);
        self.exchange(Method::GET, url, headers, Payload::Empty, &[], true)
            .await
    }

    /// GET a URL that a user supplied (`/image_proxy`, `/preview`, `/feed`).
    ///
    /// The request goes through the client that only connects to public
    /// addresses, for the first request and for every redirect.  The status
    /// is not checked, the caller decides.
    pub async fn get_public(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> EngineResult<reqwest::Response> {
        let url = reqwest::Url::parse(url).map_err(|error| EngineError::Http(error.to_string()))?;
        if !is_public_target(&url) {
            return Err(EngineError::Http("the address is not public".into()));
        }
        let mut request = self.public.get(url).timeout(timeout);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request.send().await.map_err(send_error)
    }

    /// GET a URL that a user supplied and return the body as text; a body
    /// over `max_size` bytes is an error.
    pub async fn get_public_text(&self, url: &str, max_size: usize) -> EngineResult<String> {
        // a key of its own: an engine response never answers a user URL
        let key = format!("public {url}");
        if self.outgoing.cache_ttl > 0.0 {
            if let Some(cached) = self.cache.get(&key) {
                return Ok(cached);
            }
        }
        let response = self.get_public(url, &[], self.network.timeout).await?;
        if !response.status().is_success() {
            return Err(status_error(response.status().as_u16(), "", ""));
        }
        let body = read_text(response, max_size).await?;
        if self.outgoing.cache_ttl > 0.0 && body.len() <= MAX_CACHED_BODY {
            self.cache.insert(key, body.clone());
        }
        Ok(body)
    }

    /// Send a request through the network and read the body of a success.
    async fn execute(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        payload: Payload,
        no_result: &[u16],
    ) -> EngineResult<String> {
        let (_, body) = self
            .exchange(method, url, headers, payload, no_result, false)
            .await?;
        Ok(body)
    }

    /// Send a request through the network and read the status and the body
    /// (upstream `Network.call_client`): a failed request is sent again
    /// `retries` times, with the next proxy and source address, and so is an
    /// answer whose status is in `retry_on_http_error`; the first broken
    /// connection is retried over HTTP/1.1 for free (some hosts, YouTube for
    /// example, break HTTP/2 streams).  An error answer is an error unless
    /// `any_status`.
    async fn exchange(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        payload: Payload,
        no_result: &[u16],
        any_status: bool,
    ) -> EngineResult<(u16, String)> {
        if let Some(answer) = &self.mock {
            let body = match payload {
                Payload::Empty => String::new(),
                Payload::Form(form) => url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(form)
                    .finish(),
                Payload::Json(json) => json.to_string(),
                Payload::Raw(raw) => raw,
            };
            let request = MockRequest {
                method: method.to_string(),
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
                body,
            };
            let (status, body) = answer(&request);
            return match status {
                status if no_result.contains(&status) => Ok((status, String::new())),
                200..=299 => Ok((status, body)),
                _ if any_status => Ok((status, body)),
                _ => Err(status_error(status, "", &body)),
            };
        }
        let network = &self.network;
        let mut retries = network.retries;
        let mut http1 = false;
        loop {
            let clients = network.clients()?;
            network.check_tor(&clients).await?;
            // held until the body is read (upstream `max_connections`)
            let _connection = network.connections.acquire().await;
            let client = if http1 {
                &clients.http1
            } else {
                &clients.client
            };
            match send(client, method.clone(), url, headers, payload.clone()).await {
                // upstream `detect_google_sorry`: upstream does not follow the
                // redirect to the page, this client does
                Ok(response) if is_google_sorry(response.url()) => {
                    return Err(EngineError::Captcha);
                }
                Ok(response) if no_result.contains(&response.status().as_u16()) => {
                    return Ok((response.status().as_u16(), String::new()));
                }
                Ok(response) if response.status().is_success() => {
                    let status = response.status().as_u16();
                    return Ok((status, read_text(response, MAX_BODY).await?));
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry = network
                        .retry_on_http_error
                        .as_ref()
                        .is_some_and(|retry| retry.retries(status));
                    if !retry || retries == 0 {
                        if any_status {
                            return Ok((status, read_text(response, MAX_ERROR_BODY).await?));
                        }
                        return Err(http_error(response).await);
                    }
                }
                Err(EngineError::Http(message)) if !http1 && is_transport_error(&message) => {
                    tracing::debug!("retrying {url} over HTTP/1.1 ({message})");
                    http1 = true;
                    continue;
                }
                Err(error) if retries == 0 => return Err(error),
                Err(_) => {}
            }
            retries -= 1;
        }
    }
}

/// Send a request with a specific client.
async fn send(
    client: &reqwest::Client,
    method: Method,
    url: &str,
    headers: &[(&str, &str)],
    payload: Payload,
) -> EngineResult<reqwest::Response> {
    let mut request = client.request(method, url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    match payload {
        Payload::Empty => {}
        Payload::Form(form) => {
            request = request.form(&form);
        }
        Payload::Json(body) => {
            request = request.json(&body);
        }
        Payload::Raw(body) => {
            request = request.body(body);
        }
    }
    request.send().await.map_err(send_error)
}

/// A network (upstream `searx.network.network.Network`): the clients of one
/// network setting, one per source address and proxy choice.
struct Network {
    enable_http: bool,
    enable_http2: bool,
    verify: bool,
    /// The CA bundle of `verify: <path>`.
    certificates: Vec<reqwest::Certificate>,
    max_redirects: usize,
    retries: usize,
    retry_on_http_error: Option<RetryOnHttpError>,
    using_tor_proxy: bool,
    /// `(pattern, proxy URLs)`, without empty lists.
    proxies: Vec<(String, Vec<String>)>,
    /// After how many rounds every proxy choice was used once.
    proxy_period: usize,
    addresses: SourceAddresses,
    timeout: Duration,
    connect_timeout: Duration,
    pool_maxsize: usize,
    keepalive: Option<Duration>,
    /// Some engines (DuckDuckGo) only answer a client that visited the start
    /// page before: the clients of a network share their cookies.
    cookies: Arc<reqwest::cookie::Jar>,
    /// The concurrent requests (`pool_connections` / `max_connections`).
    connections: Semaphore,
    /// The next round (proxy and source address choice).
    next: AtomicUsize,
    clients: Mutex<HashMap<(u128, usize), Arc<Clients>>>,
}

/// The clients of one source address and proxy choice.
struct Clients {
    client: reqwest::Client,
    http1: reqwest::Client,
    /// Do the requests go through Tor (`using_tor_proxy`)?
    tor: OnceCell<bool>,
}

impl Network {
    fn new(settings: &NetworkSettings, outgoing: &OutgoingSettings) -> anyhow::Result<Self> {
        let verify = settings.verify.clone().unwrap_or_default();
        let certificates = match &verify {
            Verify::CaFile(path) => {
                let pem =
                    std::fs::read(path).with_context(|| format!("verify: cannot read {path}"))?;
                reqwest::Certificate::from_pem_bundle(&pem)
                    .with_context(|| format!("verify: {path} is not a PEM bundle"))?
            }
            Verify::Enabled(_) => Vec::new(),
        };
        let proxies: Vec<(String, Vec<String>)> = settings
            .proxies
            .clone()
            .unwrap_or_default()
            .0
            .into_iter()
            .filter(|(_, urls)| !urls.is_empty())
            .collect();
        // a broken proxy setting is an error: going direct would leak the
        // address of the instance
        for url in proxies.iter().flat_map(|(_, urls)| urls) {
            reqwest::Proxy::all(url.as_str()).with_context(|| format!("invalid proxy {url}"))?;
        }
        let proxy_period = proxies
            .iter()
            .fold(1, |period, (_, urls)| lcm(period, urls.len()));
        // the per engine timeout is enforced by the caller, the client uses the
        // (longer) maximum request timeout so that slow APIs are not cut off
        let timeout = match outgoing.max_request_timeout {
            max if max > 0.0 => max.max(3.0),
            _ => 120.0,
        };
        let network = Self {
            enable_http: settings.enable_http.unwrap_or(false),
            enable_http2: settings.enable_http2.unwrap_or(true),
            verify: verify != Verify::Enabled(false),
            certificates,
            max_redirects: settings.max_redirects.unwrap_or(30),
            retries: settings.retries.unwrap_or(0),
            retry_on_http_error: settings.retry_on_http_error.clone(),
            using_tor_proxy: settings.using_tor_proxy.unwrap_or(false),
            proxies,
            proxy_period,
            addresses: SourceAddresses::parse(
                settings.local_addresses.as_deref().unwrap_or_default(),
            )?,
            timeout: Duration::from_secs_f64(timeout),
            connect_timeout: Duration::from_secs_f64(outgoing.pool_timeout.max(1.0)),
            pool_maxsize: outgoing.pool_maxsize,
            keepalive: outgoing
                .keepalive_expiry
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()),
            cookies: Arc::new(reqwest::cookie::Jar::default()),
            connections: Semaphore::new(settings.max_connections.unwrap_or(100).max(1)),
            next: AtomicUsize::new(0),
            clients: Mutex::new(HashMap::new()),
        };
        // the first clients: a broken setting is an error now, not at a search
        network.round(0)?;
        Ok(network)
    }

    /// The clients of the next request.
    fn clients(&self) -> EngineResult<Arc<Clients>> {
        self.round(self.next.fetch_add(1, Ordering::Relaxed))
            .map_err(|error| EngineError::Http(format!("cannot build the client: {error}")))
    }

    /// The clients of a round: the source address and the proxies of the
    /// round (upstream `get_client`, the cycles of both).
    fn round(&self, round: usize) -> reqwest::Result<Arc<Clients>> {
        let address_index = match self.addresses.count() {
            0 => 0,
            count => round as u128 % count,
        };
        let key = (address_index, round % self.proxy_period);
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = clients.get(&key) {
            return Ok(found.clone());
        }
        if clients.len() >= MAX_CLIENTS {
            clients.clear();
        }
        let address = self.addresses.get(address_index);
        let proxies = self.proxies_of(round);
        let built = Arc::new(Clients {
            client: self.build(address, &proxies, false)?,
            http1: self.build(address, &proxies, true)?,
            tor: OnceCell::new(),
        });
        clients.insert(key, built.clone());
        Ok(built)
    }

    /// The proxy of each pattern in a round (the URLs of a pattern in turn).
    fn proxies_of(&self, round: usize) -> Vec<(&str, &str)> {
        self.proxies
            .iter()
            .map(|(pattern, urls)| (pattern.as_str(), urls[round % urls.len()].as_str()))
            .collect()
    }

    fn build(
        &self,
        address: Option<IpAddr>,
        proxies: &[(&str, &str)],
        http1: bool,
    ) -> reqwest::Result<reqwest::Client> {
        let mut builder = reqwest::Client::builder()
            .cookie_provider(self.cookies.clone())
            .user_agent(random_user_agent())
            .timeout(self.timeout)
            .connect_timeout(self.connect_timeout)
            .pool_max_idle_per_host(self.pool_maxsize)
            .pool_idle_timeout(self.keepalive.unwrap_or(Duration::from_secs(90)))
            .tcp_nodelay(true)
            .https_only(!self.enable_http)
            .danger_accept_invalid_certs(!self.verify)
            .local_address(address)
            .redirect(reqwest::redirect::Policy::limited(self.max_redirects));
        for certificate in &self.certificates {
            builder = builder.add_root_certificate(certificate.clone());
        }
        if http1 || !self.enable_http2 {
            builder = builder.http1_only();
        }
        for proxy in reqwest_proxies(proxies, self.enable_http)? {
            builder = builder.proxy(proxy);
        }
        builder.build()
    }

    /// With `using_tor_proxy`, do the requests go through Tor (upstream
    /// `check_tor_proxy`)?  Only `socks5h://` proxies can be Tor; the answer
    /// of check.torproject.org is kept, a failed check is tried again.
    async fn check_tor(&self, clients: &Clients) -> EngineResult<()> {
        if !self.using_tor_proxy {
            return Ok(());
        }
        let socks5h = !self.proxies.is_empty()
            && self
                .proxies
                .iter()
                .flat_map(|(_, urls)| urls)
                .all(|url| url.starts_with("socks5h://"));
        let tor = clients
            .tor
            .get_or_try_init(|| async {
                if !socks5h {
                    return Ok(false);
                }
                let response = clients
                    .client
                    .get("https://check.torproject.org/api/ip")
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await
                    .map_err(send_error)?;
                let answer: serde_json::Value =
                    serde_json::from_str(&read_text(response, MAX_ERROR_BODY).await?)
                        .map_err(|error| EngineError::Parse(error.to_string()))?;
                Ok::<_, EngineError>(answer["IsTor"].as_bool().unwrap_or(false))
            })
            .await?;
        if *tor {
            Ok(())
        } else {
            Err(EngineError::Http(
                "network configuration problem: not using Tor".into(),
            ))
        }
    }
}

/// The scope of the proxies of one round (upstream `client._proxy_kwargs`):
/// a pattern that is not `http(s)://` (`all://`, `socks5://`) proxies every
/// request (the last one wins); else `https://` the HTTPS requests and
/// `http://` the HTTP requests (only with `enable_http`).
fn proxy_scopes<'a>(
    proxies: &[(&str, &'a str)],
    enable_http: bool,
) -> Vec<(&'static str, &'a str)> {
    if let Some((_, url)) = proxies
        .iter()
        .rfind(|(pattern, _)| !pattern.starts_with("http"))
    {
        return vec![("all", *url)];
    }
    proxies
        .iter()
        .filter(|(pattern, _)| enable_http || !pattern.starts_with("http://"))
        .map(|(pattern, url)| {
            let scope = if pattern.starts_with("https") {
                "https"
            } else {
                "http"
            };
            (scope, *url)
        })
        .collect()
}

fn reqwest_proxies(
    proxies: &[(&str, &str)],
    enable_http: bool,
) -> reqwest::Result<Vec<reqwest::Proxy>> {
    proxy_scopes(proxies, enable_http)
        .into_iter()
        .map(|(scope, url)| match scope {
            "all" => reqwest::Proxy::all(url),
            "https" => reqwest::Proxy::https(url),
            _ => reqwest::Proxy::http(url),
        })
        .collect()
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn lcm(a: usize, b: usize) -> usize {
    a / gcd(a, b) * b
}

/// The source addresses of a network (upstream `get_ipaddress_cycle`):
/// addresses and the hosts of networks (`fe80::/126`), taken in turn.
#[derive(Debug, Default)]
struct SourceAddresses(Vec<(IpAddr, u128)>);

impl SourceAddresses {
    fn parse(entries: &[String]) -> anyhow::Result<Self> {
        entries
            .iter()
            .map(|entry| {
                IpNet::parse(entry)
                    .map(|network| network.hosts())
                    .ok_or_else(|| {
                        anyhow::anyhow!("source_ips: {entry:?} is not an IP address or network")
                    })
            })
            .collect::<anyhow::Result<_>>()
            .map(Self)
    }

    fn count(&self) -> u128 {
        self.0
            .iter()
            .fold(0u128, |count, (_, hosts)| count.saturating_add(*hosts))
    }

    /// The address of an index below [`Self::count`].
    fn get(&self, mut index: u128) -> Option<IpAddr> {
        for (first, hosts) in &self.0 {
            if index < *hosts {
                return Some(match first {
                    IpAddr::V4(first) => {
                        Ipv4Addr::from(u32::from(*first).wrapping_add(index as u32)).into()
                    }
                    IpAddr::V6(first) => {
                        Ipv6Addr::from(u128::from(*first).wrapping_add(index)).into()
                    }
                });
            }
            index -= hosts;
        }
        None
    }
}

/// The error of a request that failed.
fn send_error(error: reqwest::Error) -> EngineError {
    if error.is_timeout() {
        EngineError::Timeout
    } else {
        EngineError::Http(error.to_string())
    }
}

/// Google's page for a bot (upstream `detect_google_sorry`: the host
/// `sorry.google.com` or a path `/sorry...`).
fn is_google_sorry(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let google = host.split('.').any(|label| label == "google");
    google && (host.starts_with("sorry.") || url.path().starts_with("/sorry"))
}

/// The error of an engine answer that is not a success; the page of an
/// HTTP error is searched for a block.
async fn http_error(response: reqwest::Response) -> EngineError {
    let status = response.status().as_u16();
    let server = response
        .headers()
        .get(SERVER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = if status >= 400 {
        read_text(response, MAX_ERROR_BODY)
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };
    status_error(status, &server, &body)
}

/// The error of an answer (upstream `raise_for_httperror`): a Cloudflare
/// challenge or firewall and a reCAPTCHA suspend the engine for their own
/// `search.suspended_times`; 402 and 403 are "access denied", 429 "too many
/// requests".
fn status_error(status: u16, server: &str, body: &str) -> EngineError {
    if server.starts_with("cloudflare") {
        let challenge = (matches!(status, 429 | 503)
            && (body.contains("__cf_chl_jschl_tk__=")
                || (body.contains("/cdn-cgi/challenge-platform/")
                    && body.contains("orchestrate/jsch/v1")
                    && body.contains("window._cf_chl_enter("))))
            || (status == 403 && body.contains("__cf_chl_captcha_tk__="));
        if challenge {
            return EngineError::Blocked("cf_SearxEngineCaptcha");
        }
        if status == 403 && body.contains(r#"<span class="cf-error-code">1020</span>"#) {
            return EngineError::Blocked("cf_SearxEngineAccessDenied");
        }
    }
    if status == 503 && body.contains("\"https://www.google.com/recaptcha/") {
        return EngineError::Blocked("recaptcha_SearxEngineCaptcha");
    }
    match status {
        402 | 403 => EngineError::AccessDenied,
        429 => EngineError::TooManyRequests,
        _ => EngineError::Http(format!(
            "HTTP {}",
            reqwest::StatusCode::from_u16(status)
                .map_or(status.to_string(), |status| status.to_string())
        )),
    }
}

/// Read the body of a response; a body over `max_size` bytes is an error
/// (and it is not read to the end).
pub async fn read_body(mut response: reqwest::Response, max_size: usize) -> EngineResult<Vec<u8>> {
    let too_large = || EngineError::Http(format!("the response is larger than {max_size} bytes"));
    if response
        .content_length()
        .is_some_and(|length| length > max_size as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(send_error)? {
        if body.len() + chunk.len() > max_size {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Read the body of a response (at most `max_size` bytes) as text.
async fn read_text(response: reqwest::Response, max_size: usize) -> EngineResult<String> {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string());
    let bytes = read_body(response, max_size).await?;
    Ok(decode_body(&bytes, content_type.as_deref()))
}

/// A DNS resolver that drops every address that is not public, so a name
/// that resolves (or re-resolves: DNS rebinding) to the local network is
/// never connected to.
struct PublicResolver {
    /// The proxy of the settings (the admin chose it, it may be local).
    proxy_hosts: Vec<String>,
}

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        let trusted = self
            .proxy_hosts
            .iter()
            .any(|proxy| proxy.eq_ignore_ascii_case(&host));
        Box::pin(async move {
            let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|address| trusted || is_public_ip(address.ip()))
                .collect();
            if addresses.is_empty() {
                return Err(format!("{host} has no public address").into());
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// May a user supplied URL be fetched?  The scheme must be http(s), and a
/// host that is an address must be public (a name is checked by the
/// resolver, an address never reaches it).
pub fn is_public_target(url: &reqwest::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(url::Host::Domain(_)) => true,
            Some(url::Host::Ipv4(address)) => is_public_ip(address.into()),
            Some(url::Host::Ipv6(address)) => is_public_ip(address.into()),
            None => false,
        }
}

/// Is the address reachable on the public internet?
///
/// Refused: "this network", private, loopback, link-local, CGNAT, the IETF
/// protocol and benchmark ranges, documentation, multicast, reserved and
/// broadcast; the IPv6 unspecified, loopback, unique-local, link-local,
/// site-local, multicast and documentation ranges, and every IPv6 address
/// that embeds one of the refused IPv4 addresses.
pub fn is_public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            !(a == 0
                || address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || (a == 100 && (b & 0xc0) == 64)
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b & 0xfe) == 18)
                || address.is_documentation()
                || address.is_multicast()
                || a >= 240)
        }
        IpAddr::V6(address) => {
            if let Some(v4) = address.to_ipv4_mapped() {
                return is_public_ip(v4.into());
            }
            let s = address.segments();
            let embedded = |high: u16, low: u16| {
                is_public_ip(
                    std::net::Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)).into(),
                )
            };
            // ::/96: unspecified, loopback and the IPv4-compatible addresses
            if s[..6] == [0; 6] {
                return false;
            }
            // NAT64 and 6to4 reach the embedded IPv4 address
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return embedded(s[6], s[7]);
            }
            if s[0] == 0x2002 {
                return embedded(s[1], s[2]);
            }
            !((s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
                || address.is_multicast()
                || (s[0] == 0x2001 && s[1] == 0x0db8))
        }
    }
}

/// An IP network ("10.0.0.0/8", "::1"; an address is a network of one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    address: IpAddr,
    prefix: u32,
}

impl IpNet {
    /// Parse an address or a network in CIDR notation.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix.parse::<u32>().ok()?)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().ok()?;
        let bits = if address.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(bits);
        (prefix <= bits).then_some(Self { address, prefix })
    }

    /// Is the address part of the network?  An IPv4-mapped IPv6 address
    /// counts as the IPv4 address.
    pub fn contains(&self, address: IpAddr) -> bool {
        match (self.address, address.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = u32::MAX.checked_shl(32 - self.prefix).unwrap_or(0);
                u32::from(network) & mask == u32::from(address) & mask
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = u128::MAX.checked_shl(128 - self.prefix).unwrap_or(0);
                u128::from(network) & mask == u128::from(address) & mask
            }
            _ => false,
        }
    }

    /// The first host of the network and the number of hosts, like Python's
    /// `ip_network(text, strict=False).hosts()`: without the network and
    /// broadcast addresses (IPv4) or the subnet-router anycast address
    /// (IPv6); a /31, a /127 and a single address are all hosts.
    fn hosts(&self) -> (IpAddr, u128) {
        let (bits, value) = match self.address {
            IpAddr::V4(address) => (32, u128::from(u32::from(address))),
            IpAddr::V6(address) => (128, u128::from(address)),
        };
        let host_bits = bits - self.prefix;
        let mask = u128::MAX.checked_shl(host_bits).unwrap_or(0);
        let network = value & mask;
        let size = (!mask & (u128::MAX >> (128 - bits))).saturating_add(1);
        let (first, count) = match host_bits {
            0 | 1 => (network, size),
            _ if bits == 32 => (network + 1, size - 2),
            _ => (network + 1, size - 1),
        };
        let first = match self.address {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::from(first as u32)),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::from(first)),
        };
        (first, count)
    }
}

/// Build the cache key of a request.
fn cache_key(method: Method, url: &str, headers: &[(&str, &str)]) -> String {
    let mut key = format!("{method} {url}");
    for (name, value) in headers {
        key.push('|');
        key.push_str(name);
        key.push('=');
        key.push_str(value);
    }
    key
}

/// Build the cache key of a request with a form payload.
fn cache_key_with_payload(
    method: Method,
    url: &str,
    headers: &[(&str, &str)],
    form: &[(String, String)],
) -> String {
    let mut key = cache_key(method, url, headers);
    for (name, value) in form {
        key.push('|');
        key.push_str(name);
        key.push('=');
        key.push_str(value);
    }
    key
}

/// Is the error a transport level problem (worth an HTTP/1.1 retry)?
fn is_transport_error(message: &str) -> bool {
    message.contains("error sending request")
        || message.contains("connection closed")
        || message.contains("http2 error")
        || message.contains("stream error")
}

/// Decode a response body, honouring the charset of the `content-type`.
pub fn decode_body(bytes: &[u8], content_type: Option<&str>) -> String {
    let charset = content_type.and_then(|value| {
        value
            .split(';')
            .map(str::trim)
            .find_map(|part| part.strip_prefix("charset=").map(|c| c.trim_matches('"')))
    });

    match charset.map(|name| name.to_ascii_lowercase()) {
        Some(name) if name.starts_with("utf-8") || name.starts_with("utf8") => {
            decode_utf8_lossy(bytes)
        }
        Some(name) if name.starts_with("iso-8859-1") || name.starts_with("latin1") => {
            bytes.iter().map(|byte| *byte as char).collect()
        }
        Some(name) if name.starts_with("windows-125") => {
            let index = name
                .trim_start_matches("windows-125")
                .parse::<u8>()
                .unwrap_or(0);
            decode_cp1252(bytes, index)
        }
        Some(name) if name.starts_with("utf-16") => {
            let units: Vec<u16> = bytes
                .chunks(2)
                .filter(|chunk| chunk.len() == 2)
                .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        // GBK (sogou), Big5, Shift_JIS, EUC-KR, ...; encoding_rs comes with
        // the charset feature of reqwest
        Some(name) => match encoding_rs::Encoding::for_label(name.as_bytes()) {
            Some(encoding) => encoding.decode(bytes).0.into_owned(),
            None => decode_utf8_lossy(bytes),
        },
        None => decode_utf8_lossy(bytes),
    }
}

fn decode_utf8_lossy(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => String::from_utf8_lossy(bytes).to_string(),
    }
}

/// Decode a CP125x encoded body (only the characters that differ from latin1
/// are patched, everything else is passed through).
fn decode_cp1252(bytes: &[u8], _index: u8) -> String {
    const CP1252: [char; 32] = [
        '\u{20AC}', '\u{81}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{8D}',
        '\u{017D}', '\u{8F}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}',
        '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}',
        '\u{9D}', '\u{017E}', '\u{0178}',
    ];
    bytes
        .iter()
        .map(|byte| match byte {
            0x80..=0x9F => CP1252[(*byte - 0x80) as usize],
            other => *other as char,
        })
        .collect()
}

/// Pick a random user agent from the pool.
pub fn random_user_agent() -> &'static str {
    USER_AGENTS
        .choose(&mut rand::thread_rng())
        .copied()
        .unwrap_or(USER_AGENTS[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agents_are_non_empty() {
        assert!(!USER_AGENTS.is_empty());
    }

    #[test]
    fn decodes_utf8() {
        assert_eq!(
            decode_body(b"hello", Some("text/html; charset=utf-8")),
            "hello"
        );
    }

    #[test]
    fn decodes_latin1() {
        assert_eq!(
            decode_body(
                &[0x63, 0x61, 0x66, 0xe9],
                Some("text/html; charset=iso-8859-1")
            ),
            "café"
        );
    }

    #[test]
    fn decodes_gbk() {
        // 游戏 in GBK
        assert_eq!(
            decode_body(&[0xd3, 0xce, 0xcf, 0xb7], Some("text/html; charset=GBK")),
            "游戏"
        );
    }

    #[test]
    fn decodes_invalid_utf8() {
        assert_eq!(
            decode_body(&[0x61, 0xff, 0x62], Some("text/html; charset=utf-8")),
            "a\u{fffd}b"
        );
    }

    #[test]
    fn only_public_addresses_are_public() {
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "127.8.9.10",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
        ] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(!is_public_ip(ip), "{address} must not be public");
        }
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "198.20.0.1",
            "223.255.255.255",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2606:4700::1111",
            "2a00:1450:4001::200e",
        ] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(is_public_ip(ip), "{address} must be public");
        }
    }

    #[test]
    fn address_literals_in_urls_are_checked() {
        let public = |url: &str| is_public_target(&reqwest::Url::parse(url).unwrap());
        assert!(public("https://example.com/a.png"));
        assert!(public("http://8.8.8.8/"));
        assert!(public("http://[2606:4700::1111]/"));
        assert!(!public("http://127.0.0.1:8080/"));
        // the WHATWG parser turns these spellings into 127.0.0.1
        assert!(!public("http://2130706433/"));
        assert!(!public("http://0x7f.1/"));
        assert!(!public("http://[::ffff:7f00:1]/"));
        assert!(!public("http://[fd00::1]/"));
        assert!(!public("ftp://example.com/"));
        assert!(!public("file:///etc/passwd"));
    }

    #[test]
    fn parses_networks() {
        let net = IpNet::parse("172.16.0.0/12").unwrap();
        assert!(net.contains("172.18.0.3".parse().unwrap()));
        assert!(net.contains("::ffff:172.18.0.3".parse().unwrap()));
        assert!(!net.contains("172.32.0.1".parse().unwrap()));
        assert!(!net.contains("::1".parse().unwrap()));

        let one = IpNet::parse("::1").unwrap();
        assert!(one.contains("::1".parse().unwrap()));
        assert!(!one.contains("::2".parse().unwrap()));

        let all = IpNet::parse("0.0.0.0/0").unwrap();
        assert!(all.contains("8.8.8.8".parse().unwrap()));

        assert!(IpNet::parse("fe80::/10")
            .unwrap()
            .contains("fe80::1234".parse().unwrap()));
        assert!(IpNet::parse("10.0.0.0/33").is_none());
        assert!(IpNet::parse("257.1.1.1").is_none());
        assert!(IpNet::parse("10.0.0.0/x").is_none());
        assert!(IpNet::parse("").is_none());
    }

    /// Serve one HTTP response with a body of `size` bytes on a local port.
    async fn serve_once(size: usize, with_length: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            let length = if with_length {
                format!("Content-Length: {size}\r\n")
            } else {
                String::new()
            };
            let head = format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n");
            if socket.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let chunk = vec![b'a'; 64 * 1024];
            let mut sent = 0;
            while sent < size {
                let n = chunk.len().min(size - sent);
                if socket.write_all(&chunk[..n]).await.is_err() {
                    return;
                }
                sent += n;
            }
        });
        format!("http://{address}/")
    }

    /// The client of an engine with the extra settings `network` (the test
    /// servers speak plain HTTP).
    fn engine_client(network: &str) -> Arc<HttpClient> {
        let yaml = format!(
            "outgoing:\n  cache_ttl: 0\nengines:\n  - name: local\n    engine: demo\n    enable_http: true\n{network}"
        );
        let settings = Settings::from_yaml(&yaml).unwrap();
        HttpClient::from_settings(&settings)
            .unwrap()
            .for_engine("local")
    }

    fn client() -> Arc<HttpClient> {
        engine_client("")
    }

    /// Answer each connection with the next of `responses` (status line,
    /// headers and body), then close it.
    async fn serve(responses: Vec<String>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for response in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        format!("http://{address}/")
    }

    fn response(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// Answer `count` connections with the request they sent (lower case).
    async fn serve_echo(count: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..count {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let body = String::from_utf8_lossy(&request[..n]).to_lowercase();
                let _ = socket
                    .write_all(response("200 OK", "", &body).as_bytes())
                    .await;
            }
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn a_client_header_goes_with_every_request() {
        let http = client().with_header("Accept-Language", "de,de-de;q=0.7,en;q=0.3");
        let url = serve_echo(2).await;
        let sent = http.get_text(&url).await.unwrap();
        assert!(
            sent.contains("accept-language: de,de-de;q=0.7,en;q=0.3"),
            "{sent}"
        );
        // the header of the request itself wins
        let own = [("Accept-Language", "fr")];
        let sent = http.get_text_with_headers(&url, &own).await.unwrap();
        assert!(sent.contains("accept-language: fr\r\n"), "{sent}");
        assert_eq!(sent.matches("accept-language").count(), 1, "{sent}");
    }

    #[tokio::test]
    async fn only_https_without_enable_http() {
        let http = HttpClient::new(&OutgoingSettings::default()).unwrap();
        let url = serve(vec![response("200 OK", "", "plain")]).await;
        assert!(http.get_text(&url).await.is_err());
        assert_eq!(client().get_text(&url).await.unwrap(), "plain");
    }

    #[tokio::test]
    async fn failed_answers_are_retried_by_the_policy() {
        let unavailable = || response("503 Service Unavailable", "", "busy");
        // retries without retry_on_http_error: an HTTP error is not retried
        let url = serve(vec![unavailable(), response("200 OK", "", "ok")]).await;
        let http = engine_client("    retries: 1\n");
        assert!(matches!(
            http.get_text(&url).await,
            Err(EngineError::Http(_))
        ));

        let http = engine_client("    retries: 1\n    retry_on_http_error: [429, 503]\n");
        let url = serve(vec![unavailable(), response("200 OK", "", "ok")]).await;
        assert_eq!(http.get_text(&url).await.unwrap(), "ok");
        // the last answer counts when the retries are used up
        let url = serve(vec![unavailable(), unavailable()]).await;
        assert!(http.get_text(&url).await.is_err());

        // a request that fails (nothing listens) is retried too
        let url = serve(vec![response("200 OK", "", "late")]).await;
        let closed = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/", listener.local_addr().unwrap())
        };
        let http = engine_client("    retries: 2\n");
        assert!(http.get_text(&closed).await.is_err());
        assert_eq!(http.get_text(&url).await.unwrap(), "late");
    }

    #[tokio::test]
    async fn a_no_result_status_is_an_empty_answer() {
        let url = serve(vec![
            response("404 Not Found", "", "gone"),
            response("404 Not Found", "", "gone"),
            response("200 OK", "", "{}"),
        ])
        .await;
        let http = client();
        let body = Some("q=x".to_string());
        assert_eq!(
            http.request(Method::POST, &url, &[], body.clone(), &[404])
                .await
                .unwrap(),
            ""
        );
        assert!(http
            .request(Method::POST, &url, &[], body, &[])
            .await
            .is_err());
        assert_eq!(
            http.request(Method::GET, &url, &[], None, &[404])
                .await
                .unwrap(),
            "{}"
        );
    }

    #[tokio::test]
    async fn the_proxies_are_taken_in_turn() {
        // two HTTP proxies: each one answers one request
        let first = serve(vec![response("200 OK", "", "first")]).await;
        let second = serve(vec![response("200 OK", "", "second")]).await;
        let http = engine_client(&format!(
            "    proxies:\n      all://:\n        - {first}\n        - {second}\n"
        ));
        let target = "http://example.invalid/";
        assert_eq!(http.get_text(target).await.unwrap(), "first");
        assert_eq!(http.get_text(target).await.unwrap(), "second");
    }

    #[tokio::test]
    async fn an_engine_can_read_an_error_answer() {
        let url = serve(vec![response("403 Forbidden", "", r#"{"url":"x"}"#)]).await;
        let answer = client().get_any_status(&url, &[]).await.unwrap();
        assert_eq!(answer, (403, r#"{"url":"x"}"#.to_string()));
    }

    #[tokio::test]
    async fn a_redirect_to_the_google_sorry_page_is_a_captcha() {
        // upstream `detect_google_sorry`; the redirect is followed here
        let sorry = "http://www.google.com/sorry/index?continue=x";
        let page = format!("<html>{}</html>", "unusual traffic ".repeat(200));
        let proxy = serve(vec![
            response("302 Found", &format!("Location: {sorry}\r\n"), ""),
            response("429 Too Many Requests", "", &page),
        ])
        .await;
        let http = engine_client(&format!("    proxies:\n      all://:\n        - {proxy}\n"));
        let error = http.get_text("http://www.google.com/search?q=x").await;
        assert!(matches!(error, Err(EngineError::Captcha)), "{error:?}");
        // another host's /sorry page is not google's
        assert!(!is_google_sorry(
            &reqwest::Url::parse("https://example.org/sorry/").unwrap()
        ));
        assert!(is_google_sorry(
            &reqwest::Url::parse("https://sorry.google.com/x").unwrap()
        ));
    }

    #[test]
    fn the_proxy_of_a_request_follows_upstream() {
        let proxies = [("http://", "http://h:1"), ("https://", "http://s:1")];
        assert_eq!(
            proxy_scopes(&proxies, true),
            [("http", "http://h:1"), ("https", "http://s:1")]
        );
        // without enable_http the HTTP proxy is not used (nor is HTTP)
        assert_eq!(proxy_scopes(&proxies, false), [("https", "http://s:1")]);
        // all:// (or socks5://) wins
        let proxies = [("https://", "http://s:1"), ("all://", "socks5h://t:9050")];
        assert_eq!(proxy_scopes(&proxies, true), [("all", "socks5h://t:9050")]);

        let outgoing = OutgoingSettings::default();
        let settings: NetworkSettings = serde_yaml::from_str(
            "proxies:\n  http: [http://a:1, http://b:1]\n  https: http://c:1\nlocal_addresses: [192.168.0.0/30, '::1']\nenable_http: true\n",
        )
        .unwrap();
        let network = Network::new(&settings, &outgoing).unwrap();
        assert_eq!(network.proxy_period, 2);
        let round = |n| network.proxies_of(n);
        assert_eq!(
            round(0),
            [("http://", "http://a:1"), ("https://", "http://c:1")]
        );
        assert_eq!(
            round(1),
            [("http://", "http://b:1"), ("https://", "http://c:1")]
        );
        assert_eq!(round(2), round(0));
        // the source addresses: two hosts of the /30 and ::1, in turn
        assert_eq!(network.addresses.count(), 3);
        let address = |n| network.addresses.get(n).unwrap().to_string();
        assert_eq!(
            [address(0), address(1), address(2)],
            ["192.168.0.1", "192.168.0.2", "::1"]
        );
        assert!(network.addresses.get(3).is_none());
        // socks proxies are supported
        let socks: NetworkSettings =
            serde_yaml::from_str("proxies: socks5h://127.0.0.1:9050").unwrap();
        assert!(Network::new(&socks, &outgoing).is_ok());
    }

    #[test]
    fn source_networks_are_expanded_like_python() {
        let hosts = |text: &str| {
            let (first, count) = IpNet::parse(text).unwrap().hosts();
            (first.to_string(), count)
        };
        assert_eq!(hosts("1.1.1.1"), ("1.1.1.1".into(), 1));
        assert_eq!(hosts("0.0.0.0"), ("0.0.0.0".into(), 1));
        assert_eq!(hosts("192.168.0.7/30"), ("192.168.0.5".into(), 2));
        assert_eq!(hosts("10.0.0.0/31"), ("10.0.0.0".into(), 2));
        assert_eq!(hosts("10.0.0.0/8"), ("10.0.0.1".into(), (1 << 24) - 2));
        assert_eq!(hosts("fe80::/126"), ("fe80::1".into(), 3));
        assert_eq!(hosts("fe80::/127"), ("fe80::".into(), 2));
        assert_eq!(
            hosts("2001:db8::/64"),
            ("2001:db8::1".into(), (1 << 64) - 1)
        );
        assert!(SourceAddresses::parse(&["10.0.0.300".into()]).is_err());
        let addresses = SourceAddresses::parse(&["fe80::/126".into()]).unwrap();
        assert_eq!(addresses.get(2).unwrap().to_string(), "fe80::3");
    }

    #[test]
    fn blocked_answers_follow_upstream() {
        let blocked = |status, server, body| match status_error(status, server, body) {
            EngineError::Blocked(kind) => kind,
            other => other.error_type(),
        };
        let firewall = r#"<span class="cf-error-code">1020</span>"#;
        assert_eq!(
            blocked(403, "cloudflare", firewall),
            "cf_SearxEngineAccessDenied"
        );
        assert_eq!(
            blocked(503, "cloudflare", "x?__cf_chl_jschl_tk__=1"),
            "cf_SearxEngineCaptcha"
        );
        assert_eq!(
            blocked(403, "cloudflare", "__cf_chl_captcha_tk__=1"),
            "cf_SearxEngineCaptcha"
        );
        let challenge = "/cdn-cgi/challenge-platform/h/b/orchestrate/jsch/v1 window._cf_chl_enter(";
        assert_eq!(
            blocked(429, "cloudflare", challenge),
            "cf_SearxEngineCaptcha"
        );
        // the page alone is not enough: the server must be Cloudflare
        assert_eq!(blocked(403, "nginx", firewall), "access denied");
        assert_eq!(
            blocked(
                503,
                "gws",
                r#"<script src="https://www.google.com/recaptcha/api.js">"#
            ),
            "recaptcha_SearxEngineCaptcha"
        );
        assert_eq!(blocked(402, "", ""), "access denied");
        assert_eq!(blocked(429, "", ""), "too many requests");
        assert_eq!(blocked(401, "", ""), "http error");
        assert_eq!(blocked(500, "", ""), "http error");
    }

    #[tokio::test]
    async fn a_cloudflare_block_is_detected_in_the_answer() {
        let page = r#"<span class="cf-error-code">1020</span>"#;
        let url = serve(vec![response(
            "403 Forbidden",
            "Server: cloudflare\r\n",
            page,
        )])
        .await;
        assert!(matches!(
            client().get_text(&url).await,
            Err(EngineError::Blocked("cf_SearxEngineAccessDenied"))
        ));
    }

    #[tokio::test]
    async fn tor_is_required_with_using_tor_proxy() {
        // an HTTP proxy cannot be Tor: refused without a request
        let http = engine_client("    using_tor_proxy: true\n    proxies: http://127.0.0.1:9\n");
        let error = http.get_text("http://example.invalid/").await.unwrap_err();
        assert!(error.to_string().contains("not using Tor"), "{error}");
    }

    #[test]
    fn the_engines_share_equal_networks() {
        let settings = Settings::from_yaml(
            "outgoing:\n  networks:\n    slow: {retries: 3}\nengines:\n  - {name: a, engine: demo}\n  - {name: b, engine: demo}\n  - {name: c, engine: demo, retries: 3}\n  - {name: d, engine: demo, network: slow}\n  - {name: e, engine: demo, network: c}\n",
        )
        .unwrap();
        let http = HttpClient::from_settings(&settings).unwrap();
        let network = |name: &str| http.for_engine(name).network.clone();
        assert!(Arc::ptr_eq(&network("a"), &network("b")));
        assert!(Arc::ptr_eq(&network("a"), &http.network));
        assert!(Arc::ptr_eq(&network("c"), &network("d")));
        assert!(Arc::ptr_eq(&network("c"), &network("e")));
        assert!(!Arc::ptr_eq(&network("a"), &network("c")));
        assert_eq!(network("c").retries, 3);
        // an unknown engine gets the default network
        assert!(Arc::ptr_eq(&network("unknown"), &http.network));
    }

    #[tokio::test]
    async fn engine_bodies_are_capped() {
        let http = client();
        let small = http.get_text(&serve_once(1000, false).await).await.unwrap();
        assert_eq!(small.len(), 1000);
        // a body over the cap is refused, with and without a length
        for with_length in [true, false] {
            let url = serve_once(MAX_BODY + 1, with_length).await;
            let error = http.get_text(&url).await.unwrap_err().to_string();
            assert!(error.contains("larger than"), "{error}");
        }
    }

    #[tokio::test]
    async fn the_public_client_refuses_local_addresses() {
        let http = client();
        let url = serve_once(10, true).await;
        let error = http
            .get_public(&url, &[], Duration::from_secs(3))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("not public"), "{error}");

        // a name that resolves to the loopback address is refused by the
        // resolver, while the engine client reaches the same server
        let url = url.replace("127.0.0.1", "localhost");
        assert!(http
            .get_public(&url, &[], Duration::from_secs(3))
            .await
            .is_err());
        assert_eq!(http.get_text(&url).await.unwrap().len(), 10);
    }

    #[test]
    fn a_broken_proxy_is_an_error() {
        let outgoing = OutgoingSettings {
            proxies: Some(crate::settings::Proxies(vec![(
                "all://".into(),
                vec!["http://[not a proxy".into()],
            )])),
            ..OutgoingSettings::default()
        };
        assert!(HttpClient::new(&outgoing).is_err());
        // so are a broken source address and a missing CA bundle, of an engine too
        for engine in ["local_addresses: 10.0.0.300", "verify: /nonexistent/ca.pem"] {
            let yaml = format!("engines:\n  - name: e\n    engine: demo\n    {engine}\n");
            let settings = Settings::from_yaml(&yaml).unwrap();
            assert!(HttpClient::from_settings(&settings).is_err(), "{engine}");
        }
    }
}
