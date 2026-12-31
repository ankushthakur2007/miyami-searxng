//! `/autocompleter` like upstream's: the answerers come first, the backend
//! is the one of the preferences (a client cannot name another one), and
//! `autocomplete_min` is left to the search form.  A local proxy shows which
//! backend the instance asked, without a request to the internet.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

/// A proxy that writes down the first line of every request (`CONNECT
/// duckduckgo.com:443 HTTP/1.1`) and refuses it.
async fn proxy() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = vec![0; 4096];
            let read = socket.read(&mut buffer).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buffer[..read]).to_string();
            log.lock()
                .unwrap()
                .push(head.lines().next().unwrap_or_default().to_string());
            let _ = socket
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
                .await;
        }
    });
    (format!("http://{address}"), seen)
}

/// The answer of `/autocompleter` (the list of the search form, or the
/// OpenSearch form of the URL bar) and the requests the proxy saw.
async fn autocompleter(
    backend: &str,
    uri: &str,
    from_form: bool,
) -> (serde_json::Value, Vec<String>) {
    let (proxy, seen) = proxy().await;
    let yaml = format!(
        r#"
use_default_settings: false
search:
  autocomplete: "{backend}"
  autocomplete_min: 4
server:
  port: 0
outgoing:
  proxies: {proxy}
engines:
  - name: demo
    engine: demo_results
    categories: [general]
  - name: wikipedia
    engine: demo_results
    categories: [general]
    disabled: true
  - name: openstreetmap
    engine: demo_results
    shortcut: osm
    categories: [general]
    disabled: true
"#
    );
    let settings = Arc::new(Settings::from_yaml(&yaml).unwrap());
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        search,
        build_templates().unwrap(),
        "t".into(),
    );
    let mut request = Request::builder().uri(uri);
    if from_form {
        request = request.header("x-requested-with", "XMLHttpRequest");
    }
    let response = router(Arc::new(state))
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let seen = seen.lock().unwrap().clone();
    (serde_json::from_slice(&bytes).unwrap(), seen)
}

#[tokio::test]
async fn the_answerers_come_first() {
    let (value, seen) = autocompleter("", "/autocompleter?q=random%20uuid", true).await;
    let list = value.as_array().unwrap();
    assert_eq!(list.len(), 1, "{value}");
    let uuid = list[0].as_str().unwrap();
    assert_eq!((uuid.len(), &uuid[8..9], &uuid[14..15]), (36, "-", "4"));
    assert!(seen.is_empty());
}

#[tokio::test]
async fn the_url_bar_gets_suggestions_for_a_short_query() {
    // autocomplete_min (4) is the search form's: the backend is asked
    let (value, seen) = autocompleter("duckduckgo", "/autocompleter?q=rus", false).await;
    assert_eq!(value[0], "rus");
    assert!(!seen.is_empty());
    assert!(
        seen.iter().all(|line| line.contains("duckduckgo.com")),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_client_cannot_pick_the_backend() {
    let uri = "/autocompleter?q=hello%20world&provider=google";
    let (value, seen) = autocompleter("", uri, true).await;
    assert_eq!(value, serde_json::json!([]));
    assert!(seen.is_empty(), "{seen:?}");
}

#[tokio::test]
async fn empty_bang_examples_respect_disabled_engines() {
    let (value, seen) = autocompleter("", "/autocompleter?q=%21", true).await;
    assert_eq!(value, serde_json::json!(["!images"]));
    assert!(seen.is_empty());

    // Explicit names and shortcuts remain available for a forced search.
    let (value, _) = autocompleter("", "/autocompleter?q=%21wiki", true).await;
    assert_eq!(value, serde_json::json!(["!wikipedia"]));
    let (value, _) = autocompleter("", "/autocompleter?q=%21os", true).await;
    assert_eq!(value, serde_json::json!(["!osm"]));
}
