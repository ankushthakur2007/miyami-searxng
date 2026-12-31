//! miyami's per-minute rate limit counts the searches, not the favicons,
//! the proxied images and the suggestions a results page loads.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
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
  limiter: true
  rate_limit: 2
engines:
  - name: demo
    engine: demo_results
    categories: [general]
"#;

/// The headers of a browser (the bot detection lets it pass).
const BROWSER: &[(&str, &str)] = &[
    (
        "user-agent",
        "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
    ),
    ("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
    ("accept-encoding", "gzip, deflate, br"),
    ("accept-language", "en-US,en;q=0.5"),
];

#[tokio::test]
async fn the_page_resources_do_not_spend_the_budget() {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).unwrap());
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        search,
        build_templates().unwrap(),
        "t".into(),
    );
    let app = router(Arc::new(state));
    let send = |uri: &str| {
        let mut request = Request::builder().uri(uri);
        for (name, value) in BROWSER {
            request = request.header(*name, *value);
        }
        app.clone().oneshot(request.body(Body::empty()).unwrap())
    };
    for uri in [
        "/favicon_proxy?authority=example.org",
        "/favicon_proxy?authority=example.com",
        "/image_proxy",
        "/autocompleter?q=",
    ] {
        let status = send(uri).await.unwrap().status();
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
    }
    // the budget of 2 searches is still there
    for _ in 0..2 {
        let status = send("/search?q=x").await.unwrap().status();
        assert_eq!(status, StatusCode::OK);
    }
    let status = send("/search?q=x").await.unwrap().status();
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}
