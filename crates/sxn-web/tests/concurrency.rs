//! Many clients at once: about 500 requests, 64 at a time, over `/search`
//! (HTML and JSON), `/autocompleter` and `/`, through the real router with the
//! limiter and the bot filter on.  The mock engines need no network: one
//! answers at once, one is slower than its timeout and one fails.
//!
//! The slow engine must not starve the others: every search still gets the
//! answer of the fast one (it did with 20 permits for the engine requests).
//!
//! The clients are the search API wrapper (a docker bridge address on the
//! pass list, `curl`'s headers) and a browser from another private address.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::SearchResult;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tokio::sync::Semaphore;
use tower::ServiceExt;

/// The engine timeout of the settings below.
const TIMEOUT: Duration = Duration::from_secs(1);

/// What a request may take beyond the engine timeout on a busy CI machine.
const MARGIN: Duration = Duration::from_millis(2500);

const SETTINGS: &str = r#"
use_default_settings: false
search:
  formats: [html, json]
  autocomplete: ""
  # a failing or timed out engine sits out a second, then it is asked again
  ban_time_on_fail: 1
  max_ban_time_on_fail: 1
server:
  port: 0
  secret_key: "a concurrency test secret"
  limiter: true
  bot_filter: true
  rate_limit: 1000
  pass_ip: [172.16.0.0/12]
outgoing:
  request_timeout: 1.0
  max_request_timeout: 2.0
engines:
  - name: demo
    engine: demo_results
    categories: [general]
"#;

/// The search API wrapper: an address of a docker bridge, `curl`'s headers.
const WRAPPER: (&str, &[(&str, &str)]) = (
    "172.18.0.5",
    &[("user-agent", "curl/8.11.1"), ("accept", "*/*")],
);

/// A browser on the LAN (not on the pass list).
const BROWSER: (&str, &[(&str, &str)]) = (
    "192.168.1.20",
    &[
        (
            "user-agent",
            "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
        ),
        ("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
        ("accept-encoding", "gzip, deflate, br"),
        ("accept-language", "en-US,en;q=0.5"),
    ],
);

/// How a mock engine answers.
#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    Fast,
    /// Far slower than the engine timeout: the search must cut it off.
    Slow,
    /// A network error: the engine is suspended after it.
    Failing,
}

struct Mock {
    name: &'static str,
    categories: Vec<String>,
    behaviour: Behaviour,
    calls: AtomicUsize,
}

impl Mock {
    fn new(name: &'static str, behaviour: Behaviour) -> Arc<Self> {
        Arc::new(Self {
            name,
            categories: vec!["general".into()],
            behaviour,
            calls: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl Engine for Mock {
    fn name(&self) -> &str {
        self.name
    }
    fn categories(&self) -> &[String] {
        &self.categories
    }
    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.behaviour {
            Behaviour::Fast => Ok(EngineResponse::with_results(vec![SearchResult::new(
                format!("https://example.com/{}", ctx.query.replace(' ', "-")),
                format!("{} result", ctx.query),
                "the content",
            )])),
            Behaviour::Slow => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(EngineResponse::default())
            }
            Behaviour::Failing => Err(EngineError::Http("connection refused".into())),
        }
    }
}

struct Instance {
    app: axum::Router,
    search: Arc<SearchService>,
    fast: Arc<Mock>,
    slow: Arc<Mock>,
    failing: Arc<Mock>,
}

fn instance() -> Instance {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).expect("settings"));
    let fast = Mock::new("fast", Behaviour::Fast);
    let slow = Mock::new("slow", Behaviour::Slow);
    let failing = Mock::new("failing", Behaviour::Failing);
    let mut engines = EngineRegistry::from_settings(&settings);
    for mock in [&fast, &slow, &failing] {
        engines.register(mock.clone());
    }
    let engines = Arc::new(engines);
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        search.clone(),
        build_templates().unwrap(),
        "test".into(),
    );
    Instance {
        app: router(Arc::new(state)),
        search,
        fast,
        slow,
        failing,
    }
}

