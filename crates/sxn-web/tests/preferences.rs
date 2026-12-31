//! The preferences in the web interface: the form, the cookies, the
//! `preferences` value of upstream, the lock, and the routes around them
//! (`/clear_cookies`, `/engine_descriptions.json`, `/rss.xsl`, `/image`,
//! `/info`).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

/// A value of an upstream instance (see `sxn-core/tests/preferences.rs`):
/// general,images; de-DE; fr; google; duckduckgo favicons; image proxy;
/// POST; safe search 2; black; centered; url host; demo__general off.
const UPSTREAM: &str = "eJxdkTtPBDEMhH8NaRAU16fi0YIEfeTLzmaj9dpH7Bzsv0fHHsejcGGPZj7LzuQo2iosFgga8dXuri5UYIFJSqeCOODm_iGwZmLEsQXqrlmXA8MRi2phhJGONaukBlM-osWh5_lURcNXXjo0_Vjja-sIC3zSIT4_vbwGoxEGanmKu-ATFkSrp-zQYJ3dkkoSvCenfXwkNoRB6y-O1lttJWymZL4y4p4pzyFDHC0R1yILxDf4W0dbU5Xk1RnnyG2DEypvF1mTgZH9rE_qM1aLx7qE3jiN2hZyr1LipOZhqEZ7xpAgpQosDlg0pZ-bdplF3-V60y9KgPz1qU9o1__dv6fn71yIB-6lisVMnDuTa7uEfksT2XRugusMsUj7fLW7GzB-Ahuqxn4=";

