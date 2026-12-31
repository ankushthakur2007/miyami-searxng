//! The languages of the interface: upstream's translations, the locale of
//! a request and the pages written from right to left.
//!
//! The tests use the offline demo engines, they need no network access.

use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

/// An instance with a demo engine; `ui` is its `ui:` section.
fn build_app(ui: &str) -> axum::Router {
    let yaml = format!(
        r#"
use_default_settings: false
general:
  instance_name: "test instance"
search:
  formats: [html, json]
server:
  port: 0
ui:
  {ui}
engines:
  - name: plain results
    engine: demo_results
    shortcut: pr
    categories: [general]
"#
    );
    let settings = Arc::new(Settings::from_yaml(&yaml).expect("settings"));
    let engines = Arc::new(EngineRegistry::from_settings(&settings));
    let search =
        Arc::new(SearchService::new(settings.clone(), engines.clone()).expect("search service"));
    router(Arc::new(AppState::new(
        settings,
        engines,
        search,
        build_templates().expect("templates"),
        "test".to_string(),
    )))
}

/// The body of a GET request with the headers.
async fn get(app: &axum::Router, uri: &str, headers: &[(&str, &str)]) -> String {
    let mut request = Request::builder().uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).to_string()
}

/// The `<html>` tag of a page.
fn html_tag(page: &str) -> &str {
    let start = page.find("<html").expect("an html tag");
    &page[start..start + page[start..].find('>').unwrap() + 1]
}

