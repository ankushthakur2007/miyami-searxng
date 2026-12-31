//! The autocomplete backends (requests and parsers, with answers captured
//! from the real services) and the `/autocompleter` route.
//!
//! The live check is ignored: `cargo test -p sxn-web --test autocomplete --
//! --ignored` sends one request to every backend.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::settings::{EngineSettings, Settings};
use sxn_engines::traits::EngineTraits;
use sxn_engines::EngineRegistry;
use sxn_web::autocomplete::{parse, request, BACKENDS};
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

fn fixture(backend: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/autocomplete/{backend}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{path}"))
}

fn traits(engine: &str) -> EngineTraits {
    EngineTraits::of(&EngineSettings {
        name: engine.to_string(),
        engine: engine.to_string(),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn every_backend_parses_its_captured_answer() {
    let first = |backend: &str| -> (usize, String) {
        let suggestions = parse(backend, &fixture(backend));
        (
            suggestions.len(),
            suggestions.first().cloned().unwrap_or_default(),
        )
    };
    assert_eq!(first("360search"), (10, "rustdesk官网".into()));
    assert_eq!(first("baidu"), (2, "rust语言".into()));
    // the private use characters of bing are removed
    let bing = parse("bing", &fixture("bing"));
    assert_eq!(bing[0], "rustdesk");
    assert!(bing.iter().all(|s| !s.contains(['\u{e000}', '\u{e001}'])));
    assert_eq!(first("brave"), (8, "rust".into()));
    assert_eq!(
        parse("dbpedia", &fixture("dbpedia")),
        ["Rust (programming language)", "Rust Belt"]
    );
    assert_eq!(first("duckduckgo"), (8, "rustdesk".into()));
    // the HTML of google is text
    let google = parse("google", &fixture("google"));
    assert_eq!(google[0], "rust colour");
    assert!(google.iter().all(|s| !s.contains('<')));
    assert_eq!(first("kagi"), (7, "rustdesk".into()));
    // the `go:` links of mwmbl are no queries
    assert_eq!(parse("mwmbl", &fixture("mwmbl")), ["rustc", "rusty"]);
    assert_eq!(first("naver"), (10, "rust".into()));
    assert_eq!(first("privacywall"), (10, "rust".into()));
    assert_eq!(first("quark"), (6, "rust".into()));
    assert_eq!(
        parse("qwant", &fixture("qwant")),
        ["rust", "rust programming"]
    );
    assert_eq!(first("seznam").1, "rustikální svíčky");
    assert_eq!(parse("sogou", &fixture("sogou")), ["rust游戏", "rust官网"]);
    assert_eq!(
        parse("startpage", &fixture("startpage")),
        ["rust game", "rust programming language"]
    );
    assert_eq!(
        parse("swisscows", &fixture("swisscows")),
        ["rust", "rustdesk", "rust programming language"]
    );
    assert_eq!(first("wikipedia"), (10, "Rust".into()));
    assert_eq!(first("yandex"), (10, "rustore".into()));
}

#[test]
fn broken_answers_give_no_suggestions() {
    for backend in BACKENDS {
        assert!(parse(backend, "").is_empty(), "{backend}");
        assert!(
            parse(backend, "<html>blocked</html>").is_empty(),
            "{backend}"
        );
    }
    assert!(parse("qwant", r#"{"status":"error","data":{}}"#).is_empty());
}

#[test]
fn unknown_backends_ask_nobody() {
    assert!(request("nope", "rust", "en", &EngineTraits::default()).is_none());
    assert!(parse("nope", r#"["rust",["a"]]"#).is_empty());
    for backend in BACKENDS {
        let (url, _) = request(backend, "a b", "en", &EngineTraits::default()).unwrap();
        assert!(url.starts_with("https://"), "{backend}");
        assert!(url.contains("a+b"), "{backend}: {url}");
    }
}

#[test]
fn the_locale_reaches_the_backends() {
    let url = |backend: &str, engine: &str, locale: &str| {
        request(backend, "rust", locale, &traits(engine)).unwrap().0
    };
    assert!(url("duckduckgo", "duckduckgo", "de-DE").contains("kl=de-de"));
    assert!(url("duckduckgo", "duckduckgo", "all").contains("kl=wt-wt"));
    assert!(url("google", "google", "de-DE").contains("hl=de"));
    assert!(url("qwant", "qwant", "fr-FR").contains("locale=fr_FR"));
    assert!(url("qwant", "qwant", "auto").contains("locale=en_US"));
    assert!(url("wikipedia", "wikipedia", "de").starts_with("https://de.wikipedia.org/w/api.php?"));
    assert!(url("wikipedia", "wikipedia", "xx").starts_with("https://en.wikipedia.org/"));
    let none = EngineTraits::default();
    let url = |backend: &str, locale: &str| request(backend, "rust", locale, &none).unwrap().0;
    assert!(url("kagi", "en-GB").ends_with("&r=gb"));
    assert!(!url("kagi", "en").contains("r="));
    assert!(url("privacywall", "de-CH").ends_with("&cc=CH"));
    assert!(url("startpage", "de-AT").contains("lui=deutsch"));
    assert!(url("startpage", "ja").contains("lui=english"));
    assert!(url("seznam", "cs").contains("cursorPosition=4"));
    // brave asks for every country, startpage needs a user agent
    let (_, headers) = request("brave", "rust", "de", &none).unwrap();
    assert_eq!(headers, [("Cookie", "country=all".to_string())]);
    let (_, headers) = request("startpage", "rust", "de", &none).unwrap();
    assert_eq!(headers[0].0, "User-Agent");
}

const SETTINGS: &str = r#"
use_default_settings: false
search:
  autocomplete: ""
  formats: [html, json]
server:
  port: 0
engines:
  - name: plain results
    engine: demo_results
    shortcut: pr
    categories: [general]
"#;

async fn suggestions(query: &str) -> Vec<String> {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).unwrap());
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let app = router(Arc::new(AppState::new(
        settings,
        engines,
        search,
        build_templates().unwrap(),
        "test".into(),
    )));
    let request = Request::builder()
        .uri(format!("/autocompleter?q={}", urlencode(query)))
        .header("x-requested-with", "XMLHttpRequest")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

fn urlencode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

#[tokio::test]
async fn the_autocompleter_completes_bangs_languages_and_timeouts() {
    // engines, categories and shortcuts (no backend is configured)
    assert_eq!(suggestions("rust !pla").await, ["rust !plain_results"]);
    assert_eq!(suggestions("!pr").await, ["!pr"]);
    // external bangs: the most used first, the rest of the query stays
    let bangs = suggestions("rust !!g").await;
    assert_eq!(bangs[0], "!!google rust");
    assert!(bangs.len() > 100);
    assert!(bangs
        .iter()
        .all(|s| s.starts_with("!!g") && s.ends_with(" rust")));
    // an unknown bang: the examples
    assert_eq!(
        suggestions("rust !!zzqx").await,
        ["rust !!g", "rust !!ddg", "rust !!bing"]
    );
    assert_eq!(
        suggestions("!!").await,
        Vec::<String>::new(),
        "!! is feeling lucky"
    );
    assert_eq!(suggestions("rust :englis").await, ["rust :english"]);
    assert_eq!(suggestions("rust <").await, ["rust <3", "rust <850"]);
    // a finished part is not completed
    assert!(suggestions("rust !!g ").await.is_empty());
}

/// One request to every backend; prints which answered.
#[tokio::test]
#[ignore = "sends one request to every autocomplete backend"]
async fn every_backend_answers_live() {
    let settings = Settings::from_yaml(SETTINGS).unwrap();
    let http = sxn_core::http::HttpClient::from_settings(&settings).unwrap();
    let mut silent = Vec::new();
    for backend in BACKENDS {
        let engine = match *backend {
            "duckduckgo" | "google" | "qwant" | "wikipedia" => traits(backend),
            _ => EngineTraits::default(),
        };
        let (url, headers) = request(backend, "rust", "en-US", &engine).unwrap();
        let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let answer = http.get_text_with_headers(&url, &headers).await;
        let suggestions = answer.as_deref().map(|body| parse(backend, body));
        println!("{backend}: {suggestions:?}");
        if !suggestions.is_ok_and(|s| !s.is_empty()) {
            silent.push(*backend);
        }
    }
    println!("no suggestions from: {silent:?}");
}
