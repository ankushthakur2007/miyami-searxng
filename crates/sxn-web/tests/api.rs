//! Integration tests of the HTTP API.
//!
//! The tests use the `demo_offline` engine so that they do not need any
//! network access.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

const TEST_SETTINGS: &str = r#"
use_default_settings: false
general:
  instance_name: "test instance"
search:
  formats: [html, json, csv, rss]
  plugins: [calculator, unit_converter]
server:
  port: 0
engines:
  - name: demo
    engine: demo_offline
    shortcut: dm
    categories: [general]
  - name: other demo
    engine: demo_offline
    categories: [general, images]
  - name: plain results
    engine: demo_results
    categories: [general, images, videos]
"#;

/// Build the application used by the tests.
fn build_app() -> axum::Router {
    build_app_with_settings(TEST_SETTINGS)
}

fn build_app_with_settings(yaml: &str) -> axum::Router {
    let settings = Arc::new(Settings::from_yaml(yaml).expect("settings"));
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search =
        Arc::new(SearchService::new(settings.clone(), engines.clone()).expect("search service"));
    let templates = build_templates().expect("templates");
    let state = Arc::new(AppState::new(
        settings,
        engines,
        search,
        templates,
        "test".to_string(),
    ));
    router(state)
}

/// Build an application with the limiter and an api key.
fn build_app_with_key(key: &str, quota: u32) -> axum::Router {
    let settings = format!(
        r#"
use_default_settings: false
general:
  instance_name: "test instance"
server:
  port: 0
  limiter: true
  rate_limit: 2
  bot_filter: false
  api_keys:
    - name: the test
      key: "{key}"
      quota: {quota}
engines:
  - name: demo
    engine: demo_offline
    categories: [general]
"#
    );
    let settings = Arc::new(Settings::from_yaml(&settings).expect("settings"));
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search =
        Arc::new(SearchService::new(settings.clone(), engines.clone()).expect("search service"));
    let templates = build_templates().expect("templates");
    let state = Arc::new(AppState::new(
        settings,
        engines,
        search,
        templates,
        "test".to_string(),
    ));
    router(state)
}

/// Send a request with a header and return the status and the body.
async fn request_with(
    app: axum::Router,
    uri: &str,
    header: (&str, &str),
) -> (StatusCode, String, String) {
    let response = app
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(header.0, header.1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        content_type,
        String::from_utf8_lossy(&bytes).to_string(),
    )
}

/// Send a request and return the status and the body.
async fn request(app: axum::Router, uri: &str) -> (StatusCode, String, String) {
    let response = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        content_type,
        String::from_utf8_lossy(&bytes).to_string(),
    )
}

#[tokio::test]
async fn index_page_is_rendered() {
    let (status, content_type, body) = request(build_app(), "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    assert!(body.contains("<form"));
    assert!(body.contains("test instance"));
}

#[tokio::test]
async fn healthz_reports_the_engine_count() {
    let (status, content_type, body) = request(build_app(), "/healthz").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("application/json"));
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["status"], "ok");
    assert_eq!(value["engines"], 3);
}

#[tokio::test]
async fn config_lists_the_engines() {
    let (status, _, body) = request(build_app(), "/config").await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["instance_name"], "test instance");
    let engines = value["engines"].as_array().unwrap();
    assert_eq!(engines.len(), 3);
}

#[tokio::test]
async fn json_output_has_the_upstream_fields() {
    let (status, content_type, body) = request(build_app(), "/search?q=2%2B2&format=json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("application/json"));

    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    for key in [
        "query",
        "number_of_results",
        "results",
        "answers",
        "corrections",
        "infoboxes",
        "suggestions",
        "unresponsive_engines",
    ] {
        assert!(value.get(key).is_some(), "missing key {key}");
    }
    // the calculator plugin answers "2+2"
    let answers = value["answers"].as_array().unwrap();
    assert!(
        answers
            .iter()
            .any(|answer| answer["answer"] == "2+2 = 4" && answer["engine"] == "plugin: calculator"),
        "the calculator plugin did not answer: {answers:?}"
    );
}

#[tokio::test]
async fn csv_output_has_the_upstream_header() {
    let (status, content_type, body) = request(build_app(), "/search?q=test&format=csv").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/csv"));
    assert!(body.starts_with("title,url,content,host,engine,score,type\n"));
}

#[tokio::test]
async fn rss_output_is_xml() {
    let (status, content_type, body) = request(build_app(), "/search?q=test&format=rss").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("xml"));
    assert!(body.starts_with("<?xml"));
    assert!(body.contains("<rss"));
}