/// GET `uri` as `client`: the status, the body and the time it took.
async fn get(
    app: axum::Router,
    (peer, headers): (&str, &[(&str, &str)]),
    uri: String,
) -> (String, StatusCode, String, Duration) {
    let mut request = Request::builder().uri(&uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let peer = SocketAddr::new(peer.parse().unwrap(), 40000);
    let request = request
        .extension(ConnectInfo(peer))
        .body(Body::empty())
        .unwrap();
    let started = Instant::now();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let elapsed = started.elapsed();
    (uri, status, String::from_utf8_lossy(&bytes).into(), elapsed)
}

/// The URI of request `i`: a quarter each of HTML and JSON searches (a new
/// query each, so no two share a run), suggestions and the start page.
fn uri(i: usize) -> String {
    match i % 4 {
        0 => format!("/search?q=load+{i}&engines=fast,slow,failing"),
        1 => format!("/search?q=load+{i}&engines=fast,slow,failing&format=json"),
        2 => format!("/autocompleter?q=!wi{}", i % 7),
        _ => "/".to_string(),
    }
}

/// Send `requests` requests of the wrapper, `concurrency` at a time, and
/// check every answer.
async fn load(requests: usize, concurrency: usize) {
    let instance = instance();
    let gate = Arc::new(Semaphore::new(concurrency));
    let mut tasks = tokio::task::JoinSet::new();
    let started = Instant::now();
    for i in 0..requests {
        let permit = gate.clone().acquire_owned().await.unwrap();
        let app = instance.app.clone();
        tasks.spawn(async move {
            let answer = get(app, WRAPPER, uri(i)).await;
            drop(permit);
            answer
        });
    }

    let mut slowest = Duration::ZERO;
    let mut suspended = 0;
    while let Some(joined) = tasks.join_next().await {
        // a panic in a handler is a failed join
        let (uri, status, body, elapsed) = joined.expect("a request panicked");
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        assert!(elapsed < TIMEOUT + MARGIN, "{uri} took {elapsed:?}");
        slowest = slowest.max(elapsed);
        if !uri.contains("format=json") {
            continue;
        }
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let unresponsive = json["unresponsive_engines"].as_array().unwrap();
        // the slow engine is cut off at its timeout, the failing one is
        // reported; both sit out their ban; the fast one always answers
        for (engine, error) in [("slow", "timeout"), ("failing", "http error")] {
            let reason = unresponsive
                .iter()
                .find(|status| status[0] == engine)
                .and_then(|status| status[1].as_str())
                .unwrap_or_else(|| panic!("{uri}: {unresponsive:?}"));
            assert!(
                reason == error || reason == format!("Suspended: {error}"),
                "{uri}: {reason}"
            );
            suspended += usize::from(reason.starts_with("Suspended"));
        }
        assert_eq!(json["results"][0]["engine"], "fast", "{uri}: {body}");
    }
    let wall = started.elapsed();
    eprintln!(
        "{requests} requests at {concurrency}: {wall:?}, the slowest {slowest:?}, \
         the slow engine asked {} times, the failing one {}",
        instance.slow.calls.load(Ordering::SeqCst),
        instance.failing.calls.load(Ordering::SeqCst)
    );

    // every search asked the fast engine; the others were suspended after
    // their failures and asked again when the ban ran out
    let searches = requests.div_ceil(4) + (requests + 2) / 4;
    assert_eq!(instance.fast.calls.load(Ordering::SeqCst), searches);
    for mock in [&instance.slow, &instance.failing] {
        let calls = mock.calls.load(Ordering::SeqCst);
        assert!(0 < calls && calls < searches, "{}: {calls}", mock.name);
    }
    assert!(suspended > 0);
    assert!(instance.search.stats.suspended("fast").is_none());
    // nothing outlives the requests
    assert_eq!(instance.search.in_flight(), 0);
    assert_eq!(instance.search.clicks.len(), 0);
    assert!(instance.search.stats.engines().len() <= 4);

    // the stats pages render with the failures
    for page in ["/stats", "/stats/errors"] {
        let (_, status, body, _) = get(instance.app.clone(), WRAPPER, page.into()).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert!(body.contains("failing"), "{page}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_hundred_requests_at_sixty_four_at_a_time() {
    load(500, 64).await;
}

/// The heavier variant: `cargo test -p sxn-web --test concurrency -- --ignored`
/// (below the 100 engine requests of `outgoing.pool_connections`: beyond
/// them the slow engine holds every permit and the others are cut off).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn five_thousand_requests_at_ninety_six_at_a_time() {
    load(5000, 96).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_on_the_lan_passes_the_bot_detection() {
    let instance = instance();
    for uri in [
        "/",
        "/search?q=hello&engines=fast",
        "/search?q=world&engines=fast",
        "/autocompleter?q=!wi",
    ] {
        let (uri, status, body, _) = get(instance.app.clone(), BROWSER, uri.into()).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
    // curl from the same address is a bot for the web interface (upstream)
    let curl = (BROWSER.0, WRAPPER.1);
    let (_, status, _, _) = get(instance.app.clone(), curl, "/search?q=x".into()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}
