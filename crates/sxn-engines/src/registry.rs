//! The engine registry: builds the configured engines and resolves bangs
//! (the external bangs are in [`crate::bangs`]).

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use sxn_core::engine::{Capabilities, Engine};
use sxn_core::model::EngineRef;
use sxn_core::query::BangContext;
use sxn_core::settings::{EngineSettings, Settings};

use crate::brave::{BraveCategory, BraveMedia};
use crate::currency::Currency;
use crate::dictionary::{Dictionary, Translator, Wordnik};
use crate::extra::{
    Archive, Commons, Crates, DockerHub, EuropePmc, Openverse, Products, PubMed, Registry,
    RegistryKind,
};
use crate::general::{
    BingWeb, BraveWeb, DemoOffline, DemoResults, DuckDuckGoWeb, Ecosia, GoogleWeb, Marginalia,
    MojeekWeb, Mwmbl, Presearch, Qwant, RightDao, Seznam, StartpageWeb, Wikipedia, Yahoo,
};
use crate::instances::SearxngInstances;
use crate::instant::InstantAnswer;
use crate::json_engine::JsonEngine;
use crate::media::{
    BingImages, BingNews, DuckDuckGoImages, DuckDuckGoNews, DuckDuckGoVideos, GoogleImages,
    GoogleNews, YouTube,
};
use crate::science::{Arxiv, Crossref, GoogleScholar, SemanticScholar};
use crate::tech::{GitHub, HackerNews, Reddit, StackOverflow};
use crate::traits::EngineTraits;
use crate::vertical::{Books, Maps, Music, Papers};
use crate::wiby::Wiby;
use crate::wikidata::Wikidata;
use crate::xpath::XPathEngine;

/// Registry of all configured engines.
pub struct EngineRegistry {
    engines: HashMap<String, Arc<dyn Engine>>,
    categories: HashMap<String, Vec<String>>,
    category_list: Vec<String>,
    /// `categories_as_tabs` of the settings (empty: every category is a tab).
    tabs: Vec<String>,
    shortcuts: HashMap<String, String>,
    weights: HashMap<String, f64>,
    trusts: HashMap<String, f64>,
    capabilities: HashMap<String, Capabilities>,
    traits: HashMap<String, EngineTraits>,
    /// The engines that are off by default (`disabled: true`).
    disabled: HashSet<String>,
    /// The engines whose module miyami does not implement (yet).
    not_implemented: Vec<String>,
}

