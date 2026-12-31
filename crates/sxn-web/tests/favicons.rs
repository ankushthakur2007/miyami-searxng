//! The favicon proxy: the resolvers, the checks of their answers, the cache,
//! `favicons.toml` and the `/favicon_proxy` route.  No request leaves the
//! test: the route is answered from the cache.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::preferences::{Preferences, PREFERENCES_COOKIE};
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::favicons::{
    accept, favicon_url, resolver_url, CacheConfig, FaviconCache, FaviconConfig, DEFAULT_FAVICON,
    MAX_FAVICON_SIZE, RESOLVERS,
};
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

#[test]
fn the_resolver_urls_follow_upstream() {
    let urls: Vec<String> = RESOLVERS
        .iter()
        .map(|resolver| resolver_url(resolver, "example.org"))
        .collect();
    assert_eq!(
        urls,
        [
            "https://f1.allesedv.com/32/example.org",
            "https://icons.duckduckgo.com/ip2/example.org.ico",
            "https://t1.gstatic.com/faviconV2?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&url=https://example.org&size=32",
            "https://news.kagi.com/api/favicon-proxy?domain=example.org&quality=fast",
            "https://favicon.yandex.net/favicon/example.org",
        ]
    );
}

#[test]
fn only_images_up_to_the_size_cap_are_favicons() {
    let png = || vec![0u8; 100];
    assert!(accept("duckduckgo", 200, Some("image/png"), png()).is_some());
    // not an image
    assert!(accept("duckduckgo", 200, Some("text/html"), png()).is_none());
    assert!(accept("duckduckgo", 200, None, png()).is_none());
    // not found, empty, too large
    assert!(accept("duckduckgo", 404, Some("image/png"), png()).is_none());
    assert!(accept("duckduckgo", 200, Some("image/png"), Vec::new()).is_none());
    let large = vec![0u8; MAX_FAVICON_SIZE + 1];
    assert!(accept("duckduckgo", 200, Some("image/png"), large).is_none());
    // allesedv answers a GIF, yandex a 1x1 PNG of 70 bytes for "none"
    assert!(accept("allesedv", 200, Some("image/gif"), png()).is_none());
    assert!(accept("yandex", 200, Some("image/png"), vec![0u8; 70]).is_none());
    assert!(accept("yandex", 200, Some("image/png"), vec![0u8; 71]).is_some());
}

fn favicon(data: &'static [u8]) -> Option<(Bytes, String)> {
    Some((Bytes::from_static(data), "image/png".to_string()))
}

#[tokio::test]
async fn the_cache_holds_favicons_and_misses() {
    let folder = std::env::temp_dir().join(format!("sxn-favicons-{}", std::process::id()));
    let config = CacheConfig {
        cache_dir: Some(folder.clone()),
        blob_max_bytes: 8,
        ..CacheConfig::default()
    };
    let cache = FaviconCache::new(config.clone());
    assert_eq!(cache.get("duckduckgo", "example.org").await, None);
    cache
        .set("duckduckgo", "example.org", favicon(b"png"))
        .await;
    // "no favicon" is an answer too
    cache.set("duckduckgo", "none.example", None).await;
    // a favicon over BLOB_MAX_BYTES is not kept
    cache
        .set("duckduckgo", "large.example", favicon(b"123456789"))
        .await;
    assert_eq!(
        cache.get("duckduckgo", "example.org").await,
        Some(favicon(b"png"))
    );
    assert_eq!(cache.get("duckduckgo", "none.example").await, Some(None));
    assert_eq!(cache.get("duckduckgo", "large.example").await, None);
    // the resolvers do not share answers
    assert_eq!(cache.get("google", "example.org").await, None);
    assert_eq!(cache.memory_usage().0, 2);

    // a new process finds the answers on disk
    let restarted = FaviconCache::new(config.clone());
    assert_eq!(
        restarted.get("duckduckgo", "example.org").await,
        Some(favicon(b"png"))
    );
    assert_eq!(
        restarted.get("duckduckgo", "none.example").await,
        Some(None)
    );
    // ... unless they are older than HOLD_TIME
    let expired = FaviconCache::new(CacheConfig {
        hold_time: 0,
        ..config
    });
    assert_eq!(expired.get("duckduckgo", "example.org").await, None);

    // the maintenance drops what is too old, and nothing else
    std::fs::write(folder.join("keep.txt"), "x").unwrap();
    sxn_web::favicons::maintain(&folder, Duration::ZERO, u64::MAX);
    let left: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["keep.txt"]);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn the_memory_cache_is_bounded() {
    let cache = FaviconCache::new(CacheConfig {
        limit_total_bytes: 4096,
        ..CacheConfig::default()
    });
    for index in 0..1000 {
        cache
            .set(
                "duckduckgo",
                &format!("{index}.example"),
                favicon(b"0123456789"),
            )
            .await;
    }
    let (entries, bytes) = cache.memory_usage();
    assert!(bytes <= 4096, "{bytes}");
    assert!(entries > 10 && entries < 100, "{entries}");
    // the newest entries stay
    assert!(cache.get("duckduckgo", "999.example").await.is_some());
}

