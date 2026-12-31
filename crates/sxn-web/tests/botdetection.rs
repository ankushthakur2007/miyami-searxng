//! upstream's bot detection: the header probes, the windows of `ip_limit`,
//! the `link_token` of a real browser, the counters in memory without
//! valkey, and what the limiter answers a browser and an API client.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::botdetection::{self, Botdetection, Verdict};
use sxn_web::limiter::RateLimiter;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";

/// The headers of a browser.
const BROWSER: &[(&str, &str)] = &[
    ("user-agent", FIREFOX),
    ("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
    ("accept-encoding", "gzip, deflate, br"),
    ("accept-language", "en-US,en;q=0.5"),
];

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
}

fn too_many(verdict: Option<Verdict>) -> bool {
    matches!(verdict, Some(Verdict::TooMany(_)))
}

#[test]
fn http_accept_wants_html() {
    for accept in ["text/html", "text/html,*/*;q=0.8", "*/*", "text/*;q=0.9"] {
        assert_eq!(
            botdetection::http_accept(&headers(&[("accept", accept)])),
            None,
            "{accept}"
        );
    }
    assert!(too_many(botdetection::http_accept(&headers(&[(
        "accept",
        "application/json"
    )]))));
    assert!(too_many(botdetection::http_accept(&headers(&[]))));
}

#[test]
fn http_accept_encoding_wants_gzip_or_deflate() {
    let probe = |value| botdetection::http_accept_encoding(&headers(&[("accept-encoding", value)]));
    assert_eq!(probe("gzip, deflate, br"), None);
    assert_eq!(probe("deflate"), None);
    assert!(too_many(probe("br")));
    // like upstream an item with a quality is not "gzip"
    assert!(too_many(probe("gzip;q=1.0")));
    assert!(too_many(botdetection::http_accept_encoding(&headers(&[]))));
}

#[test]
fn http_accept_language_must_be_sent() {
    let probe = |value| botdetection::http_accept_language(&headers(&[("accept-language", value)]));
    assert_eq!(probe("de-DE,de;q=0.9"), None);
    assert!(too_many(probe(" ")));
    assert!(too_many(botdetection::http_accept_language(&headers(&[]))));
}

#[test]
fn http_connection_close_is_a_bot() {
    let probe = |value| botdetection::http_connection(&headers(&[("connection", value)]));
    assert!(too_many(probe("close")));
    assert_eq!(probe("keep-alive"), None);
    assert_eq!(botdetection::http_connection(&headers(&[])), None);
}

#[test]
fn http_user_agent_knows_the_bots() {
    let probe = |value| botdetection::http_user_agent(&headers(&[("user-agent", value)]));
    for bot in [
        "curl/8.5.0",
        "Wget/1.21",
        "python-requests/2.31",
        "Go-http-client/2.0",
        "Googlebot/2.1",
        "Mozilla/5.0 (compatible; PetalBot;+https://webmaster.petalsearch.com/site/petalbot)",
        "Mozilla/5.0 (compatible; Farside/0.1.0; +https://farside.link)",
    ] {
        assert!(too_many(probe(bot)), "{bot}");
    }
    assert_eq!(probe(FIREFOX), None);
    // like Python's re.match only the start counts
    assert_eq!(
        probe("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)"),
        None
    );
    // no user agent is "unknown"
    assert!(too_many(botdetection::http_user_agent(&headers(&[]))));
}

#[test]
fn http_sec_fetch_checks_the_browsers_that_send_it() {
    let chrome = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
    let probe = |agent, mode, secure| {
        botdetection::http_sec_fetch(
            &headers(&[("user-agent", agent), ("sec-fetch-mode", mode)]),
            secure,
        )
    };
    assert_eq!(probe(chrome, "navigate", true), None);
    assert_eq!(probe(chrome, "cors", true), None);
    assert!(matches!(
        probe(chrome, "no-cors", true),
        Some(Verdict::Redirect(_))
    ));
    assert!(matches!(
        probe(FIREFOX, "", true),
        Some(Verdict::Redirect(_))
    ));
    // not over plain HTTP, not for old browsers
    assert_eq!(probe(chrome, "no-cors", false), None);
    let old_firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:78.0) Gecko/20100101 Firefox/78.0";
    assert_eq!(probe(old_firefox, "", true), None);
    let safari_16_3 = "Mozilla/5.0 (Macintosh) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.3 Safari/605.1.15";
    assert_eq!(probe(safari_16_3, "", true), None);
    let safari_17 = "Mozilla/5.0 (Macintosh) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
    assert!(probe(safari_17, "", true).is_some());
}