impl EngineRegistry {
    /// Build the registry from the settings.
    ///
    /// Like upstream, a `disabled` engine is loaded: it is off by default,
    /// but its bang, the `engines` parameter and the preferences select it.
    pub fn from_settings(settings: &Settings) -> Self {
        let mut registry = EngineRegistry {
            engines: HashMap::new(),
            categories: HashMap::new(),
            category_list: Vec::new(),
            tabs: settings.categories_as_tabs.clone(),
            shortcuts: HashMap::new(),
            weights: HashMap::new(),
            trusts: HashMap::new(),
            capabilities: HashMap::new(),
            traits: HashMap::new(),
            disabled: HashSet::new(),
            not_implemented: Vec::new(),
        };

        // Settings already dropped the inactive and onion (without Tor) engines
        for engine_settings in &settings.engines {
            let engine_type = engine_settings.engine_type();
            let kind = builtin_kind(engine_settings);
            // upstream: the module's categories unless the settings name some,
            // `other` when none of them is a tab
            let mut engine_settings = engine_settings.clone();
            if engine_settings.categories.is_empty() {
                let defaults = match kind {
                    Some(kind) => builtin_categories(kind),
                    None => crate::fam_av::categories(engine_type)
                        .or_else(|| crate::fam_images::categories(engine_type))
                        .or_else(|| crate::fam_social::categories(engine_type))
                        .or_else(|| crate::fam_misc::categories(engine_type))
                        .unwrap_or(&["general"]),
                };
                engine_settings.categories = defaults.iter().map(|c| c.to_string()).collect();
            }
            let tabs = &registry.tabs;
            if !tabs.is_empty() && !engine_settings.categories.iter().any(|c| tabs.contains(c)) {
                engine_settings.categories.push("other".to_string());
            }
            let engine_settings = &engine_settings;

            let built = match kind {
                Some(kind) => Some(build_engine(kind, engine_settings)),
                None => crate::fam_av::build(engine_type, engine_settings)
                    .or_else(|| crate::fam_images::build(engine_type, engine_settings))
                    .or_else(|| crate::fam_social::build(engine_type, engine_settings))
                    .or_else(|| crate::fam_misc::build(engine_type, engine_settings)),
            };
            let Some(built) = built else {
                // the built-in defaults list every upstream engine: only the
                // ones the user configured are worth a warning
                if engine_settings.builtin {
                    tracing::debug!(
                        "engine '{}': the module '{engine_type}' is not implemented yet",
                        engine_settings.name
                    );
                } else {
                    tracing::warn!(
                        "engine '{}' is not loaded: the module '{engine_type}' is not implemented yet",
                        engine_settings.name
                    );
                }
                registry.not_implemented.push(engine_settings.name.clone());
                continue;
            };
            let (traits, engine) =
                match built.and_then(|engine| Ok((EngineTraits::of(engine_settings)?, engine))) {
                    Ok(built) => built,
                    Err(error) => {
                        tracing::warn!("engine '{}' is not loaded: {error}", engine_settings.name);
                        continue;
                    }
                };
            let capabilities = match kind {
                Some(kind) => builtin_capabilities(kind),
                None => crate::fam_av::capabilities(engine_type)
                    .or_else(|| crate::fam_images::capabilities(engine_type))
                    .or_else(|| crate::fam_social::capabilities(engine_type))
                    .or_else(|| crate::fam_misc::capabilities(engine_type))
                    .unwrap_or_default(),
            };
            registry.capabilities.insert(
                engine_settings.name.clone(),
                capabilities.with_settings(engine_settings),
            );
            registry.traits.insert(engine_settings.name.clone(), traits);
            if engine_settings.disabled {
                registry.disabled.insert(engine_settings.name.clone());
            }

            for category in &engine_settings.categories {
                registry
                    .categories
                    .entry(category.clone())
                    .or_default()
                    .push(engine_settings.name.clone());
            }
            if let Some(shortcut) = &engine_settings.shortcut {
                // a shortcut that is configured twice stays with the first engine
                match registry.shortcuts.entry(shortcut.to_lowercase()) {
                    Entry::Occupied(taken) => tracing::warn!(
                        "the shortcut '{}' of the engine '{}' is already used by '{}', it is ignored",
                        shortcut,
                        engine_settings.name,
                        taken.get()
                    ),
                    Entry::Vacant(free) => {
                        free.insert(engine_settings.name.clone());
                    }
                }
            }
            registry
                .weights
                .insert(engine_settings.name.clone(), engine.weight());
            registry
                .trusts
                .insert(engine_settings.name.clone(), engine_settings.trust);
            registry
                .engines
                .insert(engine_settings.name.clone(), engine);
        }

        registry.category_list = registry.categories.keys().cloned().collect();
        registry.category_list.sort();

        registry
    }

    /// Is the engine on by default (not `disabled` in the settings)?
    pub fn enabled_by_default(&self, name: &str) -> bool {
        !self.disabled.contains(name)
    }

    /// The engines that are off by default in each of their categories
    /// (`name__category`, the form of the preferences).
    pub fn default_disabled_pairs(&self) -> BTreeSet<String> {
        let mut pairs = BTreeSet::new();
        for name in &self.disabled {
            if let Some(engine) = self.engines.get(name) {
                for category in engine.categories() {
                    pairs.insert(format!("{name}__{category}"));
                }
            }
        }
        pairs
    }

    /// The engines of the settings whose module is not implemented yet.
    pub fn not_implemented(&self) -> &[String] {
        &self.not_implemented
    }