#[tokio::test]
async fn html_output_lists_the_results() {
    let (status, content_type, body) = request(build_app(), "/search?q=test").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    assert!(body.contains("demo answer for test"));
}

#[tokio::test]
async fn unknown_route_returns_404() {
    let (status, _, _) = request(build_app(), "/does-not-exist").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn preferences_page_is_rendered() {
    let (status, _, body) = request(build_app(), "/preferences").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Preferences"));
}

#[tokio::test]
async fn stats_are_rendered() {
    let (status, _, body) = request(build_app(), "/stats").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Statistics"));
}

#[tokio::test]
async fn robots_and_opensearch_are_served() {
    let (status, content_type, body) = request(build_app(), "/robots.txt").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/plain"));
    assert!(body.contains("User-agent"));

    let (status, _, body) = request(build_app(), "/opensearch.xml").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("OpenSearchDescription"));
}

#[tokio::test]
async fn manifest_is_json() {
    let (status, content_type, body) = request(build_app(), "/manifest.json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("manifest+json"));
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["short_name"], "test instance");
}

#[tokio::test]
async fn bang_selects_a_single_engine() {
    let (status, _, body) = request(build_app(), "/search?q=!dm+test&format=json").await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    // only the selected engine answered (the other demo engine stayed silent)
    let answers = value["answers"].as_array().unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["engine"], "demo");
}

#[tokio::test]
async fn missing_query_is_an_error_for_json() {
    let (status, _, body) = request(build_app(), "/search?format=json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("No query"));
}

#[tokio::test]
async fn app_js_is_served() {
    let (status, content_type, body) = request(build_app(), "/static/app.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("javascript"));
    assert!(body.contains("data-theme-toggle"));
}

#[tokio::test]
async fn static_files_are_served() {
    let (status, content_type, body) = request(build_app(), "/static/style.css").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/css"));
    assert!(body.contains(".searchbar"));
}

#[tokio::test]
async fn metrics_are_exposed_in_the_prometheus_format() {
    let (status, content_type, body) = request(build_app(), "/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/plain"));
    assert!(body.contains("searxng_searches_total"));
    assert!(body.contains("searxng_uptime_seconds"));
    assert!(body.contains("searxng_engines 3"));
}

#[tokio::test]
async fn metrics_follow_explicit_settings() {
    for setting in [
        "enable_metrics: false",
        "open_metrics: ''",
        "open_metrics: false",
    ] {
        let yaml = TEST_SETTINGS.replace("general:\n", &format!("general:\n  {setting}\n"));
        let (status, _, _) = request(build_app_with_settings(&yaml), "/metrics").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{setting}");
    }
    let yaml = TEST_SETTINGS.replace(
        "general:\n",
        "general:\n  open_metrics: 'metrics:password'\n",
    );
    let app = build_app_with_settings(&yaml);
    let (status, _, _) = request(app.clone(), "/metrics").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) =
        request_with(app.clone(), "/metrics", ("authorization", "Basic invalid")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, body) = request_with(
        app,
        "/metrics",
        ("authorization", "Basic cmVhZGVyOm1ldHJpY3M6cGFzc3dvcmQ="),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("searxng_searches_total"));
}

#[tokio::test]
async fn an_explicit_engine_list_replaces_the_categories() {
    // only the selected engine answers (the demo engine of the "other demo"
    // instance must stay silent)
    let (status, _, body) = request(build_app(), "/search?q=test&engines=demo&format=json").await;
    assert_eq!(status, StatusCode::OK);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    let answers = value["answers"].as_array().unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["engine"], "demo");
}

#[tokio::test]
async fn the_images_category_uses_the_gallery() {
    let (status, content_type, body) =
        request(build_app(), "/search?q=test&categories=images").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    // the gallery is used for the image category (the demo engine returns no
    // images, so the empty state is rendered)
    assert!(
        body.contains("gallery") || body.contains("No images"),
        "the image gallery is missing"
    );
}

#[tokio::test]
async fn the_videos_category_uses_the_video_grid() {
    let (status, _, body) = request(build_app(), "/search?q=test&categories=videos").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("data-videos") || body.contains("No videos"),
        "the video grid is missing"
    );
}

