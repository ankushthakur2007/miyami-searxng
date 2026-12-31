//! Integration tests of the search pipeline: the parameter checks, the engine
//! suspension, the engines that find nothing, the deadline of a search, the
//! shared runs of identical searches, external bangs, the settings defaults
//! and the search operators.
//!
//! Mock engines (no network) are registered next to the configured ones.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::json;
use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{EngineRef, SafeSearch, SearchResult};
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchRequest, SearchService};
use tower::ServiceExt;

const SETTINGS: &str = r#"
use_default_settings: false
search:
  formats: [html, json]
server:
  port: 0
engines:
  - name: demo
    engine: demo_offline
    categories: [general]
"#;

/// What a mock engine answers.
#[derive(Clone, Copy)]
enum Answer {
    Results,
    Continuation,
    Nothing,
    NoResultsError,
    Captcha,
    Network,
}

/// A mock engine: it answers after `delay` and remembers what it was asked.
struct Mock {
    name: String,
    categories: Vec<String>,
    answer: Mutex<Answer>,
    delay: Duration,
    operators: bool,
    calls: AtomicUsize,
    seen: Mutex<Vec<(String, SafeSearch)>>,
}

impl Mock {
    fn new(name: &str, answer: Answer) -> Arc<Self> {
        Self::build(name, answer, Duration::ZERO, false)
    }

    fn build(name: &str, answer: Answer, delay: Duration, operators: bool) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_string(),
            categories: vec!["general".to_string()],
            answer: Mutex::new(answer),
            delay,
            operators,
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last_seen(&self) -> (String, SafeSearch) {
        self.seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("never asked")
    }

    fn answer(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }
}

#[async_trait]
impl Engine for Mock {
    fn name(&self) -> &str {
        &self.name
    }
    fn categories(&self) -> &[String] {
        &self.categories
    }
    fn supports_operators(&self) -> bool {
        self.operators
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap()
            .push((ctx.query.clone(), ctx.safesearch));
        tokio::time::sleep(self.delay).await;
        let answer = *self.answer.lock().unwrap();
        match answer {
            Answer::Results => Ok(EngineResponse::with_results(vec![SearchResult::new(
                format!("https://example.com/{}", self.name),
                format!("{} result", self.name),
                "the content",
            )])),
            Answer::Continuation => {
                let title = ctx.params.get("bookmark").map_or("first page", |value| {
                    assert_eq!(value, "a+b/c=&\"");
                    "continued page"
                });
                let mut response = EngineResponse::with_results(vec![SearchResult::new(
                    "https://example.com/cursor",
                    title,
                    "the content",
                )]);
                let next = if ctx.pageno == 1 {
                    "a+b/c=&\""
                } else {
                    "later+token"
                };
                response.engine_data.insert("bookmark".into(), next.into());
                Ok(response)
            }
            Answer::Nothing => Ok(EngineResponse::default()),
            Answer::NoResultsError => Err(EngineError::NoResults),
            Answer::Captcha => Err(EngineError::Captcha),
            Answer::Network => Err(EngineError::Http("connection refused".into())),
        }
    }
}

/// The search service with the mock engines.
fn service(settings: &str, mocks: &[Arc<Mock>]) -> Arc<SearchService> {
    let settings = Arc::new(Settings::from_yaml(settings).expect("settings"));
    let mut engines = EngineRegistry::from_settings(&settings);
    for mock in mocks {
        engines.register(mock.clone());
    }
    Arc::new(SearchService::new(settings, Arc::new(engines)).expect("search service"))
}

/// The application around a search service.
fn app(service: Arc<SearchService>) -> axum::Router {
    let state = AppState::new(
        service.settings.clone(),
        service.engines.clone(),
        service,
        build_templates().expect("templates"),
        "test".to_string(),
    );
    router(Arc::new(state))
}

/// Send a GET request: the status, the body and the redirect target.
async fn get(app: &axum::Router, uri: &str, cookie: Option<&str>) -> (StatusCode, String, String) {
    let mut request = Request::builder().uri(uri);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        String::from_utf8_lossy(&bytes).to_string(),
        location,
    )
}