#[tokio::test]
async fn a_page_is_rendered_in_german() {
    let app = build_app("default_locale: \"\"");
    let page = get(&app, "/preferences", &[("cookie", "locale=de")]).await;
    assert!(html_tag(&page).starts_with(r#"<html lang="de" data-theme"#));
    // upstream's translations: the title, a label, a category, an option
    assert!(page.contains("<h1>Einstellungen</h1>"));
    assert!(page.contains(">Oberflächensprache"));
    assert!(page.contains(">Allgemein</option>"));
    assert!(page.contains(r#"<option value="2">Streng</option>"#));
    // a text of miyami, from its own catalog
    assert!(page.contains(r#"<span class="field__label">Verhalten</span>"#));
    // the footer and the preferences link the search syntax in German
    assert_eq!(page.matches(r#"href="/info/de/search-syntax""#).count(), 2);
    // the strings of app.js
    assert!(page.contains(r#"data-t-copied="Kopiert""#));
}

#[tokio::test]
async fn a_page_is_rendered_in_arabic_from_right_to_left() {
    let app = build_app("default_locale: \"\"");
    let page = get(&app, "/", &[("accept-language", "ar-EG,ar;q=0.9,en;q=0.5")]).await;
    assert!(html_tag(&page).starts_with(r#"<html lang="ar" dir="rtl""#));
    assert!(page.contains(">التفضيلات</a>"));
    // the results page too, with the translated count of the engines
    let results = get(&app, "/search?q=rust", &[("cookie", "locale=ar")]).await;
    assert!(html_tag(&results).contains(r#"dir="rtl""#));
    assert!(results.contains("result for rust"));
    // English stays left to right
    let english = get(&app, "/", &[]).await;
    assert!(html_tag(&english).starts_with(r#"<html lang="en" data-theme"#));
}

#[tokio::test]
async fn the_locale_is_the_preference_then_the_browser_then_the_instance() {
    let lang = |page: String| {
        let tag = html_tag(&page).to_string();
        let start = tag.find("lang=\"").unwrap() + 6;
        tag[start..start + tag[start..].find('"').unwrap()].to_string()
    };
    let app = build_app("default_locale: fr");
    // nothing: the default of the instance
    assert_eq!(lang(get(&app, "/", &[]).await), "fr");
    // the browser comes before the default of the instance
    assert_eq!(
        lang(get(&app, "/", &[("accept-language", "de-DE,de;q=0.9")]).await),
        "de"
    );
    // a browser language without a translation: the default
    assert_eq!(
        lang(get(&app, "/", &[("accept-language", "xx")]).await),
        "fr"
    );
    // the preference (a cookie, a parameter) comes first
    let both = [("accept-language", "de"), ("cookie", "locale=pt-BR")];
    assert_eq!(lang(get(&app, "/", &both).await), "pt-BR");
    assert_eq!(
        lang(get(&app, "/?locale=zh-Hant-TW", &[("accept-language", "de")]).await),
        "zh-TW"
    );
    // an unknown locale is ignored
    let unknown = [("accept-language", "de"), ("cookie", "locale=xx")];
    assert_eq!(lang(get(&app, "/", &unknown).await), "de");
    // without a default: English
    let plain = build_app("default_locale: \"\"");
    assert_eq!(lang(get(&plain, "/", &[]).await), "en");
    // a locked locale is the one of the instance
    let locked = build_app("default_locale: fr\npreferences:\n  lock: [locale]");
    let both = [("accept-language", "de"), ("cookie", "locale=ar")];
    assert_eq!(lang(get(&locked, "/", &both).await), "fr");
}

#[tokio::test]
async fn the_search_language_is_not_the_interface_language() {
    let app = build_app("default_locale: \"\"");
    let german = [("cookie", "locale=de")];
    // `:fr` and `language=fr` choose the search language only
    let page = get(&app, "/search?q=%3Afr+rust", &german).await;
    assert!(html_tag(&page).starts_with(r#"<html lang="de""#));
    assert!(page.contains(r#"<input type="hidden" name="language" value="fr">"#));
    let page = get(&app, "/search?q=rust&language=fr", &german).await;
    assert!(html_tag(&page).starts_with(r#"<html lang="de""#));
    // the interface language does not choose the search language
    let page = get(&app, "/search?q=rust", &german).await;
    assert!(page.contains(r#"<input type="hidden" name="language" value="auto">"#));
    // the JSON of the search API keeps its shape
    let json = get(&app, "/search?q=rust&format=json", &german).await;
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["results"][0]["title"], "result for rust");
}

#[tokio::test]
async fn the_search_syntax_is_in_the_language_of_the_url() {
    let app = build_app("default_locale: \"\"");
    let english = get(&app, "/info/en/search-syntax", &[]).await;
    assert!(english.contains(r#"<div lang="en" dir="ltr">"#));
    let sections = |page: &str| page.matches(r#"<section class="doc">"#).count();
    for (locale, lang, title) in [
        ("de", r#"lang="de" dir="ltr""#, "Operatoren"),
        ("fr", r#"lang="fr" dir="ltr""#, "Opérateurs"),
        ("id", r#"lang="id" dir="ltr""#, "Operator"),
        ("it", r#"lang="it" dir="ltr""#, "Operatori"),
        ("fa-IR", r#"lang="fa" dir="rtl""#, "عملگرها"),
    ] {
        let uri = format!("/info/{locale}/search-syntax");
        let page = get(&app, &uri, &[]).await;
        assert!(page.contains(&format!("<div {lang}>")), "{locale}");
        assert!(page.contains(&format!("<h2>{title}</h2>")), "{locale}");
        assert_eq!(sections(&page), sections(&english), "{locale}");
    }
    // a locale without a text of its own: English in its frame
    let japanese = [("cookie", "locale=ja")];
    let page = get(&app, "/info/ja/search-syntax", &japanese).await;
    assert!(page.contains("<h1>検索構文</h1>"));
    assert!(page.contains(r#"<div lang="en" dir="ltr">"#));
}

#[tokio::test]
async fn the_rss_stylesheet_is_translated() {
    let app = build_app("default_locale: \"\"");
    let xsl = get(&app, "/rss.xsl", &[("accept-language", "fr")]).await;
    assert!(xsl.contains(r#"lang="fr" data-theme"#));
    assert!(xsl.contains(r#"Flux RSS : « <xsl:value-of select="$query" /> »"#));
    assert!(xsl.contains(r#"Ouvrir dans <xsl:value-of select="$instance" />"#));
    let xsl = get(&app, "/rss.xsl", &[("cookie", "locale=ar")]).await;
    assert!(xsl.contains(r#"lang="ar" dir="rtl""#));
    let english = get(&app, "/rss.xsl", &[]).await;
    assert!(english.contains(r#"RSS feed: “<xsl:value-of select="$query" />”"#));
    assert!(english.contains("Open in <xsl"));
}
