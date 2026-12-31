//! Upstream's settings.yml (the copy of `searx/settings.yml` in sxn-core's
//! fixtures, revision 66aa12c6 of 2026-12-29) loads every enabled default
//! and every engine whose module miyami implements, under
//! upstream's names, module names and module parameters.

use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;

#[test]
fn the_upstream_settings_load_every_implemented_engine() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sxn-core/tests/fixtures/upstream_settings.yml"
    );
    let settings = Settings::from_file(std::path::Path::new(path)).unwrap();
    let registry = EngineRegistry::from_settings(&settings);
    // an engine is loaded or its module is not implemented yet: none is broken
    let broken: Vec<&str> = settings
        .engines
        .iter()
        .map(|engine| engine.name.as_str())
        .filter(|name| registry.get(name).is_none())
        .filter(|name| !registry.not_implemented().iter().any(|n| n == name))
        .collect();
    assert!(broken.is_empty(), "{broken:?}");
    // the user's own file: the engines are not the built-in defaults
    assert!(settings.engines.iter().all(|engine| !engine.builtin));
    // Settings has already excluded inactive engines, engines requiring Tor
    // and engines with private tokens. Every enabled default in this upstream
    // revision is public, requires no operator credentials and must be loaded.
    let enabled: Vec<_> = settings
        .engines
        .iter()
        .filter(|engine| !engine.disabled)
        .collect();
    assert_eq!(enabled.len(), 80);
    for engine in enabled {
        assert!(
            registry.get(&engine.name).is_some(),
            "{} is not loaded",
            engine.name
        );
        assert!(
            registry.enabled_by_default(&engine.name),
            "{} is off",
            engine.name
        );
    }
    // upstream's tabs; `other` for an engine without a tab category
    assert_eq!(registry.tabs()[..3], ["general", "images", "videos"]);
    let wordnik = registry.get("wordnik").unwrap();
    assert_eq!(wordnik.categories(), ["dictionaries", "define", "other"]);
}

#[test]
fn the_deployed_instance_runs_its_77_engines() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/settings.yml");
    let settings = Settings::from_file(std::path::Path::new(path)).unwrap();
    let registry = EngineRegistry::from_settings(&settings);
    let mut enabled: Vec<String> = registry
        .names()
        .into_iter()
        .filter(|name| registry.enabled_by_default(name))
        .collect();
    enabled.sort();
    // engines under upstream's names (instant answer, open
    // library, wikimedia commons, europe pmc and hex.pm were renamed)
    let mut expected = [
        "arxiv",
        "bing",
        "bing images",
        "bing news",
        "brave.images",
        "brave.news",
        "brave.videos",
        "crates.io",
        "crossref",
        "currency",
        "ddg definitions",
        "docker hub",
        "duckduckgo",
        "duckduckgo images",
        "duckduckgo news",
        "duckduckgo videos",
        "europepmc",
        "github",
        "google news",
        "hackernews",
        "hex",
        "internet archive",
        "maven",
        "musicbrainz",
        "mwmbl",
        "mymemory translated",
        "nuget",
        "openalex",
        "openlibrary",
        "openstreetmap",
        "openverse",
        "packagist",
        "products",
        "pubmed",
        "right dao",
        "rubygems",
        "seznam",
        "stackoverflow",
        "wiby",
        "wikicommons.images",
        "wikidata",
        "wikipedia",
        "wordnik",
        "youtube",
        // upstream default engines included in the deployment
        "500px",
        "bing videos",
        "chefkoch",
        "dailymotion",
        "genius",
        "gentoo",
        "google cse",
        "google cse images",
        "lemmy comments",
        "lemmy communities",
        "lemmy posts",
        "lemmy users",
        "mastodon hashtags",
        "mastodon users",
        "mixcloud",
        "pdbe",
        "pexels",
        "photon",
        "pinterest",
        "piratebay",
        "radio browser",
        "sepiasearch",
        "shopify stock",
        "soundcloud",
        "stocksnap",
        "tootfinder",
        "unsplash",
        "wikinews",
        "wiktionary",
        "wttr.in",
    ];
    expected.sort();
    assert_eq!(enabled, expected);
    // off, but loaded: their bangs work
    for name in ["brave", "public instances", "yahoo"] {
        assert!(!registry.enabled_by_default(name), "{name}");
    }
    assert_eq!(registry.len(), 77);
    assert_eq!(registry.get("photon").unwrap().categories(), ["maps"]);
    assert!(registry.not_implemented().is_empty());
    // the same backends: miyami's own engines where upstream has a generic one
    assert_eq!(registry.get("wiby").unwrap().engine_type(), "wiby");
    assert_eq!(
        registry.get("packagist").unwrap().engine_type(),
        "packagist"
    );
    assert_eq!(registry.get("rubygems").unwrap().engine_type(), "rubygems");
    assert_eq!(
        registry.tabs(),
        [
            "general",
            "images",
            "videos",
            "news",
            "maps",
            "music",
            "it",
            "science",
            "files",
            "books",
            "shopping",
            "social media"
        ]
    );
}