/// An application with the demo engines and `extra` settings.
fn build_app(extra: &str) -> axum::Router {
    let yaml = format!(
        r#"
use_default_settings: false
general:
  instance_name: "test instance"
search:
  formats: [html, json, csv, rss]
  plugins: [calculator]
  # without favicons.toml the instance offers only this resolver (upstream)
  favicon_resolver: duckduckgo
server:
  port: 0
  secret_key: "a real secret"
doi_resolvers:
  oadoi.org: https://oadoi.org/
  doi.org: https://doi.org/
default_doi_resolver: oadoi.org
{extra}
engines:
  - name: demo
    engine: demo_offline
    shortcut: dm
    categories: [general]
  - name: wikipedia
    engine: demo_offline
    categories: [general]
  - name: plain results
    engine: demo_results
    categories: [general, images]
    about:
      description: The engine of the tests.
"#
    );
    let settings = Arc::new(Settings::from_yaml(&yaml).expect("settings"));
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

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Answer {
    /// The cookies that are set (`name=value`).
    fn cookies(&self) -> Vec<String> {
        let cookies = self.headers.get_all("set-cookie").iter();
        cookies
            .filter_map(|value| value.to_str().ok()?.split(';').next().map(str::to_string))
            .collect()
    }

    /// The cookies as a request header.
    fn cookie_header(&self) -> String {
        self.cookies().join("; ")
    }
}

async fn send(app: &axum::Router, method: &str, uri: &str, cookie: &str, body: &str) -> Answer {
    let mut request = Request::builder().method(method).uri(uri);
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    if method == "POST" {
        request = request.header("content-type", "application/x-www-form-urlencoded");
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

async fn get(app: &axum::Router, uri: &str, cookie: &str) -> Answer {
    send(app, "GET", uri, cookie, "").await
}

/// The form of the page with every preference changed.
const FORM: &str = "category=images&language=de-AT&autocomplete=google&favicon_resolver=duckduckgo\
&doi_resolver=doi.org&safesearch=2&time_range=week&tokens=abc&locale=fr&simple_style=black\
&url_formatting=host&results_on_new_tab=1&center_alignment=1&infinite_scroll=1&method=POST\
&image_proxy=1&query_in_title=1&engine_demo__general=off&plugin_calculator=off&preferences=";

#[tokio::test]
async fn the_form_saves_every_preference() {
    let app = build_app("");
    let saved = send(&app, "POST", "/preferences", "", FORM).await;
    assert_eq!(saved.status, StatusCode::OK);
    assert!(saved.body.contains(r#"<html lang="fr""#));
    assert!(saved.body.contains("Préférences enregistrées."));
    let cookies = saved.cookies();
    for cookie in [
        "categories=images",
        "language=de-AT",
        "locale=fr",
        "autocomplete=google",
        "favicon_resolver=duckduckgo",
        "image_proxy=1",
        "method=POST",
        "safesearch=2",
        "theme=simple",
        "results_on_new_tab=1",
        "doi_resolver=doi.org",
        "simple_style=black",
        "center_alignment=1",
        "query_in_title=1",
        // the box was not sent
        "search_on_category_select=0",
        "url_formatting=host",
        "infinite_scroll=1",
        "time_range=week",
        "disabled_engines=demo__general",
        "enabled_engines=",
        "disabled_plugins=calculator",
        "tokens=abc",
    ] {
        assert!(
            cookies.contains(&cookie.to_string()),
            "{cookie}: {cookies:?}"
        );
    }

    // the page of the saved preferences shows them
    let page = get(&app, "/preferences", &saved.cookie_header()).await;
    for selected in [
        r#"<option value="de-AT" selected>"#,
        r#"<option value="google" selected>"#,
        r#"<option value="black" selected>"#,
        r#"<option value="host" selected>"#,
        r#"<option value="fr" lang="fr" selected>"#,
        r#"<option value="doi.org" selected>"#,
        r#"<option value="images" selected>"#,
    ] {
        assert!(page.body.contains(selected), "{selected}");
    }
    assert!(page.body.contains(r#"<body class="center-alignment">"#));
    assert!(page.body.contains(r#"data-theme="black""#));
}

#[tokio::test]
async fn the_page_offers_the_choices_of_the_instance() {
    let app = build_app("");
    let page = get(&app, "/preferences", "").await.body;
    // a language selector of the offered languages, the interface languages
    assert!(page.contains("Deutsch-Österreich [de-AT]"));
    assert!(page.contains(r#"<option value="auto" selected>Auto-detect [auto]</option>"#));
    assert!(page.contains(r#"<option value="fr" lang="fr">Français (French)</option>"#));
    // the backends, the engines per category with their switch, shortcut
    // and description, the plugins
    assert!(page.contains(r#"<option value="google">google</option>"#));
    // the favicon resolvers of the instance only (upstream `resolver_map`)
    assert!(page.contains(r#"name="favicon_resolver""#));
    assert!(!page.contains("allesedv"));
    assert!(page.contains(r#"name="engine_plain_results__images""#));
    assert!(page.contains("!dm"));
    assert!(page.contains("The engine of the tests."));
    assert!(page.contains("Wikipedia is a free online encyclopedia"));
    assert!(page.contains(r#"name="plugin_calculator""#));
    // the plugin and answerer descriptions of their registries
    assert!(page.contains("Parses and solves mathematical expressions."));
    assert!(page.contains("Random value generator"));
    // the export of the preferences
    assert!(page.contains("/preferences?preferences=eJ"));
    assert!(page.contains("data-copy=\"eJ"));
    assert!(page.contains(r#"name="preferences""#));
    // no hotkeys
    assert!(!page.contains("hotkeys"));
}

#[tokio::test]
async fn the_saved_preferences_are_applied() {
    let app = build_app("");
    let cookie = "url_formatting=host; center_alignment=1; simple_style=dark";
    let page = get(&app, "/search?q=test&categories=general", cookie).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page
        .body
        .contains(r#"<span class="result__host">example.com</span></div>"#));
    // the favicon of the instance's resolver goes before the formatted URL
    let url_line = page
        .body
        .find(r#"<div class="result__url""#)
        .expect("url line");
    let favicon = page
        .body
        .find(r#"<img class="result__favicon""#)
        .expect("favicon");
    let host = page
        .body
        .find(r#"<span class="result__host">"#)
        .expect("host");
    assert!(url_line < favicon && favicon < host);
    assert!(page.body.contains(r#"<body class="center-alignment">"#));
    assert!(page.body.contains(r#"data-theme="dark""#));

    let page = get(
        &app,
        "/search?q=test&categories=general",
        "url_formatting=full",
    )
    .await;
    assert!(page.body.contains(r#"<span class="result__host">https:"#));
    let page = get(&app, "/search?q=test&categories=general", "").await;
    // the default: the host, then the path as upstream's pretty_url
    assert!(page
        .body
        .contains(r#"<span class="result__host">example.com</span><span class="result__path">"#));
    assert!(page.body.contains("<body>"));

    // an engine switched off in a category is not asked there
    let cookie = "disabled_engines=plain%20results__general";
    let page = get(
        &app,
        "/search?q=test&categories=general&format=json",
        cookie,
    )
    .await;
    assert!(!page.body.contains("example.com/page"), "{}", page.body);
    let page = get(&app, "/search?q=test&categories=images&format=json", cookie).await;
    assert!(page.body.contains("example.com/page"));
}

#[tokio::test]
async fn a_restore_url_saves_the_preferences_of_another_instance() {
    let app = build_app("");
    let answer = get(&app, &format!("/preferences?preferences={UPSTREAM}"), "").await;
    assert_eq!(answer.status, StatusCode::OK);
    let cookies = answer.cookies();
    for cookie in [
        "language=de-DE",
        "simple_style=black",
        "url_formatting=host",
        "method=POST",
        "disabled_engines=demo__general",
    ] {
        assert!(
            cookies.contains(&cookie.to_string()),
            "{cookie}: {cookies:?}"
        );
    }

    // only a preview: shown, not saved
    let uri = format!("/preferences?preferences={UPSTREAM}&preferences_preview_only=true");
    let preview = get(&app, &uri, "").await;
    assert!(preview.cookies().is_empty());
    // in the interface language of the link (upstream's French translation)
    assert!(preview.body.contains(r#"<html lang="fr""#));
    assert!(preview.body.contains("Ceci est un aperçu des paramètres"));

    assert!(preview.body.contains(r#"<option value="de-DE" selected>"#));

    // a pasted hash comes with the form
    let body = format!("language=en&preferences={UPSTREAM}");
    let pasted = send(&app, "POST", "/preferences", "", &body).await;
    assert!(pasted.cookies().contains(&"language=de-DE".to_string()));
}

#[tokio::test]
async fn the_search_url_applies_the_preferences_without_saving_them() {
    let app = build_app("");
    let uri = format!("/search?q=test&categories=general&preferences={UPSTREAM}");
    let page = get(&app, &uri, "").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.cookies().is_empty());
    assert!(page.body.contains(r#"data-theme="black""#));
    assert!(page
        .body
        .contains(r#"<span class="result__host">example.com</span></div>"#));
    // a parameter of the URL counts for this request too (upstream)
    let page = get(
        &app,
        "/search?q=test&categories=general&url_formatting=full",
        "",
    )
    .await;
    assert!(page.body.contains(r#"<span class="result__host">https:"#));
}

#[tokio::test]
async fn a_locked_preference_is_neither_shown_nor_saved() {
    let app = build_app("preferences:\n  lock: [method, autocomplete]\n");
    let page = get(&app, "/preferences", "").await.body;
    assert!(!page.contains(r#"name="method""#));
    assert!(!page.contains(r#"name="autocomplete""#));
    assert!(page.contains(r#"name="safesearch""#));

    let saved = send(&app, "POST", "/preferences", "", FORM).await;
    let cookies = saved.cookies();
    assert!(!cookies.iter().any(|cookie| cookie.starts_with("method=")));
    assert!(!cookies
        .iter()
        .any(|cookie| cookie.starts_with("autocomplete=")));
    assert!(cookies.contains(&"safesearch=2".to_string()));
    // a cookie cannot change it either
    let page = get(&app, "/", "method=POST").await.body;
    assert!(page.contains(r#"method="get""#));
}

#[tokio::test]
async fn an_old_cookie_still_works_and_is_replaced() {
    let app = build_app("");
    // the JSON cookie of earlier versions (safe search 1, the engine off)
    let old = "searxng-preferences=%7B%22safesearch%22%3A1%2C%22disabled_engines%22%3A%5B%22plain%20results%22%5D%7D";
    let page = get(&app, "/preferences", old).await.body;
    assert!(page.contains(r#"<option value="1" selected>Moderate</option>"#));
    let page = get(&app, "/search?q=test&categories=images&format=json", old).await;
    assert!(!page.body.contains("example.com/page"));

    let saved = send(&app, "POST", "/preferences", old, "safesearch=1").await;
    let cookies = saved.cookies();
    assert!(cookies.contains(&"searxng-preferences=".to_string()));
    assert!(cookies.contains(&"safesearch=1".to_string()));
    assert!(cookies.contains(
        &"disabled_engines=plain%20results__general%2Cplain%20results__images".to_string()
    ));
}

#[tokio::test]
async fn clear_cookies_deletes_every_cookie() {
    let app = build_app("");
    let answer = get(&app, "/clear_cookies", "language=de; searxng-theme=dark").await;
    assert_eq!(answer.status, StatusCode::FOUND);
    assert_eq!(answer.headers["location"], "/");
    let deleted: Vec<&str> = answer
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    assert_eq!(deleted.len(), 2);
    assert!(deleted
        .iter()
        .all(|cookie| cookie.contains("Max-Age=0") && cookie.contains("Path=/")));
    assert!(deleted[0].starts_with("language=;"));
}

#[tokio::test]
async fn the_engine_descriptions_follow_upstream() {
    let app = build_app("");
    let answer = get(&app, "/engine_descriptions.json", "").await;
    assert_eq!(answer.status, StatusCode::OK);
    let descriptions: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
    let wikipedia = descriptions["wikipedia"].as_array().unwrap();
    assert!(wikipedia[0]
        .as_str()
        .unwrap()
        .starts_with("Wikipedia is a free online encyclopedia"));
    assert_eq!(wikipedia[1], "wikipedia");
    // a reference is resolved (upstream: duckduckgo refers to another entry)
    assert!(descriptions["duckduckgo"][0].as_str().is_some());
    assert_ne!(descriptions["duckduckgo"][1], "ref");
    // the description of the settings wins
    assert_eq!(
        descriptions["plain results"],
        serde_json::json!(["The engine of the tests.", "SearXNG config"])
    );

    // the language of the interface
    let german = get(&app, "/engine_descriptions.json", "locale=de").await;
    let german: serde_json::Value = serde_json::from_str(&german.body).unwrap();
    assert_ne!(german["wikipedia"][0], descriptions["wikipedia"][0]);
}

#[tokio::test]
async fn the_rss_results_have_a_stylesheet() {
    let app = build_app("");
    let xsl = get(&app, "/rss.xsl", "").await;
    assert_eq!(xsl.status, StatusCode::OK);
    assert!(xsl.headers["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/xsl"));
    assert!(xsl.body.contains("xsl:stylesheet"));
    let feed = get(&app, "/search?q=test&format=rss", "").await.body;
    assert!(feed.contains(r#"<?xml-stylesheet href="/rss.xsl" type="text/xsl"?>"#));
}

#[tokio::test]
async fn image_is_the_image_proxy() {
    let app = build_app("");
    let image = "http://127.0.0.1/image.png";
    let unsigned = format!(
        "/image?url={}",
        url::form_urlencoded::byte_serialize(image.as_bytes()).collect::<String>()
    );
    assert_eq!(
        get(&app, &unsigned, "").await.status,
        StatusCode::BAD_REQUEST
    );
    // signed, the url is checked next (and refused, it is local)
    let signed =
        sxn_web::routes::image_proxify("a real secret", image).replace("/image_proxy?", "/image?");
    assert_eq!(get(&app, &signed, "").await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_search_syntax_page() {
    let app = build_app("");
    let page = get(&app, "/info/en/search-syntax", "").await;
    assert_eq!(page.status, StatusCode::OK);
    for syntax in [
        "!wp paris",
        ":fr",
        "&lt;3",
        "!!wfr",
        "site:",
        "filetype:",
        "intitle:",
        "inurl:",
        "before:",
        "after:",
        "-word",
        "\"exact phrase\"",
    ] {
        assert!(page.body.contains(syntax), "{syntax}");
    }
    // translated documentation is available at the same route
    assert_eq!(
        get(&app, "/info/de/search-syntax", "").await.status,
        StatusCode::OK
    );
    // no about page or unknown language
    assert_eq!(
        get(&app, "/info/en/about", "").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, "/info/xx/search-syntax", "").await.status,
        StatusCode::NOT_FOUND
    );
}