#[test]
fn favicons_toml_follows_upstream() {
    // upstream's searx/favicons/favicons.toml
    let upstream = r#"
[favicons]

cfg_schema = 1   # config's schema version no.

[favicons.proxy]

# max_age = 5184000             # 60 days / default: 7 days (604800 sec)

[favicons.cache]

# db_url = "/var/cache/searxng/faviconcache.db"  # default: "/tmp/faviconcache.db"
# HOLD_TIME = 5184000                            # 60 days / default: 30 days
"#;
    let config = FaviconConfig::from_toml(upstream).unwrap();
    assert_eq!(config.max_age, 604_800);
    assert_eq!(config.resolver_map, None);
    assert_eq!(config.cache.hold_time, 60 * 60 * 24 * 30);

    let config = FaviconConfig::from_toml(
        r#"
[favicons]
cfg_schema = 1
[favicons.proxy]
max_age = 5_184_000
[favicons.proxy.resolver_map]
"duckduckgo" = "searx.favicons.resolvers.duckduckgo"
"fast" = "searx.favicons.resolvers.kagi"
[favicons.cache]
cache_dir = "/var/cache/miyami/favicons"
BLOB_MAX_BYTES = 40960
MAINTENANCE_MODE = "off"
"#,
    )
    .unwrap();
    assert_eq!(config.max_age, 5_184_000);
    assert_eq!(
        config.resolver_map,
        Some(vec![
            ("duckduckgo".to_string(), "duckduckgo"),
            ("fast".to_string(), "kagi")
        ])
    );
    assert_eq!(config.cache.blob_max_bytes, 40960);
    assert!(!config.cache.maintenance);
    assert_eq!(
        config.cache.cache_dir.as_deref(),
        Some(std::path::Path::new("/var/cache/miyami/favicons"))
    );

    // the schema version is needed, a resolver must exist
    assert!(FaviconConfig::from_toml("[favicons]\n").is_err());
    assert!(FaviconConfig::from_toml(
        "[favicons]\ncfg_schema = 1\n[favicons.proxy.resolver_map]\n\"x\" = \"my.module.resolver\"\n"
    )
    .is_err());
}

const SETTINGS: &str = r#"
use_default_settings: false
search:
  favicon_resolver: duckduckgo
  formats: [html]
server:
  port: 0
  secret_key: "a secret"
engines:
  - name: plain results
    engine: demo_results
    categories: [general]
"#;

fn app(settings: &str) -> axum::Router {
    let settings = Arc::new(Settings::from_yaml(settings).unwrap());
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    router(Arc::new(AppState::new(
        settings,
        engines,
        search,
        build_templates().unwrap(),
        "test".into(),
    )))
}

async fn get(app: &axum::Router, uri: &str, cookie: Option<String>) -> (StatusCode, String, Bytes) {
    let mut request = Request::builder().uri(uri);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .map(|value| value.to_str().unwrap().to_string())
        .unwrap_or_default();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, content_type, body)
}

#[tokio::test]
async fn the_proxy_answers_signed_requests_from_the_cache() {
    let app = app(SETTINGS);
    let cache = sxn_web::favicons::cache();
    cache
        .set("duckduckgo", "cached.example", favicon(b"png"))
        .await;
    cache.set("duckduckgo", "none.example", None).await;

    let (status, content_type, body) =
        get(&app, &favicon_url("a secret", "cached.example"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "image/png");
    assert_eq!(&body[..], b"png");

    // the resolver has no favicon: the default one
    let (status, content_type, body) =
        get(&app, &favicon_url("a secret", "none.example"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "image/svg+xml");
    assert_eq!(&body[..], DEFAULT_FAVICON.as_bytes());

    // no or a wrong signature, a path in the authority
    for uri in [
        "/favicon_proxy?authority=cached.example".to_string(),
        favicon_url("another secret", "cached.example"),
        favicon_url("a secret", "cached.example/x"),
        favicon_url("a secret", ""),
    ] {
        assert_eq!(
            get(&app, &uri, None).await.0,
            StatusCode::BAD_REQUEST,
            "{uri}"
        );
    }

    // a user who turned the favicons off
    let preferences = Preferences {
        favicon_resolver: Some("".into()),
        ..Default::default()
    };
    let cookie = format!("{PREFERENCES_COOKIE}={}", preferences.to_cookie());
    let uri = favicon_url("a secret", "cached.example");
    assert_eq!(
        get(&app, &uri, Some(cookie)).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn the_results_show_the_favicons_of_the_resolver() {
    let (_, _, body) = get(&app(SETTINGS), "/search?q=needle", None).await;
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains(r#"<img class="result__favicon" src="&#x2F;favicon_proxy?authority="#));
    assert!(body.contains(r#"alt="" width="16" height="16" loading="lazy""#));

    // no resolver, no favicons
    let settings = SETTINGS.replace("favicon_resolver: duckduckgo", "favicon_resolver: \"\"");
    let (_, _, body) = get(&app(&settings), "/search?q=needle", None).await;
    assert!(!String::from_utf8_lossy(&body).contains("result__favicon"));
}
