//! The engine capabilities: an engine is only asked for the pages and the
//! time ranges it supports (upstream `EngineProcessor.get_params`), and
//! `/config` describes the engines like upstream.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::model::{EngineRef, SafeSearch, TimeRange};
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
  - name: plain
    engine: demo_results
    shortcut: pl
    categories: [general]
  - name: pager
    engine: demo_results
    categories: [general]
    paging: true
    max_page: 2
    time_range_support: true
    timeout: 2.5
  - name: duckduckgo
    engine: duckduckgo
    categories: [general]
"#;

fn service() -> Arc<SearchService> {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).expect("settings"));
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    Arc::new(SearchService::new(settings, engines).expect("search service"))
}

/// The engines that answered a search for that page and time range.
async fn answered(
    service: &SearchService,
    pageno: usize,
    time_range: Option<TimeRange>,
) -> Vec<String> {
    let request = SearchRequest {
        query: "q".into(),
        operator_query: "q".into(),
        full_query: "q".into(),
        raw_query: "q".into(),
        engines: ["plain", "pager"]
            .iter()
            .map(|name| EngineRef::new(*name, "general"))
            .collect(),
        categories: vec!["general".into()],
        language: "all".into(),
        locale: None,
        safesearch: SafeSearch::Off,
        pageno,
        time_range,
        timeout_limit: None,
        engine_data: Default::default(),
        operators: Default::default(),
    };
    let mut names: Vec<String> = service
        .search(&request)
        .await
        .timings
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name != "total")
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn an_engine_is_only_asked_what_it_supports() {
    let service = service();
    assert_eq!(answered(&service, 1, None).await, ["pager", "plain"]);
    // no paging: only the first page
    assert_eq!(answered(&service, 2, None).await, ["pager"]);
    // the max_page of the engine
    assert!(answered(&service, 3, None).await.is_empty());
    // no time range support: not asked for a time range
    assert_eq!(answered(&service, 1, Some(TimeRange::Day)).await, ["pager"]);
}

#[tokio::test]
async fn config_describes_the_engines_like_upstream() {
    let service = service();
    let state = AppState::new(
        service.settings.clone(),
        service.engines.clone(),
        service,
        build_templates().expect("templates"),
        "test".to_string(),
    );
    let response = router(Arc::new(state))
        .oneshot(Request::get("/config").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let config: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let engine = |name: &str| {
        config["engines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|engine| engine["name"] == name)
            .cloned()
            .unwrap()
    };

    let plain = engine("plain");
    assert_eq!(plain["shortcut"], "pl");
    assert_eq!(plain["enabled"], true);
    assert_eq!(plain["paging"], false);
    assert_eq!(plain["language_support"], false);
    assert_eq!(plain["languages"], serde_json::json!([]));
    let pager = engine("pager");
    assert_eq!(pager["paging"], true);
    assert_eq!(pager["time_range_support"], true);
    assert_eq!(pager["safesearch"], false);
    assert_eq!(pager["timeout"], 2.5);
    let duckduckgo = engine("duckduckgo");
    assert_eq!(duckduckgo["language_support"], true);
    assert!(duckduckgo["regions"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("de-DE")));
}