#[tokio::test]
async fn ip_limit_has_a_burst_window_and_an_api_window() {
    let bots = Botdetection::new("secret", false, None);
    let browser = headers(BROWSER);
    for _ in 0..botdetection::BURST_MAX {
        assert_eq!(bots.ip_limit("1.2.3.4", false, &browser).await, None);
    }
    assert_eq!(
        bots.ip_limit("1.2.3.4", false, &browser).await,
        Some(Verdict::TooMany(
            "too many request in BURST_WINDOW (BURST_MAX)"
        ))
    );
    // another network has its own windows
    assert_eq!(bots.ip_limit("5.6.7.8", false, &browser).await, None);

    // format != html: API_MAX requests an hour
    for _ in 0..botdetection::API_MAX {
        assert_eq!(bots.ip_limit("9.9.9.9", true, &browser).await, None);
    }
    assert_eq!(
        bots.ip_limit("9.9.9.9", true, &browser).await,
        Some(Verdict::TooMany("too many request in API_WINDOW"))
    );
}

#[tokio::test]
async fn the_long_window_counts_every_request() {
    let bots = Botdetection::new("secret", false, None);
    let window = botdetection::LONG_WINDOW;
    let max = botdetection::LONG_MAX;
    for count in 1..=max {
        assert_eq!(bots.incr_sliding_window("long", window, max).await, count);
    }
    // the first one over the limit
    assert_eq!(bots.incr_sliding_window("long", window, max).await, max + 1);
}

#[tokio::test]
async fn the_link_token_marks_a_browser() {
    let token = botdetection::link_token("secret");
    assert_eq!(token.len(), 16);
    assert!(botdetection::token_is_valid("secret", &token));
    assert!(!botdetection::token_is_valid("another secret", &token));
    assert!(!botdetection::token_is_valid("secret", "12345678"));

    let bots = Botdetection::new("secret", true, None);
    let browser = headers(BROWSER);
    // without a ping the client is suspicious: two requests in the burst
    // window, then 429, then (SUSPICIOUS_IP_MAX) back to the start page
    assert!(bots.is_suspicious("1.2.3.4", &browser).await);
    assert_eq!(bots.ip_limit("1.2.3.4", false, &browser).await, None);
    assert_eq!(bots.ip_limit("1.2.3.4", false, &browser).await, None);
    assert!(too_many(bots.ip_limit("1.2.3.4", false, &browser).await));
    assert!(matches!(
        bots.ip_limit("1.2.3.4", false, &browser).await,
        Some(Verdict::Redirect(_))
    ));

    // a wrong token is no ping, the token of the page is
    bots.ping("1.2.3.4", &browser, "wrong").await;
    assert!(bots.is_suspicious("1.2.3.4", &browser).await);
    bots.ping("1.2.3.4", &browser, &token).await;
    assert!(!bots.is_suspicious("1.2.3.4", &browser).await);
    for _ in 0..30 {
        assert_eq!(bots.ip_limit("1.2.3.4", false, &browser).await, None);
    }
    // the ping belongs to this browser: another one in the network has none
    let other = headers(&[("user-agent", "Other/1.0"), ("accept-language", "de")]);
    assert!(bots.is_suspicious("1.2.3.4", &other).await);
    assert!(bots.is_suspicious("5.6.7.8", &browser).await);
}

#[tokio::test]
async fn without_valkey_the_counters_live_in_memory() {
    for url in [None, Some(""), Some("not a url")] {
        assert_eq!(
            Botdetection::new("secret", false, url).backend(),
            "memory",
            "{url:?}"
        );
    }
    let settings = Settings::from_yaml("use_default_settings: false\nvalkey:\n  url: false\n")
        .expect("settings");
    assert_eq!(
        RateLimiter::from_settings(&settings).bots.backend(),
        "memory"
    );

    // a valkey that cannot be reached refuses nothing
    let bots = Botdetection::new("secret", true, Some("valkey://127.0.0.1:1/0"));
    assert_eq!(bots.backend(), "valkey");
    let browser = headers(BROWSER);
    for _ in 0..20 {
        assert_eq!(bots.ip_limit("1.2.3.4", false, &browser).await, None);
    }
}