    /// The categories shown as tabs: `categories_as_tabs` (upstream) that
    /// have an engine, else every category.
    pub fn tabs(&self) -> Vec<String> {
        if self.tabs.is_empty() {
            return self.categories();
        }
        let tabs = self.tabs.iter();
        tabs.filter(|tab| self.categories.contains_key(*tab))
            .cloned()
            .collect()
    }

    /// Register an engine that is not built from the settings (the tests use
    /// mock engines).
    pub fn register(&mut self, engine: Arc<dyn Engine>) {
        let name = engine.name().to_string();
        for category in engine.categories() {
            self.categories
                .entry(category.clone())
                .or_default()
                .push(name.clone());
        }
        self.category_list = self.categories.keys().cloned().collect();
        self.category_list.sort();
        self.weights.insert(name.clone(), engine.weight());
        self.capabilities.insert(name.clone(), Capabilities::ALL);
        self.engines.insert(name, engine);
    }

    /// What an engine supports (an unknown engine: everything).
    pub fn capabilities(&self, name: &str) -> Capabilities {
        self.capabilities
            .get(name)
            .copied()
            .unwrap_or(Capabilities::ALL)
    }

    /// The languages and regions of an engine.
    pub fn traits(&self, name: &str) -> Option<&EngineTraits> {
        self.traits.get(name)
    }

    /// Get an engine by instance name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Engine>> {
        self.engines.get(name).cloned()
    }

    /// All engine names.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.engines.keys().cloned().collect();
        names.sort();
        names
    }

    /// All engines of a category.
    pub fn engines_of_category(&self, category: &str) -> Vec<String> {
        self.categories.get(category).cloned().unwrap_or_default()
    }

    /// All known categories.
    pub fn categories(&self) -> Vec<String> {
        let mut categories: Vec<String> = self.categories.keys().cloned().collect();
        categories.sort();
        categories
    }

    /// The weight of an engine.
    pub fn weight(&self, name: &str) -> f64 {
        self.weights.get(name).copied().unwrap_or(1.0)
    }

    /// The trust score of an engine (how much we trust its results).
    pub fn trust(&self, name: &str) -> f64 {
        self.trusts.get(name).copied().unwrap_or(1.0)
    }

    /// Number of registered engines.
    pub fn len(&self) -> usize {
        self.engines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.engines.is_empty()
    }
}

impl BangContext for EngineRegistry {
    fn resolve_shortcut(&self, shortcut: &str) -> Option<String> {
        self.shortcuts.get(shortcut).cloned()
    }

    fn has_engine(&self, name: &str) -> bool {
        self.engines.contains_key(name)
    }

    fn categories(&self) -> &[String] {
        &self.category_list
    }

