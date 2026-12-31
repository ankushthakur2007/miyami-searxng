//! Integration tests of the interface: the external URL, OpenSearch, the
//! autocompleter and the result page.
//!
//! The tests use the offline demo engines, they need no network access.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::preferences::{Preferences, PREFERENCES_COOKIE};
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

const SETTINGS: &str = r#"
use_default_settings: false
general:
  instance_name: "test instance"
search:
  formats: [html, json, rss]
  plugins: [tracker_url_remover]
server:
  port: 0
engines:
  - name: plain results
    engine: demo_results
    shortcut: pr
    categories: [general]
  - name: switched off
    engine: demo_results
    shortcut: sw
    categories: [general]
    disabled: true
"#;

fn build_app(settings: &str) -> axum::Router {
    let settings = Arc::new(Settings::from_yaml(settings).expect("settings"));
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

/// Send a GET request with the headers, return the status, the content type
/// and the body.
async fn get(uri: &str, headers: &[(&str, &str)]) -> (StatusCode, String, String) {
    let mut request = Request::builder().uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = build_app(SETTINGS)
        .oneshot(request.body(Body::empty()).unwrap())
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

fn preferences_cookie(preferences: &Preferences) -> String {
    format!("{PREFERENCES_COOKIE}={}", preferences.to_cookie())
}

#[tokio::test]
async fn the_index_preserves_search_parameters_and_http_method() {
    let app = build_app(SETTINGS);
    let query = "?q=extras&language=fr&categories=general&format=json";
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{query}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        response.headers()["location"].to_str().unwrap(),
        format!("/search{query}")
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/?language=fr")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("q=extras&format=json"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(response.headers()["location"], "/search?language=fr");

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn logo_routes_serve_local_pwa_assets() {
    for path in ["/logo/192.png", "/logo/512.png"] {
        let (status, content_type, _) = get(path, &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(content_type, "image/png");
    }
    let (status, _, _) = get("/logo/unknown.png", &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn manifest_uses_configured_colors_for_the_selected_style() {
    let yaml = format!("{SETTINGS}\nbrand:\n  pwa_colors:\n    theme_color_dark: '#111111'\n    background_color_dark: '#222222'\n");
    let response = build_app(&yaml)
        .oneshot(
            Request::builder()
                .uri("/manifest.json")
                .header("cookie", "simple_style=dark")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["theme_color"], "#111111");
    assert_eq!(body["background_color"], "#222222");
}

#[tokio::test]
async fn opensearch_uses_the_host_of_the_request() {
    let (status, content_type, body) =
        get("/opensearch.xml", &[("host", "192.168.1.5:8080")]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("opensearchdescription+xml"));
    assert!(
        body.contains(r#"method="GET" template="http://192.168.1.5:8080/search?q={searchTerms}""#)
    );
    assert!(body.contains(
        r#"type="application/x-suggestions+json" method="GET" template="http://192.168.1.5:8080/autocompleter?q={searchTerms}""#
    ));

    // behind a TLS proxy
    let (_, _, body) = get(
        "/opensearch.xml",
        &[
            ("host", "search.example.org"),
            ("x-forwarded-proto", "https"),
        ],
    )
    .await;
    assert!(body.contains("template=\"https://search.example.org/search?q={searchTerms}\""));

    // a host header that is not a host is not echoed
    let (_, _, body) = get("/opensearch.xml", &[("host", "a\"><x y=\"")]).await;
    assert!(body.contains("template=\"http://localhost/search?q={searchTerms}\""));
    assert!(!body.contains("<x"));
}

#[tokio::test]
async fn opensearch_follows_the_preferences() {
    let preferences = Preferences {
        method: Some("POST".into()),
        ..Default::default()
    };
    let cookie = preferences_cookie(&preferences);

    let (_, _, body) = get("/opensearch.xml", &[("cookie", &cookie)]).await;
    assert!(body.contains(r#"method="POST" template="http://localhost/search">"#));
    assert!(body.contains(r#"<Param name="q" value="{searchTerms}"/>"#));

    // chromium only supports GET
    let (_, _, body) = get(
        "/opensearch.xml",
        &[
            ("cookie", &cookie),
            ("user-agent", "Mozilla/5.0 AppleWebKit/537.36"),
        ],
    )
    .await;
    assert!(body.contains(r#"method="GET" template="http://localhost/search?q={searchTerms}""#));
}

#[tokio::test]
async fn opensearch_without_autocomplete_has_no_suggestions() {
    let settings = SETTINGS.replace("search:\n", "search:\n  autocomplete: \"\"\n");
    let response = build_app(&settings)
        .oneshot(
            Request::builder()
                .uri("/opensearch.xml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8_lossy(&bytes);
    assert!(body.contains("OpenSearchDescription"));
    assert!(!body.contains("suggestions"));
}

#[tokio::test]
async fn autocompleter_answers_in_the_format_of_the_client() {
    // the user switched autocompletion off: no backend is asked
    let (status, content_type, body) =
        get("/autocompleter?q=!pr%20ab", &[("cookie", "autocomplete=")]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("application/x-suggestions+json"));
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        value,
        serde_json::json!(["ab", [], [], [], { "google:suggestrelevance": [] }])
    );

    let (_, content_type, body) = get(
        "/autocompleter?q=ab",
        &[
            ("x-requested-with", "XMLHttpRequest"),
            ("cookie", "autocomplete="),
        ],
    )
    .await;
    assert!(content_type.contains("application/json"));
    assert_eq!(body, "[]");
}

#[tokio::test]
async fn the_search_bar_uses_the_autocomplete_preference() {
    let (_, _, body) = get("/", &[]).await;
    assert!(body.contains(r#"data-provider="duckduckgo""#));

    let preferences = Preferences {
        autocomplete: Some("wikipedia".into()),
        ..Default::default()
    };
    let (_, _, body) = get("/", &[("cookie", &preferences_cookie(&preferences))]).await;
    assert!(body.contains(r#"data-provider="wikipedia""#));
}

#[tokio::test]
async fn robots_follows_upstream() {
    let (_, _, body) = get("/robots.txt", &[("host", "example.org")]).await;
    assert!(body.contains("Disallow: /*?*q=*"));
    assert!(!body.contains("Sitemap"));
}

#[tokio::test]
async fn rss_links_to_the_host_of_the_request() {
    let (status, _, body) = get("/search?q=hello&format=rss", &[("host", "10.0.0.2:8888")]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<link>http://10.0.0.2:8888/search?q=hello</link>"));
}

#[tokio::test]
async fn the_pages_have_no_referrer_and_versioned_assets() {
    let (_, _, body) = get("/", &[]).await;
    assert!(body.contains(r#"<meta name="referrer" content="no-referrer">"#));
    // the key is the content of the files, not the version of the binary
    let key = sxn_web::asset_version();
    assert_eq!(key.len(), 16);
    assert!(body.contains(&format!("/static/style.css?v={key}")));
    assert!(body.contains(&format!("/static/app.js?v={key}")));
    assert!(body.contains(&format!(r#"data-sw="/static/sw.js?v={key}""#)));
}

#[tokio::test]
async fn corrections_and_infobox_links_are_rendered() {
    let (status, _, body) = get("/search?q=extras", &[]).await;
    assert_eq!(status, StatusCode::OK);
    // one quiet line above the results, the link keeps the category
    assert!(body.contains("Did you mean:"));
    assert!(body.contains("/search?q=extra&amp;categories=general"));
    // the tracker remover cleaned the link (tera escapes the "/")
    assert!(body.contains(
        r#"<a href="https:&#x2F;&#x2F;example.com&#x2F;extras" rel="noreferrer"><span>Extras homepage</span>"#
    ));
    assert!(!body.contains("utm_source"));
}

#[tokio::test]
async fn a_correction_preserves_search_bangs_language_and_timeout() {
    let (status, _, body) = get("/search?q=%21pr%20%3Afr%20%3C3%20extras", &[]).await;
    assert_eq!(status, StatusCode::OK);
    let correction = body.split("class=\"correction\"").nth(1).unwrap();
    let query = correction.split("href=\"/search?q=").nth(1).unwrap();
    let encoded = query.split("&amp;").next().unwrap();
    let params = format!("q={encoded}");
    let query = url::form_urlencoded::parse(params.as_bytes())
        .next()
        .unwrap()
        .1;
    assert_eq!(query, "!pr :fr <3 extra");
    assert!(correction.contains(">extra</a>"));
}

#[tokio::test]
async fn related_searches_preserve_modifiers_without_changing_api_suggestions() {
    let uri = "/search?q=%21pr%20%3Afr%20%3C3%20related";
    let (status, _, body) = get(uri, &[("cookie", "autocomplete=")]).await;
    assert_eq!(status, StatusCode::OK);
    let related = body.split("class=\"related\"").nth(1).unwrap();
    let query = related.split("href=\"/search?q=").nth(1).unwrap();
    let encoded = query.split("&amp;").next().unwrap();
    let params = format!("q={encoded}");
    let query = url::form_urlencoded::parse(params.as_bytes())
        .next()
        .unwrap()
        .1;
    assert_eq!(query, "!pr :fr <3 related search example");
    assert!(related.contains("<span>related search example</span>"));
    let (_, _, body) = get(&format!("{uri}&format=json"), &[]).await;
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        json["suggestions"],
        serde_json::json!(["related search example"])
    );
}

#[tokio::test]
async fn a_wikipedia_abstract_without_an_infobox_is_a_knowledge_card() {
    let (status, _, body) = get("/search?q=abstract", &[]).await;
    assert_eq!(status, StatusCode::OK);
    // the article appears as a knowledge card beside the results
    assert!(!body.contains(r#"<section class="answers">"#));
    // a card titled with the article, holding the abstract and the link
    assert!(body.contains(r#"<h2 class="infobox__title">Rust (programming language)</h2>"#));
    assert!(body.contains(
        r#"<p class="infobox__abstract">Rust is a general-purpose programming language.</p>"#
    ));
    // the API keeps the answer
    let (_, _, json) = get("/search?q=abstract&format=json", &[]).await;
    assert!(json.contains("Rust is a general-purpose programming language."));
    assert!(json.contains(r#""infoboxes":[]"#));
}

#[tokio::test]
async fn an_answer_shows_its_value_first_and_its_source_by_name() {
    // an answerer answers without the engines: no "No results" above it
    let (_, _, body) = get("/search?q=avg+1+2+3", &[]).await;
    assert!(body.contains(r#"<section class="answers">"#));
    assert!(body.contains(r#"<p class="answer__source">Statistics functions</p>"#));
    assert!(!body.contains("No results"));
    // a digest: the value in mono, the label small, the plugin's name
    let settings = SETTINGS.replace("[tracker_url_remover]", "[hash_plugin]");
    let request = Request::builder()
        .uri("/search?q=sha256+abc")
        .body(Body::empty())
        .unwrap();
    let response = build_app(&settings).oneshot(request).await.unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8_lossy(&bytes);
    assert!(body.contains(r#"<p class="answer__text answer__text--code">ba7816bf"#));
    assert!(body.contains(r#"<p class="answer__label">sha256 hash digest</p>"#));
    assert!(body.contains(r#"<p class="answer__source">Hash plugin</p>"#));
    // results and an answer: the engine table stays closed
    assert!(body.contains(r#"<details class="engine-status" id="engine-status">"#));
}

#[tokio::test]
async fn a_browser_gets_an_error_page_and_a_client_json() {
    let (status, content_type, body) = get("/no-such-page", &[("accept", "text/html")]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(content_type.starts_with("text/html"));
    assert!(body.contains("This page does not exist"));
    // the frame of the other pages: the header, the search bar, the footer
    assert!(body.contains(r#"class="topbar""#));
    assert!(body.contains(r#"role="search""#));
    assert!(body.contains(r#"aria-label="Footer""#));

    let (status, content_type, body) = get("/no-such-page", &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(content_type.starts_with("application/json"));
    assert_eq!(body, r#"{"error":"not found"}"#);

    // an API route keeps its answer
    let (_, content_type, _) = get("/search?q=test&format=json", &[("accept", "text/html")]).await;
    assert!(content_type.starts_with("application/json"));
}

#[tokio::test]
async fn the_results_page_has_the_grid_and_the_labelled_controls() {
    let (status, _, body) = get("/search?q=extras", &[]).await;
    assert_eq!(status, StatusCode::OK);
    // the tabs: labels from the server, the current one is aria-current
    assert!(body.contains(r#"aria-current="page">General</a>"#));
    assert!(!body.contains("aria-selected"));
    // the search field has a label and is a combobox
    assert!(body.contains(r#"<label class="sr-only" for="q">"#));
    assert!(body.contains(r#"role="combobox""#));
    // the filters are labelled groups, the exports moved to the aside
    assert!(body.contains(r#"role="group" aria-label="Safe search""#));
    assert!(body.contains(r#"<aside class="serp__aside" aria-label="About this search">"#));
    assert!(body.contains(r#"&amp;format=json">JSON</a>"#));
    // one engine answered: no plural, and the status is always there
    // the count line in parts that keep their words (the separator is CSS)
    assert!(body.contains("<span>1 engine</span>"));
    assert!(!body.contains("1 engines"));
    // the query reads in its own direction (a !bang in an RTL page)
    assert!(body.contains(r#"id="q" dir="auto""#));
    assert!(body.contains(r#"id="engine-status""#));
}

#[tokio::test]
async fn the_home_page_lists_only_the_enabled_engines() {
    let (status, _, body) = get("/", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Engine shortcuts (1)"));
    assert!(body.contains("<code>!pr</code>"));
    assert!(!body.contains("<code>!sw</code>"));
    assert!(body.contains("1 engine · vtest"));
}

#[tokio::test]
async fn a_suspended_engine_is_in_the_engine_status() {
    // nothing listens on port 9: the engine fails, then it is suspended
    let settings = format!(
        "{SETTINGS}  - name: broken
    engine: json_engine
    categories: [general]
    search_url: http://127.0.0.1:9/?q={{query}}
    url_query: u
    title_query: t
    content_query: c
"
    );
    let app = build_app(&settings);
    let mut body = String::new();
    for _ in 0..2 {
        let request = Request::builder()
            .uri("/search?q=extras&engines=broken")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        body = String::from_utf8_lossy(&bytes).to_string();
    }
    // the second search did not call it: no timing, still a target for the link
    assert!(body.contains(r##"href="#engine-status">1 engine failed</a>"##));
    assert!(body.contains(r#"id="engine-status""#));
    assert!(body.contains("Engines: 0 answered, 1 failed"));
    assert!(body.contains(r#"<td><a href="/stats/errors">broken</a></td>"#));
    assert!(body.contains(r#"<td class="num">–</td>"#));
}
