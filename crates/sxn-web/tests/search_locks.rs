//! The preferences in the search itself: `preferences.lock` holds against
//! the parameters, the query and miyami's older JSON cookie; a named engine
//! is asked even when the user switched it off in its category; the
//! preferences for autocompletion, the DOI resolver and the image proxy.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sxn_core::engine::{Engine, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Answer, Paper, ResultKind, SearchResult};
use sxn_core::preferences::PREFERENCES_COOKIE;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

const SETTINGS: &str = r#"
use_default_settings: false
search:
  formats: [html, json]
  safe_search: 2
  default_lang: de
  autocomplete: duckduckgo
server:
  port: 0
  secret_key: "a real secret"
  image_proxy: true
doi_resolvers:
  oadoi.org: https://oadoi.org/
  doi.org: https://doi.org/
default_doi_resolver: oadoi.org
engines:
  - name: demo
    engine: demo_results
    categories: [general]
"#;

/// An engine that answers with what it was asked: the safe search level,
/// the language and the query; a paper with a DOI and an image with it.
struct Echo(&'static str, Vec<String>);

#[async_trait]
impl Engine for Echo {
    fn name(&self) -> &str {
        self.0
    }
    fn categories(&self) -> &[String] {
        &self.1
    }
    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut paper = SearchResult::new("https://example.org/paper", "a paper", "");
        paper.kind = ResultKind::Paper(Paper {
            doi: "10.1000/x".into(),
            ..Default::default()
        });
        paper.thumbnail = Some("https://img.example.org/p.png".into());
        let mut response = EngineResponse::with_results(vec![paper]);
        response.answers.push(Answer {
            answer: format!(
                "{} {} {:?} {}",
                self.0, ctx.language, ctx.safesearch, ctx.query
            ),
            ..Default::default()
        });
        Ok(response)
    }
}

/// The body of a GET with the settings plus `extra` and the cookie.
async fn get(extra: &str, uri: &str, cookie: &str) -> String {
    let settings = Arc::new(Settings::from_yaml(&format!("{SETTINGS}{extra}")).unwrap());
    let mut engines = EngineRegistry::from_settings(&settings);
    engines.register(Arc::new(Echo("echo", vec!["general".into()])));
    engines.register(Arc::new(Echo("pictures", vec!["images".into()])));
    let engines = Arc::new(engines);
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        search,
        build_templates().unwrap(),
        "t".into(),
    );
    let mut request = Request::builder().uri(uri);
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    let response = router(Arc::new(state))
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).replace("&#x2F;", "/")
}

/// The answers of the echo engines (sorted).
async fn echoed(extra: &str, uri: &str, cookie: &str) -> Vec<String> {
    let body = get(extra, &format!("{uri}&format=json"), cookie).await;
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    let mut answers: Vec<String> = value["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|answer| answer["answer"].as_str().unwrap().to_string())
        .filter(|answer| !answer.starts_with("demo"))
        .collect();
    answers.sort();
    answers
}

const LOCK_SAFESEARCH: &str = "preferences:\n  lock: [safesearch]\n";
const LOCK_LANGUAGE: &str = "preferences:\n  lock: [language]\n";
const LOCK_CATEGORIES: &str = "preferences:\n  lock: [categories]\n";

#[tokio::test]
async fn a_locked_safe_search_holds() {
    let off = echoed("", "/search?q=x&safesearch=0&engines=echo", "").await;
    assert_eq!(off, ["echo de Off x"]);
    let locked = echoed(LOCK_SAFESEARCH, "/search?q=x&safesearch=0&engines=echo", "").await;
    assert_eq!(locked, ["echo de Strict x"]);
    // miyami's older cookie held every preference
    let legacy = format!("{PREFERENCES_COOKIE}=%7B%22safesearch%22%3A0%7D");
    let old = echoed(LOCK_SAFESEARCH, "/search?q=x&engines=echo", &legacy).await;
    assert_eq!(old, ["echo de Strict x"]);
    // without the lock the old cookie still counts
    assert_eq!(
        echoed("", "/search?q=x&engines=echo", &legacy).await,
        ["echo de Off x"]
    );
}

#[tokio::test]
async fn a_locked_language_holds() {
    // the language of the query wins over the parameter (upstream)
    let free = echoed("", "/search?q=:fr+x&language=en&engines=echo", "").await;
    assert_eq!(free, ["echo fr Strict x"]);
    for uri in [
        "/search?q=x&language=fr&engines=echo",
        "/search?q=:fr+x&engines=echo",
    ] {
        assert_eq!(
            echoed(LOCK_LANGUAGE, uri, "").await,
            ["echo de Strict x"],
            "{uri}"
        );
    }
}

#[tokio::test]
async fn locked_categories_hold() {
    let free = echoed("", "/search?q=x&categories=images", "").await;
    assert_eq!(free, ["pictures de Strict x"]);
    for uri in [
        "/search?q=x&categories=images",
        "/search?q=!images+x",
        "/search?q=x&engines=pictures",
    ] {
        assert_eq!(
            echoed(LOCK_CATEGORIES, uri, "").await,
            ["echo de Strict x"],
            "{uri}"
        );
    }
}

#[tokio::test]
async fn a_named_engine_is_asked_when_it_is_switched_off() {
    let cookie = "disabled_engines=echo__general";
    assert!(echoed("", "/search?q=x", cookie).await.is_empty());
    assert_eq!(
        echoed("", "/search?q=!echo+x", cookie).await,
        ["echo de Strict x"]
    );
    assert_eq!(
        echoed("", "/search?q=x&engines=echo", cookie).await,
        ["echo de Strict x"]
    );
}

#[tokio::test]
async fn the_user_switches_autocompletion_off() {
    assert!(get("", "/", "")
        .await
        .contains(r#"data-provider="duckduckgo""#));
    let off = get("", "/", "autocomplete=").await;
    assert!(off.contains(r#"data-provider="""#), "{off}");
}

#[tokio::test]
async fn the_doi_links_use_the_resolver_of_the_user() {
    let page = get("", "/search?q=x&engines=echo", "").await;
    assert!(page.contains(r#"href="https://oadoi.org/10.1000/x""#));
    let page = get("", "/search?q=x&engines=echo", "doi_resolver=doi.org").await;
    assert!(page.contains(r#"href="https://doi.org/10.1000/x""#));
}

#[tokio::test]
async fn the_images_go_through_the_proxy_of_the_preference() {
    let page = get("", "/search?q=x&categories=images", "").await;
    assert!(
        page.contains(r#"<img src="/image_proxy?url=https%3A%2F%2Fimg.example.org%2Fp.png&amp;h="#),
        "{page}"
    );
    assert!(!page.contains(r#"src="https://img.example.org"#));
    let page = get("", "/search?q=x&categories=images", "image_proxy=0").await;
    assert!(
        page.contains(r#"<img src="https://img.example.org/p.png""#),
        "{page}"
    );
}