    fn category_engines(&self, category: &str) -> Vec<EngineRef> {
        self.categories
            .get(category)
            .map(|names| {
                names
                    .iter()
                    .map(|name| EngineRef::new(name.clone(), category))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn is_external_bang(&self, bang: &str) -> bool {
        crate::bangs::is_external_bang(bang)
    }

    fn external_bang_autocomplete(&self, bang: &str) -> Vec<String> {
        crate::bangs::get_bang_definition_and_autocomplete(&crate::bangs::EXTERNAL_BANGS, bang).1
    }

    fn engine_names(&self) -> Vec<String> {
        self.names()
    }

    fn shortcuts(&self) -> Vec<String> {
        let mut shortcuts: Vec<String> = self.shortcuts.keys().cloned().collect();
        shortcuts.sort();
        shortcuts
    }
}

/// The built-in engine that implements an engine of the settings: the
/// upstream module name with the module parameters that pick the kind
/// (`ddg_category`, `wc_search_type`, ...); the older miyami names are
/// aliases.  `None`: no built-in engine implements it (the families may).
fn builtin_kind(settings: &EngineSettings) -> Option<&'static str> {
    let param = |key: &str| crate::json_engine::setting(settings, key).unwrap_or_default();
    let kind = match settings.engine_type() {
        "duckduckgo_extra" => match param("ddg_category").as_str() {
            "images" => "duckduckgo images",
            "videos" => "duckduckgo videos",
            "news" => "duckduckgo news",
            _ => return None,
        },
        "duckduckgo_definitions" => "duckduckgo instant answer",
        "bing_images" => "bing images",
        "bing_news" => "bing news",
        "google_images" => "google images",
        "google_news" => "google news",
        "google_scholar" => "google scholar",
        "youtube_noapi" => "youtube",
        "docker_hub" => "docker hub",
        "stackexchange" => "stackoverflow",
        "semantic_scholar" => "semantic scholar",
        "openstreetmap" => "maps",
        "wikicommons" => "commons",
        "crates" => "crates.io",
        "hex" => "hex.pm",
        "openlibrary" => "books",
        "rightdao" => "right_dao",
        // Brave shares a module across the web and media categories.
        "brave" => match param("brave_category").as_str() {
            "" | "search" => "brave",
            "images" => "brave images",
            "videos" => "brave videos",
            "news" => "brave news",
            _ => return None,
        },
        "startpage" if !matches!(param("startpage_categ").as_str(), "" | "web") => return None,
        "mojeek" if !matches!(param("search_type").as_str(), "" | "web") => return None,
        other => BUILTIN_KINDS.iter().find(|kind| **kind == other)?,
    };
    Some(kind)
}

/// Every engine implementation the factory builds: the built-in kinds and
/// the upstream modules of the families (`tests/coverage.rs` checks that
/// each one has a fixture test).
pub fn implementations() -> Vec<&'static str> {
    let mut all = BUILTIN_KINDS.to_vec();
    all.extend(crate::fam_av::modules());
    all.extend(crate::fam_images::modules());
    all.extend(crate::fam_social::modules());
    all.extend(crate::fam_misc::modules());
    all
}

/// The engine types of the built-in engines (miyami's names; the upstream
/// module names are mapped by [`builtin_kind`]).
const BUILTIN_KINDS: &[&str] = &[
    "json_engine",
    "xpath",
    "duckduckgo",
    "duckduckgo instant answer",
    "google",
    "bing",
    "brave",
    "brave images",
    "brave videos",
    "brave news",
    "startpage",
    "mojeek",
    "wikipedia",
    "wikidata",
    "wiby",
    "searxng instances",
    "open food facts",
    "archive.org",
    "commons",
    "openverse",
    "crates.io",
    "docker hub",
    "pubmed",
    "europepmc",
    "packagist",
    "rubygems",
    "nuget",
    "hex.pm",
    "maven",
    "maps",
    "books",
    "openalex",
    "musicbrainz",
    "mwmbl",
    "right_dao",
    "marginalia",
    "seznam",
    "ecosia",
    "yahoo",
    "presearch",
    "qwant",
    "demo_offline",
    "demo_results",
    "duckduckgo images",
    "google images",
    "bing images",
    "google news",
    "duckduckgo news",
    "bing news",
    "duckduckgo videos",
    "youtube",
    "arxiv",
    "crossref",
    "semantic scholar",
    "google scholar",
    "github",
    "stackoverflow",
    "reddit",
    "hackernews",
    "currency_convert",
    "lingva",
    "dictzone",
    "translated",
    "libretranslate",
    "mozhi",
    "deepl",
    "wordnik",
];

/// The categories of a built-in engine when the settings name none: the
/// `categories` of the upstream module (`["general"]` when it has none).
fn builtin_categories(kind: &str) -> &'static [&'static str] {
    const PUBLICATIONS: &[&str] = &["science", "scientific publications"];
    const PACKAGES: &[&str] = &["it", "packages"];
    const TRANSLATE: &[&str] = &["general", "translate"];
    match kind {
        "duckduckgo" | "google" | "bing" | "startpage" | "mojeek" | "seznam" | "yahoo" => {
            &["general", "web"]
        }
        "brave" | "qwant" => &["general", "web"],
        "marginalia" => &["general", "blogs"],
        "open food facts" => &["shopping"],
        "commons" | "openverse" => &["images"],
        "duckduckgo images" | "google images" | "bing images" | "brave images" => {
            &["images", "web"]
        }
        "brave videos" => &["videos", "web"],
        "duckduckgo news" | "google news" | "bing news" | "brave news" => &["news"],
        "duckduckgo videos" => &["videos"],
        "youtube" => &["videos", "music"],
        "crates.io" => &["it", "packages", "cargo"],
        "docker hub" | "packagist" | "rubygems" | "nuget" | "hex.pm" | "maven" => PACKAGES,
        "pubmed" | "europepmc" | "openalex" | "arxiv" | "crossref" | "semantic scholar"
        | "google scholar" => PUBLICATIONS,
        "maps" => &["map"],
        "books" => &["general", "books"],
        "musicbrainz" => &["music"],
        "github" => &["it", "repos"],
        "stackoverflow" => &["it", "q&a"],
        "reddit" => &["social media"],
        "hackernews" => &["it"],
        "currency_convert" => &["currency", "general"],
        "lingva" | "dictzone" | "translated" | "libretranslate" | "mozhi" | "deepl" => TRANSLATE,
        "wordnik" => &["dictionaries", "define"],
        _ => &["general"],
    }
}