#[tokio::test]
async fn results_without_image_fields_are_rendered() {
    // a result without img_src / thumbnail / iframe_src / metadata must not
    // break the gallery and the video grid
    for category in ["images", "videos", "general"] {
        let (status, _, body) = request(
            build_app(),
            &format!("/search?q=test&categories={category}&engines=plain%20results"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the {category} page failed: {body}");
        assert!(
            !body.contains("Failed to render"),
            "the {category} page failed"
        );
    }
}

/// POST the preferences form, return the cookies that are set.
async fn save_preferences(body: &'static str) -> Vec<String> {
    let response = build_app()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/preferences")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookies = response.headers().get_all("set-cookie").iter();
    cookies
        .filter_map(|value| value.to_str().ok()?.split(';').next().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn an_engine_can_be_switched_off_and_on_again() {
    // the form sends "off" for an unchecked box (a hidden field) and "on" for a
    // checked one; an engine is switched in a category (upstream `name__category`)
    let cookies = save_preferences("save=1&category_general=on&engine_demo__general=off").await;
    assert!(
        cookies.contains(&"disabled_engines=demo__general".to_string()),
        "{cookies:?}"
    );
    let cookies = save_preferences("save=1&engine_demo__general=off&engine_demo__general=on").await;
    assert!(
        cookies.contains(&"disabled_engines=".to_string()),
        "the engine is still disabled: {cookies:?}"
    );
}

#[tokio::test]
async fn the_about_page_is_gone() {
    let (status, _, _) = request(build_app(), "/about").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_search_uses_exactly_one_category() {
    // a cookie with two categories (from an older version) must not switch the
    // result page into the image gallery
    let cookie = "searxng-preferences=%7B%22categories%22%3A%5B%22general%22%2C%22images%22%5D%7D";
    let (status, _, body) = request_with(build_app(), "/search?q=test", ("cookie", cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("Failed to render"));
    // the "plain results" engine (general + images) answers: as a list
    assert!(body.contains("result__title"), "the result list is missing");
    assert!(
        !body.contains("data-gallery"),
        "the search shows the gallery"
    );
}

#[tokio::test]
async fn the_image_tab_shows_the_gallery() {
    let (status, _, body) = request(build_app(), "/search?q=test&categories=images").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("gallery") || body.contains("No images"),
        "the image tab does not use the gallery"
    );
}

#[tokio::test]
async fn the_api_endpoint_describes_the_instance() {
    let (status, content_type, body) = request(build_app(), "/api").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("application/json"));
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(value["endpoints"].is_object());
    assert!(value["engines"].as_array().unwrap().len() >= 2);
    assert!(value["operators"].as_array().unwrap().len() >= 5);
}

#[tokio::test]
async fn the_search_api_answers_with_json() {
    let (status, content_type, body) = request(build_app(), "/search-api?query=test").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("application/json"));
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    // the shape the miyami wrapper expects
    for key in [
        "query",
        "number_of_results",
        "results",
        "suggestions",
        "infoboxes",
    ] {
        assert!(value.get(key).is_some(), "missing key {key}");
    }
}

#[tokio::test]
async fn the_operators_filter_the_results() {
    // the demo engine returns https://example.com/page
    let (status, _, body) = request(build_app(), "/search?q=test&engines=plain%20results").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("example.com"));

    // the operator is part of the query (like in google)
    let (status, _, body) = request(
        build_app(),
        "/search?q=test+site:example.com&engines=plain%20results",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("example.com"));

    let (status, _, body) = request(
        build_app(),
        "/search?q=test+site:other.org&engines=plain%20results",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("result__title"),
        "the operator did not filter"
    );
}

#[tokio::test]
async fn the_click_endpoint_records_a_click() {
    // the beacon is a POST
    let post = |uri: &str| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    };
    let response = build_app()
        .oneshot(post("/click?url=https%3A%2F%2Fexample.com%2Fa"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    // an invalid url is refused
    let response = build_app()
        .oneshot(post("/click?url=javascript:alert(1)"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_limiter_answers_with_429() {
    let app = build_app_with_key("secret", 10);
    // the limit of the address is 2 per minute (/healthz is not limited)
    for _ in 0..2 {
        let (status, _, _) = request(app.clone(), "/config").await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _, body) = request(app.clone(), "/config").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(body.contains("too many requests"));
}

#[tokio::test]
async fn an_unknown_api_key_is_refused() {
    let app = build_app_with_key("secret", 10);
    let (status, _, body) = request_with(app, "/config", ("x-api-key", "wrong")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("unknown api key"));

    // the right key works
    let (status, _, _) = request_with(
        build_app_with_key("secret", 10),
        "/config",
        ("x-api-key", "secret"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}