/// An application with `server` settings of its own.
fn build_app(server: &str) -> axum::Router {
    let yaml = format!(
        r#"
use_default_settings: false
search:
  formats: [html, json]
server:
  port: 0
  secret_key: "a real secret"
{server}
engines:
  - name: demo
    engine: demo_offline
    categories: [general]
"#
    );
    let settings = Arc::new(Settings::from_yaml(&yaml).expect("settings"));
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search =
        Arc::new(SearchService::new(settings.clone(), engines.clone()).expect("search service"));
    let templates = build_templates().expect("templates");
    router(Arc::new(AppState::new(
        settings,
        engines,
        search,
        templates,
        "test".to_string(),
    )))
}

struct Answer {
    status: StatusCode,
    content_type: String,
    body: String,
}

async fn get(app: &axum::Router, uri: &str, pairs: &[(&str, &str)]) -> Answer {
    let mut builder = Request::builder().uri(uri);
    for (name, value) in pairs {
        builder = builder.header(*name, *value);
    }
    let peer = SocketAddr::new("203.0.113.7".parse().unwrap(), 4321);
    let request = builder
        .extension(ConnectInfo(peer))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        content_type,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

#[tokio::test]
async fn the_limiter_runs_the_probes() {
    let app = build_app("  limiter: true\n");
    assert_eq!(
        get(&app, "/search?q=test", BROWSER).await.status,
        StatusCode::OK
    );

    // a browser that is limited gets a page, an API client JSON
    let curl = get(
        &app,
        "/search?q=test",
        &[("user-agent", "curl/8.5.0"), ("accept", "text/html")],
    )
    .await;
    assert_eq!(curl.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(curl.content_type.starts_with("text/html"));
    assert!(curl.body.contains("<!DOCTYPE html>"));
    // the page follows the theme of the device and tells how long to wait
    assert!(curl.body.contains(r#"data-theme="auto""#));
    assert!(curl.body.contains("Try again in <strong>"));
    assert!(curl.body.contains(r#"<html lang="en" data-theme"#));
    // in the language of the browser, or of the preference
    for (header, html, text) in [
        (
            ("accept-language", "de-DE,de;q=0.9"),
            r#"<html lang="de" data-theme"#,
            "Versuchen Sie es in <strong>",
        ),
        (
            ("cookie", "locale=ar"),
            r#"<html lang="ar" dir="rtl""#,
            "الكثير من الطلبات",
        ),
    ] {
        let request = [
            ("user-agent", "curl/8.5.0"),
            ("accept", "text/html"),
            header,
        ];
        let limited = get(&app, "/search?q=test", &request).await;
        assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(limited.body.contains(html), "{}", limited.body);
        assert!(limited.body.contains(text), "{}", limited.body);
    }
    let curl = get(
        &app,
        "/search?q=test&format=json",
        &[("user-agent", "curl/8.5.0")],
    )
    .await;
    assert_eq!(curl.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(curl.content_type.starts_with("application/json"));

    // the headers of /search: no Accept-Language
    let partial = &BROWSER[..3];
    assert_eq!(
        get(&app, "/search?q=test", partial).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    // the other pages only check the user agent
    assert_eq!(
        get(&app, "/preferences", partial).await.status,
        StatusCode::OK
    );
    // without the CSS token of a public instance
    assert!(!get(&app, "/", BROWSER).await.body.contains("/client"));
}

#[tokio::test]
async fn without_the_limiter_there_is_no_bot_detection() {
    let app = build_app("  limiter: false\n");
    let curl = get(&app, "/search?q=test", &[("user-agent", "curl/8.5.0")]).await;
    assert_eq!(curl.status, StatusCode::OK);
    assert!(!get(&app, "/", BROWSER).await.body.contains("/client"));
}

#[tokio::test]
async fn a_public_instance_has_the_limiter_and_the_link_token() {
    // upstream: public_instance switches the limiter on
    let app = build_app("  limiter: false\n  public_instance: true\n");
    let page = get(&app, "/", BROWSER).await.body;
    let token = botdetection::link_token("a real secret");
    let link = format!("/client{token}.css");
    assert!(page.contains(&link), "{page}");

    // a client that did not load the CSS is suspicious
    assert_eq!(
        get(&app, "/search?q=test", BROWSER).await.status,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/search?q=test", BROWSER).await.status,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/search?q=test", BROWSER).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    // the browser loads the CSS of the page: it searches again
    let css = get(&app, &link, BROWSER).await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(css.content_type.starts_with("text/css"));
    for _ in 0..5 {
        assert_eq!(
            get(&app, "/search?q=test", BROWSER).await.status,
            StatusCode::OK
        );
    }
}