/// A JSON search.
async fn search_json(app: &axum::Router, uri: &str) -> serde_json::Value {
    let (status, body, _) = get(app, uri, None).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).unwrap()
}

/// A search request for the service.
fn request(query: &str, engines: &[&str], timeout_limit: Option<f64>) -> SearchRequest {
    SearchRequest {
        query: query.to_string(),
        operator_query: query.to_string(),
        full_query: query.to_string(),
        raw_query: query.to_string(),
        engines: engines
            .iter()
            .map(|name| EngineRef::new(*name, "general"))
            .collect(),
        categories: vec!["general".to_string()],
        language: "auto".to_string(),
        locale: None,
        safesearch: SafeSearch::Off,
        pageno: 1,
        time_range: None,
        timeout_limit,
        engine_data: Default::default(),
        operators: Default::default(),
    }
}

#[tokio::test]
async fn pagination_round_trips_engine_continuation_data() {
    let cursor = Mock::new("cursor-engine", Answer::Continuation);
    let app = app(service(SETTINGS, &[cursor]));
    let (status, body, _) = get(
        &app,
        "/search?q=cursor&timeout_limit=2.5",
        Some("autocomplete="),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("first page"));
    let next = body
        .split("rel=\"next\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .replace("&amp;", "&");
    assert!(
        next.contains("engine_data-cursor-engine-bookmark=a%2Bb%2Fc%3D%26%22"),
        "{next}"
    );
    assert!(next.contains("timeout_limit=2.5"));
    let (status, body, _) = get(&app, &next, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("continued page"));
    let current = body
        .split("aria-current=\"page\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(
        current.contains("engine_data-cursor-engine-bookmark=a%2Bb%2Fc%3D%26%22"),
        "{current}"
    );
    assert!(current.contains("timeout_limit=2.5"), "{current}");
    let following = body
        .split("rel=\"next\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(
        following.contains("engine_data-cursor-engine-bookmark=later%2Btoken"),
        "{following}"
    );
    assert!(!following.contains("a%2Bb"), "{following}");
    let previous = body
        .split("rel=\"prev\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(!previous.contains("engine_data"));
    assert!(previous.contains("timeout_limit=2.5"));
}

#[tokio::test]
async fn failed_page_retry_keeps_incoming_cursor_and_timeout() {
    let cursor = Mock::new("cursor", Answer::Network);
    let app = app(service(SETTINGS, &[cursor]));
    let (status, body, _) = get(
        &app,
        "/search?q=%21cursor%20retry&pageno=2&timeout_limit=2.5&engine_data-cursor-bookmark=a%2Bb",
        Some("autocomplete="),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("No engine answered"), "{body}");
    let retry = body
        .split("class=\"button button--primary\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(
        retry.contains("engine_data-cursor-bookmark=a%2Bb"),
        "{retry}"
    );
    assert!(retry.contains("timeout_limit=2.5"), "{retry}");
    assert!(retry.contains("pageno=2"), "{retry}");
}

#[tokio::test]
async fn bad_numeric_parameters_are_refused_and_never_crash() {
    let slow = Mock::build("slow", Answer::Results, Duration::from_secs(5), false);
    let app = app(service(SETTINGS, &[slow]));
    for parameter in [
        "timeout_limit=nan",
        "timeout_limit=NaN",
        "timeout_limit=inf",
        "timeout_limit=-inf",
        "timeout_limit=-1",
        "timeout_limit=1e309",
        "timeout_limit=abc",
        "pageno=0",
        "pageno=-1",
        "pageno=1.5",
        "pageno=1001",
        "pageno=18446744073709551616",
        "pageno=99999999999999999999999999",
        "safesearch=3",
        "safesearch=-1",
        "safesearch=256",
        "time_range=decade",
    ] {
        for endpoint in ["/search?format=json&", "/search?", "/search-api?"] {
            let uri = format!("{endpoint}q=test&{parameter}");
            let (status, body, _) = get(&app, &uri, None).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(body.contains("Invalid value"), "{uri}: {body}");
        }
    }

    // valid (and empty) values are accepted
    for parameter in [
        "timeout_limit=1.5",
        "timeout_limit=",
        "timeout_limit=None",
        "pageno=2",
        "pageno=",
        "safesearch=2",
        "time_range=",
        "time_range=week",
    ] {
        let uri = format!("/search?format=json&q=test&engines=demo&{parameter}");
        let (status, body, _) = get(&app, &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }

    // a zero timeout is valid: the engine runs out of time at once
    let uri = "/search?format=json&q=test&engines=slow&timeout_limit=0";
    let json = search_json(&app, uri).await;
    assert_eq!(json["unresponsive_engines"], json!([["slow", "timeout"]]));
}

#[tokio::test]
async fn the_pages_beyond_max_page_ask_no_engine() {
    let settings = SETTINGS.replace("  formats:", "  max_page: 3\n  formats:");
    let mock = Mock::new("web", Answer::Results);
    let app = app(service(&settings, std::slice::from_ref(&mock)));

    let json = search_json(&app, "/search?format=json&q=x&engines=web&pageno=3").await;
    assert_eq!(json["number_of_results"], 1);
    let json = search_json(&app, "/search?format=json&q=x&engines=web&pageno=4").await;
    assert_eq!(json["number_of_results"], 0);
    assert_eq!(mock.calls(), 1);
}

#[tokio::test]
async fn a_blocked_engine_is_suspended_and_not_called() {
    let blocked = Mock::new("blocked", Answer::Captcha);
    let fine = Mock::new("fine", Answer::Results);
    let app = app(service(SETTINGS, &[blocked.clone(), fine.clone()]));
    let uri = "/search?format=json&q=x&engines=blocked,fine";

    let json = search_json(&app, uri).await;
    assert_eq!(
        json["unresponsive_engines"],
        json!([["blocked", "captcha"]])
    );

    // upstream wording: "Suspended: <reason>", the engine is not called
    let json = search_json(&app, uri).await;
    assert_eq!(
        json["unresponsive_engines"],
        json!([["blocked", "Suspended: captcha"]])
    );
    assert_eq!(json["number_of_results"], 1);
    assert_eq!((blocked.calls(), fine.calls()), (1, 2));

    let (_, body, _) = get(&app, "/stats/errors", None).await;
    // upstream's msgid of the error ("CAPTCHA"), the JSON keeps the id
    assert!(body.contains("Suspended (CAPTCHA)"), "{body}");
    assert!(body.contains(r#"<tr id="engine-blocked">"#), "{body}");

    // the stats mark the engine and link to its row of the errors page
    let (_, body, _) = get(&app, "/stats", None).await;
    assert!(
        body.contains(r#"href="/stats/errors#engine-blocked">blocked</a>"#),
        "{body}"
    );
}

#[tokio::test]
async fn a_network_error_suspends_for_ban_time_on_fail_and_a_success_resumes() {
    let settings = SETTINGS.replace(
        "  formats:",
        "  ban_time_on_fail: 1\n  max_ban_time_on_fail: 120\n  formats:",
    );
    let flaky = Mock::new("flaky", Answer::Network);
    let service = service(&settings, std::slice::from_ref(&flaky));
    let app = app(service.clone());
    let uri = "/search?format=json&q=x&engines=flaky";

    let json = search_json(&app, uri).await;
    assert_eq!(
        json["unresponsive_engines"],
        json!([["flaky", "http error"]])
    );
    let json = search_json(&app, uri).await;
    assert_eq!(
        json["unresponsive_engines"],
        json!([["flaky", "Suspended: http error"]])
    );
    assert_eq!(flaky.calls(), 1);

    // after the ban the engine is asked again; its success ends the suspension
    tokio::time::sleep(Duration::from_millis(1100)).await;
    flaky.answer(Answer::Results);
    let json = search_json(&app, uri).await;
    assert_eq!(json["unresponsive_engines"], json!([]));
    assert_eq!(json["number_of_results"], 1);
    assert_eq!(flaky.calls(), 2);
    let stats = service.stats.engines();
    assert_eq!(stats[0].continuous_errors, 0);
    assert_eq!(stats[0].suspended, None);
}

#[tokio::test]
async fn engines_that_find_nothing_show_up_in_the_stats() {
    let silent = Mock::new("silent", Answer::Nothing);
    let app = app(service(SETTINGS, std::slice::from_ref(&silent)));
    let uri = "/search?format=json&q=x&engines=silent";

    for answer in [Answer::Nothing, Answer::NoResultsError] {
        silent.answer(answer);
        let json = search_json(&app, uri).await;
        // nothing found is still a success, also when the engine says so
        assert_eq!(json["unresponsive_engines"], json!([]));
    }
    let (_, body, _) = get(&app, "/stats/errors", None).await;
    assert!(!body.contains("silent"), "listed too early: {body}");

    search_json(&app, uri).await;
    let (_, body, _) = get(&app, "/stats/errors", None).await;
    assert!(body.contains("silent"), "{body}");
    let (_, body, _) = get(&app, "/stats", None).await;
    assert!(body.contains("3 in a row"), "{body}");
    let (_, body, _) = get(&app, "/metrics", None).await;
    assert!(
        body.contains("searxng_engine_empty_total{engine=\"silent\"} 3"),
        "{body}"
    );
}

#[tokio::test]
async fn the_deadline_keeps_the_results_of_the_fast_engines() {
    let settings = SETTINGS.replace("server:", "outgoing:\n  request_timeout: 0.5\nserver:");
    let fast = Mock::new("fast", Answer::Results);
    let slow = Mock::build("slow", Answer::Results, Duration::from_secs(5), false);
    let service = service(&settings, &[fast.clone(), slow.clone()]);

    let started = Instant::now();
    let outcome = service.search(&request("x", &["fast", "slow"], None)).await;
    assert!(started.elapsed() < Duration::from_millis(1500));
    assert_eq!(outcome.response.results.len(), 1);
    assert_eq!(outcome.response.results[0].engine, "fast");
    let failed: Vec<_> = outcome.response.unresponsive_engines.iter().collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(
        (failed[0].name.as_str(), failed[0].error.as_deref()),
        ("slow", Some("timeout"))
    );
    // its own timeout ran out: suspended like upstream
    assert_eq!(service.stats.suspended("slow").as_deref(), Some("timeout"));
}

#[tokio::test]
async fn a_timeout_the_user_asked_for_does_not_suspend() {
    let slow = Mock::build("slow", Answer::Results, Duration::from_secs(5), false);
    let service = service(SETTINGS, std::slice::from_ref(&slow));

    let started = Instant::now();
    let outcome = service.search(&request("x", &["slow"], Some(0.3))).await;
    assert!(started.elapsed() < Duration::from_millis(1200));
    assert_eq!(outcome.response.unresponsive_engines.len(), 1);
    assert_eq!(service.stats.suspended("slow"), None);
    service.search(&request("x", &["slow"], Some(0.3))).await;
    assert_eq!(slow.calls(), 2);
}

#[tokio::test]
async fn the_wait_for_a_permit_counts_against_the_deadline() {
    // 4 permits (the minimum), 8 slow engines and a timeout of 0.5s: without
    // the shared deadline the second half would only start after 0.5s
    let settings = SETTINGS.replace(
        "server:",
        "outgoing:\n  request_timeout: 0.5\n  pool_connections: 1\nserver:",
    );
    let names: Vec<String> = (0..8).map(|index| format!("slow{index}")).collect();
    let mocks: Vec<Arc<Mock>> = names
        .iter()
        .map(|name| Mock::build(name, Answer::Results, Duration::from_secs(5), false))
        .collect();
    let service = service(&settings, &mocks);
    assert_eq!(service.max_concurrent, 4);

    let engines: Vec<&str> = names.iter().map(String::as_str).collect();
    let started = Instant::now();
    let outcome = service.search(&request("x", &engines, None)).await;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_millis(850), "{elapsed:?}");
    assert_eq!(outcome.response.unresponsive_engines.len(), 8);
    // only the engines that had their whole time are to blame for the timeout
    let suspended = names
        .iter()
        .filter(|name| service.stats.suspended(name).is_some())
        .count();
    assert_eq!(suspended, 4);
}

#[tokio::test]
async fn identical_searches_at_the_same_time_share_one_run() {
    let slow = Mock::build("slow", Answer::Results, Duration::from_millis(300), false);
    let service = service(SETTINGS, std::slice::from_ref(&slow));

    let mut searches = tokio::task::JoinSet::new();
    for _ in 0..5 {
        let service = service.clone();
        searches.spawn(async move { service.search(&request("x", &["slow"], None)).await });
    }
    while let Some(outcome) = searches.join_next().await {
        assert_eq!(outcome.unwrap().response.results.len(), 1);
    }
    assert_eq!(slow.calls(), 1);

    // the outcome is not kept: a later search asks the engine again, and so
    // does another query
    let (again, other) = (request("x", &["slow"], None), request("y", &["slow"], None));
    let (_, other) = tokio::join!(service.search(&again), service.search(&other));
    assert_eq!(other.response.results.len(), 1);
    assert_eq!(slow.calls(), 3);
    // the statistics count the engine calls, not the users
    assert_eq!(service.stats.engines()[0].success, 3);
}

#[tokio::test]
async fn an_external_bang_redirects_before_any_engine_is_asked() {
    let web = Mock::new("web", Answer::Results);
    let app = app(service(SETTINGS, std::slice::from_ref(&web)));

    let (status, _, location) = get(&app, "/search?q=%21%21gh+rust+site%3Agithub.com", None).await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(
        location,
        "https://github.com/search?utf8=%E2%9C%93&q=rust+site%3Agithub.com"
    );
    // a definition with non-ASCII characters is percent-encoded
    let (status, _, location) = get(&app, "/search?q=x+%21%21ghc", None).await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(
        location,
        "https://github.com/search?utf8=%E2%9C%93&q=x&type=Code"
    );
    // a bang without a query goes to the home page of the site
    let (_, _, location) = get(&app, "/search?q=%21%21g.de", None).await;
    assert_eq!(location, "https://www.google.de");
    assert_eq!(web.calls(), 0);
}

#[tokio::test]
async fn the_settings_defaults_apply_to_users_without_a_cookie() {
    let settings = SETTINGS
        .replace("  formats:", "  safe_search: 2\n  formats:")
        .replace("  port: 0", "  port: 0\n  method: POST")
        + "ui:\n  results_on_new_tab: true\n  query_in_title: true\n";
    let web = Mock::new("web", Answer::Results);
    let app = app(service(&settings, std::slice::from_ref(&web)));

    let (status, body, _) = get(&app, "/search?q=needle&engines=web", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(web.last_seen().1, SafeSearch::Strict);
    assert!(body.contains("target=\"_blank\""), "results_on_new_tab");
    assert!(body.contains("<title>needle"), "query_in_title");
    assert!(body.contains("method=\"post\""), "server.method");

    // the parameter and the cookie of the user win
    get(&app, "/search?q=needle&engines=web&safesearch=0", None).await;
    assert_eq!(web.last_seen().1, SafeSearch::Off);
    let cookie = "searxng-preferences=%7B%22safesearch%22%3A1%7D";
    get(&app, "/search?q=needle&engines=web", Some(cookie)).await;
    assert_eq!(web.last_seen().1, SafeSearch::Moderate);
}

#[tokio::test]
async fn the_engines_that_know_the_operators_get_them() {
    let web = Mock::build("web", Answer::Results, Duration::ZERO, true);
    let plain = Mock::new("plain", Answer::Results);
    let app = app(service(SETTINGS, &[web.clone(), plain.clone()]));

    let uri = "/search?format=json&engines=web,plain&q=rust+site%3Aexample.com+%22the+content%22+before%3A2030-01-01";
    let json = search_json(&app, uri).await;
    assert_eq!(web.last_seen().0, "rust site:example.com \"the content\"");
    assert_eq!(plain.last_seen().0, "rust");
    // both results match the operators
    assert_eq!(json["number_of_results"], 2);

    // the results are still filtered
    let uri = "/search?format=json&engines=web,plain&q=rust+site%3Aother.org";
    let json = search_json(&app, uri).await;
    assert_eq!(json["number_of_results"], 0);

    // a query of operators only: the plain engine has nothing to search
    let calls = plain.calls();
    search_json(
        &app,
        "/search?format=json&engines=web,plain&q=site%3Aexample.com",
    )
    .await;
    assert_eq!(web.last_seen().0, "site:example.com");
    assert_eq!(plain.calls(), calls);
}