/// What the hand-written engines support: what their code does with the
/// page number, the time range and the safe search level (`max_page` as
/// upstream).  The generic engines start with upstream's defaults; the
/// settings override both.
fn builtin_capabilities(kind: &str) -> Capabilities {
    let (paging, time_range_support, safesearch, max_page) = match kind {
        "duckduckgo" => (true, true, false, 0),
        "yahoo" => (true, true, true, 0),
        "brave" => (true, true, true, 10),
        // upstream: no paging and no time range outside the web search
        "brave images" | "brave videos" | "brave news" => (false, false, true, 0),
        "mojeek" => (true, true, false, 10),
        "qwant" => (true, false, true, 5),
        "google scholar" => (true, false, false, 50),
        "bing" | "mwmbl" | "presearch" | "bing images" | "duckduckgo images"
        | "duckduckgo news" | "duckduckgo videos" | "arxiv" | "crossref" | "semantic scholar"
        | "github" | "stackoverflow" | "hackernews" | "commons" | "wiby" | "packagist"
        | "rubygems" => (true, false, false, 0),
        "ecosia" | "google news" => (false, true, false, 0),
        _ => (false, false, false, 0),
    };
    Capabilities {
        paging,
        max_page,
        safesearch,
        time_range_support,
        // upstream duckduckgo_extra; `google_request` pops the header
        send_accept_language_header: !matches!(
            kind,
            "duckduckgo images"
                | "duckduckgo news"
                | "duckduckgo videos"
                | "google"
                | "google images"
                | "google news"
        ),
    }
}

