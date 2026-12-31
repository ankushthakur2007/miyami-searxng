//! Integration tests of the network safety: the limiter, the address lists,
//! the response headers and the endpoints that fetch user supplied URLs.
//!
//! No test reaches the internet: the URLs that are fetched are refused
//! before a connection is made.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

/// An application with the limiter (2 requests per minute) and `server`
/// settings of its own.
fn build_app(server: &str) -> axum::Router {
    let yaml = format!(
        r#"
use_default_settings: false
server:
  port: 0
  limiter: true
  rate_limit: 2
  bot_filter: false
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

/// Send a request from `peer` with the given headers.
async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    peer: &str,
    headers: &[(&str, &str)],
    body: Body,
) -> Response {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let peer = SocketAddr::new(peer.parse().unwrap(), 4321);
    let request = builder.extension(ConnectInfo(peer)).body(body).unwrap();
    app.clone().oneshot(request).await.unwrap()
}

/// GET `uri` from `peer`, return the status.
async fn get(app: &axum::Router, uri: &str, peer: &str, headers: &[(&str, &str)]) -> StatusCode {
    send(app, "GET", uri, peer, headers, Body::empty())
        .await
        .status()
}

#[tokio::test]
async fn the_assets_and_the_health_check_are_not_limited() {
    let app = build_app("");
    for _ in 0..5 {
        for uri in [
            "/healthz",
            "/static/style.css",
            "/favicon.ico",
            "/robots.txt",
            "/opensearch.xml",
        ] {
            assert_eq!(
                get(&app, uri, "203.0.113.7", &[]).await,
                StatusCode::OK,
                "{uri}"
            );
        }
    }
    // the budget of the address is still there
    assert_eq!(
        get(&app, "/config", "203.0.113.7", &[]).await,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/config", "203.0.113.7", &[]).await,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/config", "203.0.113.7", &[]).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_forged_forwarded_for_does_not_get_a_new_budget() {
    let app = build_app("");
    // a client that is not a trusted proxy invents a new address per request
    for (forged, expected) in [
        ("1.1.1.1", StatusCode::OK),
        ("2.2.2.2", StatusCode::OK),
        ("3.3.3.3", StatusCode::TOO_MANY_REQUESTS),
    ] {
        let headers = [("x-forwarded-for", forged), ("x-real-ip", forged)];
        assert_eq!(
            get(&app, "/config", "203.0.113.7", &headers).await,
            expected
        );
    }
}

#[tokio::test]
async fn a_trusted_proxy_forwards_the_client_address() {
    let app = build_app("");
    // the local reverse proxy (trusted by default) serves many clients
    for client in ["1.1.1.1", "2.2.2.2", "3.3.3.3", "1.1.1.1", "2.2.2.2"] {
        let headers = [("x-forwarded-for", client)];
        assert_eq!(
            get(&app, "/config", "127.0.0.1", &headers).await,
            StatusCode::OK
        );
    }
    let headers = [("x-forwarded-for", "1.1.1.1")];
    assert_eq!(
        get(&app, "/config", "127.0.0.1", &headers).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn the_pass_and_block_lists() {
    let app =
        build_app("  pass_ip: ['172.16.0.0/12']\n  block_ip: ['198.51.100.0/24', '2001:db8::/32']");
    for _ in 0..5 {
        assert_eq!(
            get(&app, "/config", "172.18.0.3", &[]).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        get(&app, "/config", "198.51.100.20", &[]).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get(&app, "/config", "2001:db8::1", &[]).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get(&app, "/config", "203.0.113.7", &[]).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn every_response_has_the_security_headers() {
    let app = build_app("  default_http_headers:\n    X-Robots-Tag: noindex, nofollow");
    for _ in 0..2 {
        get(&app, "/config", "203.0.113.7", &[]).await;
    }
    // a normal answer and an answer of the limiter
    for expected in [StatusCode::OK, StatusCode::TOO_MANY_REQUESTS] {
        let peer = if expected == StatusCode::OK {
            "203.0.113.8"
        } else {
            "203.0.113.7"
        };
        let response = send(&app, "GET", "/config", peer, &[], Body::empty()).await;
        assert_eq!(response.status(), expected);
        let headers = response.headers();
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["x-frame-options"], "SAMEORIGIN");
        assert_eq!(headers["permissions-policy"], "interest-cohort=()");
        assert_eq!(headers["x-robots-tag"], "noindex, nofollow");
    }
}

#[tokio::test]
async fn the_static_files_are_cached() {
    let app = build_app("");
    let response = send(
        &app,
        "GET",
        "/static/app.js",
        "203.0.113.7",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.headers()["cache-control"], "public, max-age=86400");
    // the service worker must update itself
    let response = send(
        &app,
        "GET",
        "/static/sw.js",
        "203.0.113.7",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.headers()["cache-control"], "max-age=0");
}

#[tokio::test]
async fn a_click_is_a_small_post() {
    let app = build_app("  pass_ip: ['203.0.113.0/24']");
    let peer = "203.0.113.7";
    let uri = "/click?url=https%3A%2F%2Fexample.com%2Fa";
    assert_eq!(
        get(&app, uri, peer, &[]).await,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let response = send(&app, "POST", uri, peer, &[], Body::empty()).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    // the url in a form body
    let form = [("content-type", "application/x-www-form-urlencoded")];
    let body = Body::from("url=https%3A%2F%2Fexample.com%2Fb");
    let response = send(&app, "POST", "/click", peer, &form, body).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let body = Body::from(format!(
        "url=https%3A%2F%2Fexample.com%2F{}",
        "a".repeat(5000)
    ));
    let response = send(&app, "POST", "/click", peer, &form, body).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let response = send(
        &app,
        "POST",
        "/click?url=ftp://example.com/",
        peer,
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_image_proxy_needs_a_signature_when_the_secret_is_set() {
    let image = "http://127.0.0.1/image.png";
    let signed = sxn_web::routes::image_proxify("a real secret", image);
    let unsigned = format!("/image_proxy?url={}", urlencode(image));

    let app = build_app("  secret_key: 'a real secret'\n  pass_ip: ['203.0.113.0/24']");
    let peer = "203.0.113.7";
    assert_eq!(
        get(&app, &unsigned, peer, &[]).await,
        StatusCode::BAD_REQUEST
    );
    let forged = format!("{unsigned}&h={}", "0".repeat(64));
    assert_eq!(get(&app, &forged, peer, &[]).await, StatusCode::BAD_REQUEST);
    // the signature is right: the url is checked next (and refused, it is local)
    assert_eq!(get(&app, &signed, peer, &[]).await, StatusCode::FORBIDDEN);

    // with the placeholder secret the proxy works without a signature, but
    // never for a local address
    let app = build_app("  secret_key: 'ultrasecretkey'\n  pass_ip: ['203.0.113.0/24']");
    assert_eq!(get(&app, &unsigned, peer, &[]).await, StatusCode::FORBIDDEN);
    for url in [
        "http://169.254.169.254/latest/meta-data/",
        "http://[::ffff:127.0.0.1]/",
        "http://localhost/",
        "http://2130706433/",
    ] {
        let uri = format!("/image_proxy?url={}", urlencode(url));
        assert_eq!(
            get(&app, &uri, peer, &[]).await,
            StatusCode::FORBIDDEN,
            "{url}"
        );
    }
}

#[tokio::test]
async fn preview_and_feed_refuse_local_addresses() {
    let app = build_app("  pass_ip: ['203.0.113.0/24']");
    for endpoint in ["/preview", "/feed"] {
        for url in [
            "http://127.0.0.1:8080/",
            "http://10.0.0.1/",
            "http://localhost/",
        ] {
            let uri = format!("{endpoint}?url={}", urlencode(url));
            assert_eq!(
                get(&app, &uri, "203.0.113.7", &[]).await,
                StatusCode::FORBIDDEN,
                "{uri}"
            );
        }
    }
}

fn urlencode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}
