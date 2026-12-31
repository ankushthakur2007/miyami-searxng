//! Which engines a search asks (upstream `webadapter.py`, `query.py`,
//! `preferences.py`): an engine that is `disabled` in the settings is loaded
//! but off by default; its bang, the `engines` parameter and a user who
//! switches it on select it, a category search does not.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sxn_core::engine::{Engine, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::Answer;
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
  secret_key: "a real secret"
  limiter: false
engines:
  - name: plain
    engine: demo_results
    shortcut: pl
    categories: [general]
  - name: extra
    engine: demo_results
    shortcut: ex
    categories: [general]
    disabled: true
"#;

/// An engine that answers with the `Accept-Language` of its requests.
struct Echo;

#[async_trait]
impl Engine for Echo {
    fn name(&self) -> &str {
        "echo"
    }
    fn categories(&self) -> &[String] {
        &[]
    }
    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut response = EngineResponse::default();
        response.answers.push(Answer {
            answer: ctx.http.header("Accept-Language").unwrap_or("none").into(),
            ..Default::default()
        });
        Ok(response)
    }
}

/// The response (status, body) of a GET with a cookie.
async fn get(uri: &str, cookie: &str) -> (u16, String) {
    send(uri, &[("cookie", cookie)]).await
}

/// The response (status, body) of a GET with headers (an empty one is left
/// out).
async fn send(uri: &str, headers: &[(&str, &str)]) -> (u16, String) {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).unwrap());
    let mut engines = EngineRegistry::from_settings(&settings);
    engines.register(Arc::new(Echo));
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
    for (name, value) in headers.iter().filter(|(_, value)| !value.is_empty()) {
        request = request.header(*name, *value);
    }
    let response = router(Arc::new(state))
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// The engines that answered a search (both answer the same URL).
async fn asked(uri: &str, cookie: &str) -> Vec<String> {
    let (_, body) = get(&format!("{uri}&format=json"), cookie).await;
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    let mut engines: Vec<String> = value["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|result| result["engines"].as_array().unwrap().clone())
        .map(|engine| engine.as_str().unwrap().to_string())
        .collect();
    engines.sort();
    engines.dedup();
    engines
}

#[tokio::test]
async fn a_disabled_engine_is_only_asked_when_selected() {
    // a category search: the engines that are on
    assert_eq!(asked("/search?q=x", "").await, ["plain"]);
    assert_eq!(asked("/search?q=x&categories=general", "").await, ["plain"]);
    assert_eq!(asked("/search?q=%21general+x", "").await, ["plain"]);
    // its bang (shortcut or name) and the engines parameter select it
    assert_eq!(asked("/search?q=%21ex+x", "").await, ["extra"]);
    assert_eq!(asked("/search?q=%21extra+x", "").await, ["extra"]);
    assert_eq!(asked("/search?q=x&engines=extra", "").await, ["extra"]);
    // a user who switched it on (upstream's cookies)
    let on = "disabled_engines=; enabled_engines=extra__general";
    assert_eq!(asked("/search?q=x", on).await, ["extra", "plain"]);
    // and off the other one
    let swapped = "disabled_engines=plain__general; enabled_engines=extra__general";
    assert_eq!(asked("/search?q=x", swapped).await, ["extra"]);
}

#[tokio::test]
async fn the_config_and_the_preferences_show_the_disabled_engine() {
    let (status, body) = get("/config", "").await;
    assert_eq!(status, 200);
    let config: serde_json::Value = serde_json::from_str(&body).unwrap();
    let enabled = |name: &str| {
        config["engines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|engine| engine["name"] == name)
            .map(|engine| engine["enabled"].as_bool().unwrap())
    };
    assert_eq!(enabled("plain"), Some(true));
    assert_eq!(enabled("extra"), Some(false));

    // the preferences list it, switched off; a user who switched it on sees
    // it on
    let checked = |body: &str| {
        let field = body
            .find("name=\"engine_extra__general\" value=\"on\"")
            .unwrap();
        let tag_end = field + body[field..].find('>').unwrap();
        body[field..tag_end].contains("checked")
    };
    let (_, page) = get("/preferences", "").await;
    assert!(!checked(&page));
    let (_, page) = get(
        "/preferences",
        "disabled_engines=; enabled_engines=extra__general",
    )
    .await;
    assert!(checked(&page));
}

#[tokio::test]
async fn the_engines_get_the_accept_language_of_the_search() {
    let answer = |body: String| {
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        value["answers"][0]["answer"].as_str().unwrap().to_string()
    };
    let (_, body) = get("/search?q=x&engines=echo&language=de-CH&format=json", "").await;
    assert_eq!(answer(body), "de-CH,de;q=0.9,en;q=0.8");
    let (_, body) = get("/search?q=x&engines=echo&language=all&format=json", "").await;
    assert_eq!(answer(body), "en-US,en;q=0.9");

    // auto: the locale of the browser (upstream `ClientPref.from_http_request`)
    let browser = |accept_language: &'static str| async move {
        let uri = "/search?q=x&engines=echo&format=json";
        answer(send(uri, &[("accept-language", accept_language)]).await.1)
    };
    assert_eq!(browser("de-DE,de;q=0.9").await, "de-DE,de;q=0.9,en;q=0.8");
    assert_eq!(
        browser("fr;q=0.5, *, en-gb;q=0.8").await,
        "en-GB,en;q=0.9,en;q=0.8"
    );
    assert_eq!(browser("fr").await, "fr-FR,fr;q=0.9,en;q=0.8");
    assert_eq!(browser("").await, "en-US,en;q=0.9");
    // the page keeps `auto` for the next search
    let (_, page) = send("/search?q=x&engines=echo", &[("accept-language", "de-DE")]).await;
    assert!(page.contains(r#"name="language" value="auto""#), "{page}");
}
