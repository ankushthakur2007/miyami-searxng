//! The plugins and the answerers through the HTTP API (offline engines).

use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

const SETTINGS: &str = r#"
use_default_settings: false
search:
  formats: [html, json]
server:
  port: 0
plugins:
  searx.plugins.hash_plugin.SXNGPlugin:
    active: true
  searx.plugins.infinite_scroll.SXNGPlugin:
    active: true
  searx.plugins.hostnames.SXNGPlugin:
    active: true
engines:
  - name: demo
    engine: demo_results
    categories: [general]
"#;

/// The body of a GET with the settings.
async fn get(settings: &str, uri: &str) -> String {
    let settings = Arc::new(Settings::from_yaml(settings).unwrap());
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let templates = build_templates().unwrap();
    let state = AppState::new(settings, engines, search, templates, "t".into());
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = router(Arc::new(state)).oneshot(request).await.unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).to_string()
}

async fn json(settings: &str, uri: &str) -> serde_json::Value {
    serde_json::from_str(&get(settings, uri).await).unwrap()
}

#[tokio::test]
async fn an_answerer_answers_without_the_engines() {
    let value = json(SETTINGS, "/search?q=avg+1+2+3&format=json").await;
    assert_eq!(value["answers"][0]["answer"], "[en] avg(1, 2, 3) = 2 ");
    assert_eq!(value["answers"][0]["engine"], "answerer: avg");
    assert_eq!(value["results"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn the_plugins_of_the_settings_run() {
    let value = json(SETTINGS, "/search?q=sha1+abc&format=json").await;
    assert_eq!(
        value["answers"][0]["answer"],
        "sha1 hash digest: a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert!(!value["results"].as_array().unwrap().is_empty());
    // a hostnames rule that removes every result
    let settings = format!("{SETTINGS}hostnames:\n  remove:\n    - '.*'\n");
    let value = json(&settings, "/search?q=sha1+abc&format=json").await;
    assert_eq!(value["results"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn the_infinite_scroll_plugin_marks_the_pagination() {
    let body = get(SETTINGS, "/search?q=rust").await;
    assert!(body.contains("data-infinite-scroll"), "{body}");
    let off = SETTINGS.replace(
        "infinite_scroll.SXNGPlugin:\n    active: true",
        "infinite_scroll.SXNGPlugin:\n    active: false",
    );
    assert!(!get(&off, "/search?q=rust")
        .await
        .contains("data-infinite-scroll"));
}