/// Build a built-in engine (a kind of [`BUILTIN_KINDS`]) from its settings.
fn build_engine(kind: &str, settings: &EngineSettings) -> Result<Arc<dyn Engine>, String> {
    let engine: Arc<dyn Engine> = match kind {
        "json_engine" => Arc::new(JsonEngine::new(settings.clone())?),
        "xpath" => Arc::new(XPathEngine::new(settings.clone())?),
        "duckduckgo" => Arc::new(DuckDuckGoWeb::new(settings.clone())),
        "duckduckgo instant answer" => Arc::new(InstantAnswer::new(settings.clone())),
        "google" => Arc::new(GoogleWeb::new(settings.clone())),
        "bing" => Arc::new(BingWeb::new(settings.clone())),
        "brave" => Arc::new(BraveWeb::new(settings.clone())),
        "brave images" => Arc::new(BraveMedia::new(settings.clone(), BraveCategory::Images)),
        "brave videos" => Arc::new(BraveMedia::new(settings.clone(), BraveCategory::Videos)),
        "brave news" => Arc::new(BraveMedia::new(settings.clone(), BraveCategory::News)),
        "startpage" => Arc::new(StartpageWeb::new(settings.clone())),
        "mojeek" => Arc::new(MojeekWeb::new(settings.clone())),
        "wikipedia" => Arc::new(Wikipedia::new(settings.clone())),
        "wikidata" => Arc::new(Wikidata::new(settings.clone())),
        "wiby" => Arc::new(Wiby::new(settings.clone())),
        "searxng instances" => Arc::new(SearxngInstances::new(settings.clone())),
        "open food facts" => Arc::new(Products::new(settings.clone())),
        "archive.org" => Arc::new(Archive::new(settings.clone())),
        "commons" => Arc::new(Commons::new(settings.clone())?),
        "openverse" => Arc::new(Openverse::new(settings.clone())),
        "crates.io" => Arc::new(Crates::new(settings.clone())),
        "docker hub" => Arc::new(DockerHub::new(settings.clone())),
        "pubmed" => Arc::new(PubMed::new(settings.clone())),
        "europepmc" => Arc::new(EuropePmc::new(settings.clone())),
        "packagist" => Arc::new(Registry::new(settings.clone(), RegistryKind::Packagist)),
        "rubygems" => Arc::new(Registry::new(settings.clone(), RegistryKind::RubyGems)),
        "nuget" => Arc::new(Registry::new(settings.clone(), RegistryKind::NuGet)),
        "hex.pm" => Arc::new(Registry::new(settings.clone(), RegistryKind::Hex)),
        "maven" => Arc::new(Registry::new(settings.clone(), RegistryKind::Maven)),
        "maps" => Arc::new(Maps::new(settings.clone())),
        "books" => Arc::new(Books::new(settings.clone())),
        "openalex" => Arc::new(Papers::new(settings.clone())),
        "musicbrainz" => Arc::new(Music::new(settings.clone())),
        "mwmbl" => Arc::new(Mwmbl::new(settings.clone())),
        "right_dao" => Arc::new(RightDao::new(settings.clone())),
        "marginalia" => Arc::new(Marginalia::new(settings.clone())),
        "seznam" => Arc::new(Seznam::new(settings.clone())),
        "ecosia" => Arc::new(Ecosia::new(settings.clone())),
        "yahoo" => Arc::new(Yahoo::new(settings.clone())),
        "presearch" => Arc::new(Presearch::new(settings.clone())),
        "qwant" => Arc::new(Qwant::new(settings.clone())?),
        "demo_offline" => Arc::new(DemoOffline::new(settings.clone())),
        "demo_results" => Arc::new(DemoResults::new(settings.clone())),

        "duckduckgo images" => Arc::new(DuckDuckGoImages::new(settings.clone())),
        "google images" => Arc::new(GoogleImages::new(settings.clone())),
        "bing images" => Arc::new(BingImages::new(settings.clone())),
        "google news" => Arc::new(GoogleNews::new(settings.clone())),
        "duckduckgo news" => Arc::new(DuckDuckGoNews::new(settings.clone())),
        "bing news" => Arc::new(BingNews::new(settings.clone())),
        "duckduckgo videos" => Arc::new(DuckDuckGoVideos::new(settings.clone())),
        "youtube" => Arc::new(YouTube::new(settings.clone())),

        "arxiv" => Arc::new(Arxiv::new(settings.clone())),
        "crossref" => Arc::new(Crossref::new(settings.clone())),
        "semantic scholar" => Arc::new(SemanticScholar::new(settings.clone())),
        "google scholar" => Arc::new(GoogleScholar::new(settings.clone())),

        "github" => Arc::new(GitHub::new(settings.clone())),
        "stackoverflow" => Arc::new(StackOverflow::new(settings.clone())),
        "reddit" => Arc::new(Reddit::new(settings.clone())),
        "hackernews" => Arc::new(HackerNews::new(settings.clone())),

        "currency_convert" => Arc::new(Currency::new(settings.clone())),
        "lingva" => Arc::new(Dictionary::new(settings.clone(), Translator::Lingva)),
        "dictzone" => Arc::new(Dictionary::new(settings.clone(), Translator::Dictzone)),
        "translated" => Arc::new(Dictionary::new(settings.clone(), Translator::MyMemory)),
        "libretranslate" => Arc::new(Dictionary::new(
            settings.clone(),
            Translator::LibreTranslate,
        )),
        "mozhi" => Arc::new(Dictionary::new(settings.clone(), Translator::Mozhi)),
        "deepl" => Arc::new(Dictionary::new(settings.clone(), Translator::DeepL)),
        "wordnik" => Arc::new(Wordnik::new(settings.clone())),

        other => return Err(format!("unknown engine type '{other}'")),
    };
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_gets_no_accept_language_header() {
        // upstream `google_request` pops the header
        for kind in ["google", "google images", "google news"] {
            assert!(!builtin_capabilities(kind).send_accept_language_header);
        }
        assert!(builtin_capabilities("google scholar").send_accept_language_header);
    }

    #[test]
    fn a_duplicate_shortcut_stays_with_the_first_engine() {
        let settings = Settings::from_yaml(
            "use_default_settings: false
engines:
  - name: first
    engine: demo_offline
    shortcut: dup
    categories: [general]
  - name: second
    engine: demo_offline
    shortcut: DUP
    categories: [general]
",
        )
        .unwrap();
        let registry = EngineRegistry::from_settings(&settings);
        assert_eq!(registry.resolve_shortcut("dup").as_deref(), Some("first"));
        // only the shortcut of the second engine is ignored, not the engine
        assert!(registry.has_engine("second"));
    }

    #[test]
    fn inactive_engines_are_left_out_and_the_capabilities_follow_the_settings() {
        let settings = Settings::from_yaml(
            "use_default_settings: false
engines:
  - name: gone
    engine: demo_offline
    inactive: true
  - name: onion
    engine: demo_offline
    categories: [onions]
  - name: ddg
    engine: duckduckgo
  - name: paged demo
    engine: demo_offline
    paging: true
    max_page: 4
  - name: generic
    engine: json_engine
    search_url: https://example.org/?q={query}
    url_query: u
    title_query: t
    content_query: c
    time_range_support: true
  - name: broken
    engine: xpath
    search_url: https://example.org/
  - name: google moon
    engine: google
    region: xx-MOON
",
        )
        .unwrap();
        let registry = EngineRegistry::from_settings(&settings);
        for name in ["gone", "onion", "broken", "google moon"] {
            assert!(!registry.has_engine(name), "{name} is loaded");
        }
        let ddg = registry.capabilities("ddg");
        assert!(ddg.paging && ddg.time_range_support && !ddg.safesearch);
        assert!(registry.traits("ddg").unwrap().language_support());
        let demo = registry.capabilities("paged demo");
        assert!(demo.paging && demo.max_page == 4);
        let generic = registry.capabilities("generic");
        assert!(!generic.paging && generic.time_range_support);
        assert!(!registry.traits("generic").unwrap().language_support());
    }

    #[test]
    fn disabled_engines_are_loaded_but_off_by_default() {
        let settings = Settings::from_yaml(
            "use_default_settings: false
engines:
  - name: on
    engine: demo_offline
    categories: [general]
  - name: off
    engine: demo_offline
    shortcut: off
    categories: [general, images]
    disabled: true
",
        )
        .unwrap();
        let registry = EngineRegistry::from_settings(&settings);
        assert!(registry.has_engine("off"));
        assert_eq!(registry.resolve_shortcut("off").as_deref(), Some("off"));
        assert!(registry.enabled_by_default("on"));
        assert!(!registry.enabled_by_default("off"));
        let pairs: Vec<String> = registry.default_disabled_pairs().into_iter().collect();
        assert_eq!(pairs, ["off__general", "off__images"]);
    }

    #[test]
    fn upstream_module_names_dispatch_to_the_builtin_engines() {
        let settings = Settings::from_yaml(
            "use_default_settings: false
categories_as_tabs: {general: , images: , it: }
engines:
  - name: ddg images
    engine: duckduckgo_extra
    ddg_category: images
  - name: ddg weather
    engine: duckduckgo_extra
    ddg_category: weather
  - name: askubuntu
    engine: stackexchange
    api_site: askubuntu
    categories: [it, q&a]
  - name: commons videos
    engine: wikicommons
    wc_search_type: video
    categories: videos
  - name: brave images
    engine: brave
    brave_category: images
  - name: brave
    engine: brave
    brave_category: search
  - name: old alias
    engine: duckduckgo images
  - name: unknown
    engine: no_such_module
",
        )
        .unwrap();
        let registry = EngineRegistry::from_settings(&settings);
        for name in [
            "ddg images",
            "askubuntu",
            "commons videos",
            "brave",
            "brave images",
            "old alias",
        ] {
            assert!(registry.has_engine(name), "{name} is not loaded");
        }
        // the module's categories when the settings name none
        let ddg = registry.get("ddg images").unwrap();
        assert_eq!(ddg.categories(), ["images", "web"]);
        assert_eq!(
            registry.get("brave").unwrap().categories(),
            ["general", "web"]
        );
        // `other` for an engine without a tab category (upstream)
        let videos = registry.get("commons videos").unwrap();
        assert_eq!(videos.categories(), ["videos", "other"]);
        assert!(registry.capabilities("commons videos").paging);
        assert!(
            !registry
                .capabilities("ddg images")
                .send_accept_language_header
        );
        assert_eq!(registry.not_implemented(), ["ddg weather", "unknown"]);
        assert_eq!(registry.tabs(), ["general", "images", "it"]);
    }

    #[test]
    fn every_builtin_kind_builds() {
        for kind in BUILTIN_KINDS {
            let settings: EngineSettings =
                serde_yaml::from_str(&format!("name: x\nengine: {kind}")).unwrap();
            assert_eq!(builtin_kind(&settings), Some(*kind));
            let built = build_engine(kind, &settings);
            // the generic engines need their settings
            if !matches!(*kind, "json_engine" | "xpath") {
                assert!(built.is_ok(), "{kind}");
            }
        }
    }

    #[test]
    fn the_upstream_defaults_load_every_implemented_engine() {
        let settings = Settings::from_yaml("use_default_settings: true").unwrap();
        let registry = EngineRegistry::from_settings(&settings);
        // every engine is loaded or its module is not implemented yet
        for engine in &settings.engines {
            assert!(
                registry.has_engine(&engine.name)
                    || registry.not_implemented().contains(&engine.name),
                "{} ({}) is not loaded",
                engine.name,
                engine.engine
            );
            assert!(engine.builtin, "{}", engine.name);
        }
        for name in [
            "duckduckgo",
            "ddg definitions",
            "duckduckgo images",
            "bing images",
            "bing news",
            "google news",
            "google scholar",
            "youtube",
            "docker hub",
            "stackoverflow",
            "askubuntu",
            "superuser",
            "semantic scholar",
            "openstreetmap",
            "wikicommons.images",
            "wikicommons.videos",
            "wikicommons.audio",
            "wikicommons.files",
            "crates.io",
            "hex",
            "nuget",
            "openalex",
            "openverse",
            "openlibrary",
            "europepmc",
            "wiby",
            "mdn",
            "presearch",
            "qwant",
            "qwant news",
            "qwant images",
            "qwant videos",
        ] {
            assert!(registry.has_engine(name), "{name} is not loaded");
        }
        assert!(!registry.enabled_by_default("bing"));
        assert!(registry.enabled_by_default("duckduckgo"));
        assert_eq!(registry.get("openstreetmap").unwrap().categories(), ["map"]);
        assert!(registry.tabs().contains(&"map".to_string()));
    }

    #[test]
    fn the_shipped_settings_have_unique_shortcuts() {
        for yaml in [
            "use_default_settings: true",
            include_str!("../../../deploy/settings.yml"),
        ] {
            let settings = Settings::from_yaml(yaml).unwrap();
            let mut seen = HashMap::new();
            for engine in &settings.engines {
                if let Some(shortcut) = &engine.shortcut {
                    if let Some(other) = seen.insert(shortcut.to_lowercase(), &engine.name) {
                        panic!("'{shortcut}' is used by '{other}' and '{}'", engine.name);
                    }
                }
            }
        }
    }
}
