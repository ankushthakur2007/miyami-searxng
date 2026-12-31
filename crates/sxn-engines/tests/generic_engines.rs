//! The generic `json_engine` and `xpath` engines with the upstream
//! configurations of the shipped settings: every configuration builds (every
//! XPath expression compiles) and saved responses become results.

use sxn_core::engine::EngineResponse;
use sxn_core::settings::{EngineSettings, Settings};
use sxn_engines::json_engine::JsonEngine;
use sxn_engines::xpath::XPathEngine;
use sxn_engines::EngineRegistry;

fn defaults() -> Settings {
    Settings::from_yaml("use_default_settings: true").unwrap()
}

fn shipped(name: &str) -> EngineSettings {
    defaults()
        .engine(name)
        .cloned()
        .unwrap_or_else(|| panic!("{name} is not in the default settings"))
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn json(name: &str, file: &str) -> EngineResponse {
    JsonEngine::new(shipped(name))
        .unwrap()
        .parse(&fixture(file))
        .unwrap()
}

fn xpath(name: &str, file: &str) -> EngineResponse {
    XPathEngine::new(shipped(name))
        .unwrap()
        .parse(&fixture(file))
        .unwrap()
}

#[test]
fn every_generic_engine_of_the_default_settings_builds() {
    let mut count = 0;
    // the file as it is: Settings drops the inactive and onion engines
    let shipped: Settings =
        serde_yaml::from_str(include_str!("../../sxn-core/default_settings.yml")).unwrap();
    for engine in &shipped.engines {
        // XPathEngine::new compiles every expression
        let built = match engine.engine_type() {
            "xpath" => XPathEngine::new(engine.clone()).map(drop),
            "json_engine" => JsonEngine::new(engine.clone()).map(drop),
            _ => continue,
        };
        built.unwrap_or_else(|error| panic!("{}: {error}", engine.name));
        count += 1;
    }
    // upstream's generic engines
    assert_eq!(count, 42);
}

#[test]
fn the_active_and_disabled_generic_engines_are_loaded() {
    let registry = EngineRegistry::from_settings(&defaults());
    for name in [
        "etymonline",
        "hoogle",
        "mankier",
        "mdn",
        "openairedatasets",
        "openairepublications",
    ] {
        assert!(registry.get(name).is_some(), "{name} is not loaded");
    }
    // inactive, an onion engine without Tor
    for name in ["authentic", "kozmonavt", "torch"] {
        assert!(registry.get(name).is_none(), "{name} is loaded");
    }
    // a disabled engine is loaded, but off by default
    assert!(registry.get("lobste.rs").is_some());
    assert!(!registry.enabled_by_default("lobste.rs"));
    let openaire = registry.capabilities("openairedatasets");
    assert!(openaire.paging && !openaire.time_range_support);
    assert!(!registry.capabilities("mankier").paging);
}

#[test]
fn mankier() {
    let response = json("mankier", "mankier.json");
    assert!(response.results.len() > 5);
    let first = &response.results[0];
    assert_eq!(first.url, "https://www.mankier.com/1/grep");
    assert_eq!(first.title, "grep");
    assert_eq!(first.content, "print lines that match patterns");
    assert_eq!(first.category, "it");
}

#[test]
fn mdn() {
    let response = json("mdn", "mdn.json");
    assert!(response.results.len() > 5);
    let first = &response.results[0];
    assert_eq!(
        first.url,
        "https://developer.mozilla.org/en-US/docs/Learn_web_development/Core/CSS_layout/Flexbox"
    );
    assert_eq!(first.title, "Flexbox");
    assert!(first
        .content
        .starts_with("Flexbox is a one-dimensional layout method"));
}

#[test]
fn openaire() {
    let datasets = json("openairedatasets", "openairedatasets.json");
    assert_eq!(datasets.results.len(), 3);
    let first = &datasets.results[0];
    assert_eq!(first.url, "https://doi.org/10.1515/energyo.0119.00002");
    assert_eq!(first.title, "Climate, climate change and climate system");
    assert_eq!(first.category, "science");

    let publications = json("openairepublications", "openairepublications.json");
    assert_eq!(publications.results.len(), 3);
    for result in &publications.results {
        assert!(result.url.starts_with("http"), "{}", result.url);
        assert!(!result.title.is_empty());
        // content_html_to_text
        assert!(!result.content.contains('<'), "{}", result.content);
    }
}

#[test]
fn hoogle() {
    let response = xpath("hoogle", "hoogle.html");
    assert_eq!(response.results.len(), 25);
    let first = &response.results[0];
    assert_eq!(
        first.url,
        "https://hackage.haskell.org/package/base/docs/Prelude.html#v:map"
    );
    assert_eq!(first.title, "map :: (a -> b) -> [a] -> [b]");
    assert_eq!(first.content, "base Prelude Data.List GHC.Base GHC.List");
    assert_eq!(first.category, "it");
}

#[test]
fn pub_dev() {
    let response = xpath("pub.dev", "pubdev.html");
    assert_eq!(response.results.len(), 10);
    let first = &response.results[0];
    // a relative link joined with the search URL
    assert_eq!(first.url, "https://pub.dev/packages/http");
    assert_eq!(first.title, "http");
    assert_eq!(
        first.content,
        "A composable, multi-platform, Future-based API for HTTP requests."
    );
}

#[test]
fn erowid() {
    // no results_xpath: the url, title and content lists are zipped
    let response = xpath("erowid", "erowid.html");
    assert_eq!(response.results.len(), 30);
    let first = &response.results[0];
    assert_eq!(first.url, "https://www.erowid.org/chemicals/caffeine/");
    assert_eq!(first.title, "Caffeine Vault");
    assert!(first
        .content
        .starts_with("Information about Caffeine including basics"));
    let last = &response.results[29];
    assert_eq!(
        last.url,
        "https://www.erowid.org/experiences/exp.php?ID=64227"
    );
    assert!(last.content.contains("Subtle Caffeine Buzz"));
}
