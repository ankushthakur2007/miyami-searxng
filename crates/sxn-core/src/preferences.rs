//! User preferences (upstream `searx/preferences.py`).
//!
//! Like upstream every preference is a cookie of its own, and all of them
//! travel between instances as one `preferences` value (the url encoded
//! preferences, zlib compressed, in urlsafe base64): a value copied from a
//! SearXNG instance works here and the other way round.  The JSON cookie of
//! earlier miyami versions ([`PREFERENCES_COOKIE`]) is still read, the next
//! save replaces it.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};

use base64::Engine as _;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::model::{SafeSearch, TimeRange};
use crate::settings::Settings;

/// The JSON cookie of earlier miyami versions (read, replaced on save).
pub const PREFERENCES_COOKIE: &str = "searxng-preferences";

/// How long the cookies live (upstream `COOKIE_MAX_AGE`: five years).
pub const COOKIE_MAX_AGE: u64 = 60 * 60 * 24 * 365 * 5;

/// The colour schemes (upstream `simple_style`).
pub const SIMPLE_STYLES: &[&str] = &["auto", "light", "dark", "black"];

/// How the URL of a result is shown (upstream `url_formatting`).
pub const URL_FORMATTING: &[&str] = &["pretty", "full", "host"];

/// The most a `preferences` value decompresses to (upstream: 16 KiB).
const MAX_DECODED_SIZE: u64 = 16 * 1024;

/// The key/value preferences in upstream's order (`key_value_settings`),
/// then miyami's own ones; keyboard hotkeys are not offered.
pub const KEYS: &[&str] = &[
    "categories",
    "language",
    "locale",
    "autocomplete",
    "favicon_resolver",
    "image_proxy",
    "method",
    "safesearch",
    "theme",
    "results_on_new_tab",
    "doi_resolver",
    "simple_style",
    "center_alignment",
    "query_in_title",
    "search_on_category_select",
    "url_formatting",
    "infinite_scroll",
    "time_range",
];

/// The boolean preferences (a form leaves an unchecked box out).
const BOOLEANS: &[&str] = &[
    "image_proxy",
    "results_on_new_tab",
    "center_alignment",
    "query_in_title",
    "search_on_category_select",
    "infinite_scroll",
];

/// The search languages (upstream `sxng_locales`): the tag, the language,
/// the country and the English name.
pub static SXNG_LOCALES: Lazy<Vec<[&'static str; 4]>> = Lazy::new(|| {
    include_str!("../data/sxng_locales.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some([
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            ])
        })
        .collect()
});

/// The languages of the interface (upstream `LOCALE_NAMES`): tag and name.
pub static LOCALE_NAMES: Lazy<Vec<(&'static str, &'static str)>> = Lazy::new(|| {
    include_str!("../data/locale_names.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect()
});

/// What the instance offers: the values a preference may take (upstream
/// builds them in `Preferences.__init__`).
#[derive(Debug, Clone, Default)]
pub struct Choices {
    /// The categories (`none` included).
    pub categories: Vec<String>,
    /// The engines a user can switch off: (name, category).
    pub engines: Vec<(String, String)>,
    /// The engines that are off by default (`disabled: true`), as
    /// `name__category`.
    pub default_disabled: BTreeSet<String>,
    /// The plugins: the id and the default of the instance.
    pub plugins: Vec<(String, bool)>,
    /// The autocomplete backends.
    pub autocomplete: Vec<String>,
    /// The favicon resolvers.
    pub favicon_resolvers: Vec<String>,
    /// The DOI resolvers.
    pub doi_resolvers: Vec<String>,
    /// The search languages (`search.languages`).
    pub languages: Vec<String>,
    /// The preferences the users cannot change (`preferences.lock`).
    pub lock: Vec<String>,
}

impl Choices {
    /// The choices of the settings; the engines, the categories, the
    /// plugins and the backends are filled in by the caller.
    pub fn from_settings(settings: &Settings) -> Self {
        // upstream's default: all, auto and every sxng locale
        let languages = if settings.search.languages.is_empty() {
            ["all", "auto"]
                .into_iter()
                .chain(SXNG_LOCALES.iter().map(|locale| locale[0]))
                .map(str::to_string)
                .collect()
        } else {
            settings.search.languages.clone()
        };
        let mut doi_resolvers: Vec<String> = settings.doi_resolvers.keys().cloned().collect();
        doi_resolvers.sort();
        let mut lock = settings.preferences.lock.clone();
        // upstream: a public instance proxies the images, always
        if settings.server.public_instance {
            lock.push("image_proxy".into());
        }
        Self {
            languages,
            doi_resolvers,
            lock,
            ..Self::default()
        }
    }

    /// Is the preference locked by the settings?
    pub fn is_locked(&self, name: &str) -> bool {
        self.lock.iter().any(|locked| locked == name)
    }
}

/// The user's preferences.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Selected categories.
    pub categories: Vec<String>,
    /// Search language.
    pub language: String,
    /// Safe-search level.
    pub safesearch: u8,
    /// Time range filter.
    pub time_range: Option<String>,
    /// The colour scheme (upstream `simple_style`: auto, light, dark, black).
    pub theme: Option<String>,
    /// Results opened in a new tab.
    pub results_on_new_tab: bool,
    /// Display the search term in the page title.
    pub query_in_title: bool,
    /// Center the results.
    pub center_alignment: bool,
    /// Infinite scroll instead of pagination.
    pub infinite_scroll: bool,
    /// Autocomplete backend.
    pub autocomplete: Option<String>,
    /// Favicon resolver (none: no favicons).
    pub favicon_resolver: Option<String>,
    /// Default HTTP method (`GET` / `POST`).
    pub method: Option<String>,
    /// Image proxy enabled.
    pub image_proxy: bool,
    /// Locale of the interface.
    pub locale: Option<String>,
    /// The engines the user switched off: `name__category` (upstream); a
    /// bare name (older cookies) is off in every category.
    pub disabled_engines: BTreeSet<String>,
    /// Cookies to send to engines.
    pub cookies: BTreeSet<String>,
    /// The plugins the user switched on (by plugin id, upstream
    /// `enabled_plugins`); this wins over `disabled_plugins`.
    pub enabled_plugins: BTreeSet<String>,
    /// The plugins the user switched off (upstream `disabled_plugins`).
    pub disabled_plugins: BTreeSet<String>,
    /// The DOI resolver (a key of `doi_resolvers`); none: the
    /// `default_doi_resolver` of the settings.
    pub doi_resolver: Option<String>,
    /// A click on a category searches at once.
    pub search_on_category_select: bool,
    /// How the URL of a result is shown: pretty, full or host.
    pub url_formatting: String,
    /// The access tokens of private engines.
    pub tokens: BTreeSet<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            categories: vec![crate::model::categories::GENERAL.to_string()],
            language: "auto".into(),
            safesearch: 0,
            time_range: None,
            theme: None,
            results_on_new_tab: false,
            query_in_title: false,
            center_alignment: false,
            infinite_scroll: false,
            autocomplete: None,
            favicon_resolver: None,
            method: None,
            image_proxy: false,
            locale: None,
            disabled_engines: BTreeSet::new(),
            cookies: BTreeSet::new(),
            enabled_plugins: BTreeSet::new(),
            disabled_plugins: BTreeSet::new(),
            doi_resolver: None,
            search_on_category_select: true,
            url_formatting: "pretty".into(),
            tokens: BTreeSet::new(),
        }
    }
}

impl Preferences {
    /// The preferences of a user without a cookie: the defaults of the
    /// instance (`search.*`, `server.method`, `ui.*`).
    pub fn from_settings(settings: &Settings) -> Self {
        let non_empty = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
        // upstream: `ui.default_theme` is the theme ("simple"), its colour
        // scheme is `ui.theme_args.simple_style`
        let theme = settings
            .ui
            .theme_args
            .get("simple_style")
            .and_then(|value| value.as_str())
            .or(settings.ui.default_theme.as_deref())
            .filter(|value| SIMPLE_STYLES.contains(value))
            .map(str::to_string);
        let language = match settings.search.default_lang.trim() {
            "" => "auto".to_string(),
            language => language.to_string(),
        };
        let url_formatting = settings
            .ui
            .url_formatting
            .as_deref()
            .filter(|value| URL_FORMATTING.contains(value))
            .unwrap_or("pretty")
            .to_string();
        Self {
            language,
            safesearch: settings.search.safe_search.min(2),
            theme,
            results_on_new_tab: settings.ui.results_on_new_tab,
            query_in_title: settings.ui.query_in_title,
            center_alignment: settings.ui.center_alignment,
            infinite_scroll: settings.ui.infinite_scroll,
            autocomplete: non_empty(&settings.search.autocomplete),
            favicon_resolver: non_empty(&settings.search.favicon_resolver),
            method: Some(settings.server.method.to_uppercase())
                .filter(|method| method == "GET" || method == "POST"),
            image_proxy: settings.server.image_proxy || settings.server.public_instance,
            locale: non_empty(&settings.ui.default_locale),
            doi_resolver: non_empty(&settings.default_doi_resolver),
            search_on_category_select: settings.ui.search_on_category_select,
            url_formatting,
            ..Self::default()
        }
    }

    /// Parse the JSON cookie of earlier miyami versions; what it does not
    /// hold comes from `defaults`.
    pub fn from_cookie(value: &str, defaults: &Preferences) -> Self {
        let decoded = url_decode(value);
        let Ok(serde_json::Value::Object(cookie)) = serde_json::from_str(&decoded) else {
            return defaults.clone();
        };
        let mut merged = match serde_json::to_value(defaults) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        merged.extend(cookie);
        let mut preferences: Preferences =
            serde_json::from_value(serde_json::Value::Object(merged))
                .unwrap_or_else(|_| defaults.clone());
        // the older versions did not load the engines that are off by default
        preferences
            .disabled_engines
            .extend(defaults.disabled_engines.iter().cloned());
        preferences
    }

    /// The JSON cookie of earlier miyami versions (still read, see
    /// [`Preferences::from_cookie`]).
    pub fn to_cookie(&self) -> String {
        let json = serde_json::to_string(self).unwrap_or_else(|_| "{}".into());
        url_encode(&json)
    }

    /// The safe-search level.
    pub fn safesearch(&self) -> SafeSearch {
        SafeSearch::from_u8(self.safesearch).unwrap_or(SafeSearch::Off)
    }

    /// The time range filter.
    pub fn time_range(&self) -> Option<TimeRange> {
        self.time_range.as_deref().and_then(TimeRange::parse)
    }

    /// The selected categories (never empty).
    pub fn categories(&self) -> Vec<String> {
        if self.categories.is_empty() {
            vec![crate::model::categories::GENERAL.to_string()]
        } else {
            self.categories.clone()
        }
    }

    /// Is the engine switched off in the category?
    pub fn engine_disabled(&self, name: &str, category: &str) -> bool {
        self.disabled_engines.contains(name)
            || self
                .disabled_engines
                .contains(&format!("{name}__{category}"))
    }

    /// Does the plugin run for this user?  What the user switched on wins
    /// over what he switched off, then the default of the instance.
    pub fn plugin_enabled(&self, id: &str, default_on: bool) -> bool {
        self.enabled_plugins.contains(id) || (default_on && !self.disabled_plugins.contains(id))
    }

    /// Apply preferences by name (upstream `parse_dict`: the cookies, the
    /// parameters of a request, an imported value).  A locked preference is
    /// skipped, an invalid value changes nothing; `false`: a value was
    /// invalid.
    pub fn parse_dict(&mut self, pairs: &[(String, String)], choices: &Choices) -> bool {
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        let mut valid = true;
        for (key, value) in pairs {
            match key.as_str() {
                key if KEYS.contains(&key) => {
                    if !choices.is_locked(key) {
                        valid &= self.set(key, value, choices);
                    }
                }
                // upstream `BooleanChoices.parse_cookie`: the switched off
                // ones, then the switched on ones
                "disabled_engines" => {
                    let off = csv(value);
                    let on = csv(get("enabled_engines").unwrap_or_default());
                    self.set_engines(choices, |name, category, current| {
                        let pair = format!("{name}__{category}");
                        on.contains(&pair.as_str()) || (current && !off.contains(&pair.as_str()))
                    });
                }
                "disabled_plugins" => {
                    let off = csv(value);
                    let on = csv(get("enabled_plugins").unwrap_or_default());
                    self.set_plugins(choices, |id, current| {
                        on.contains(&id) || (current && !off.contains(&id))
                    });
                }
                "tokens" => self.tokens = csv(value).into_iter().map(str::to_string).collect(),
                _ => {}
            }
        }
        self.follow_doi_resolver(choices);
        valid
    }

    /// Apply the form of the preferences page (upstream `parse_form`).
    ///
    /// A checkbox the form leaves out is off; an engine or a plugin is
    /// `engine_<name>__<category>` / `plugin_<id>`: the page sends "off"
    /// in a hidden field and "on" with the checked box (the last value
    /// wins), a switch that is not sent stays as it is.
    pub fn parse_form(&mut self, form: &HashMap<String, String>, choices: &Choices) -> bool {
        let mut valid = true;
        for key in BOOLEANS {
            if !form.contains_key(*key) && !choices.is_locked(key) {
                self.set(key, "False", choices);
            }
        }
        for key in KEYS {
            if let Some(value) = form.get(*key) {
                if !choices.is_locked(key) {
                    valid &= self.set(key, value, choices);
                }
            }
        }
        // the categories: miyami's select (`category`) or upstream's boxes
        let categories: Vec<&str> = form
            .get("category")
            .map(String::as_str)
            .into_iter()
            .chain(form.keys().filter_map(|key| key.strip_prefix("category_")))
            .filter(|category| choices.categories.iter().any(|known| known == category))
            .collect();
        if !categories.is_empty() && !choices.is_locked("categories") {
            self.categories = categories.into_iter().map(str::to_string).collect();
        }
        self.set_engines(choices, |name, category, current| {
            match form.get(&engine_field(name, category)).map(String::as_str) {
                Some("off") => false,
                Some(_) => true,
                None => current,
            }
        });
        self.set_plugins(choices, |id, current| {
            match form.get(&format!("plugin_{id}")).map(String::as_str) {
                Some("off") => false,
                Some(_) => true,
                None => current,
            }
        });
        if let Some(tokens) = form.get("tokens") {
            self.tokens = csv(tokens).into_iter().map(str::to_string).collect();
        }
        self.follow_doi_resolver(choices);
        valid
    }

    /// Apply a `preferences` value (upstream `parse_encoded_data`);
    /// `false`: the value is broken or holds an invalid preference.
    pub fn parse_encoded(&mut self, value: &str, choices: &Choices) -> bool {
        match decode_url_params(value) {
            Some(pairs) => self.parse_dict(&pairs, choices),
            None => false,
        }
    }

    /// The `preferences` value of these preferences (upstream
    /// `get_as_url_params`): every unlocked preference, all engines and
    /// plugins that are on and off, the tokens.
    pub fn to_url_params(&self, choices: &Choices) -> String {
        let mut pairs = self.key_values(choices, true);
        let engines = |disabled: bool| {
            let engines = choices.engines.iter();
            engines
                .filter(|(name, category)| self.engine_disabled(name, category) == disabled)
                .map(|(name, category)| format!("{name}__{category}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        pairs.push(("disabled_engines".into(), engines(true)));
        pairs.push(("enabled_engines".into(), engines(false)));
        let plugins = |enabled: bool| {
            let plugins = choices.plugins.iter();
            plugins
                .filter(|(id, default_on)| self.plugin_enabled(id, *default_on) == enabled)
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>()
                .join(",")
        };
        pairs.push(("disabled_plugins".into(), plugins(false)));
        pairs.push(("enabled_plugins".into(), plugins(true)));
        pairs.push(("tokens".into(), self.tokens_value()));
        encode_url_params(&pairs)
    }

    /// The cookies that store these preferences (upstream `save`): one per
    /// unlocked preference, the engines and plugins that differ from the
    /// defaults, the tokens.
    pub fn to_cookies(&self, choices: &Choices) -> Vec<(String, String)> {
        let mut cookies = self.key_values(choices, false);
        // upstream `BooleanChoices.save`: what differs from the default
        let changed = |off: bool| {
            let engines = choices.engines.iter();
            engines
                .filter(|(name, category)| self.engine_disabled(name, category) == off)
                .map(|(name, category)| format!("{name}__{category}"))
                .filter(|pair| choices.default_disabled.contains(pair) != off)
                .collect::<Vec<_>>()
                .join(",")
        };
        cookies.push(("disabled_engines".into(), changed(true)));
        cookies.push(("enabled_engines".into(), changed(false)));
        let join = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join(",");
        cookies.push(("disabled_plugins".into(), join(&self.disabled_plugins)));
        cookies.push(("enabled_plugins".into(), join(&self.enabled_plugins)));
        cookies.push(("tokens".into(), self.tokens_value()));
        cookies
    }

    /// The tokens as one value.
    fn tokens_value(&self) -> String {
        self.tokens.iter().cloned().collect::<Vec<_>>().join(",")
    }

    /// The unlocked key/value preferences; `export` writes the booleans
    /// like upstream's url (`True`), a cookie like upstream's cookie (`1`).
    fn key_values(&self, choices: &Choices, export: bool) -> Vec<(String, String)> {
        KEYS.iter()
            .filter(|key| !choices.is_locked(key))
            .map(|key| (key.to_string(), self.value(key, export)))
            .collect()
    }

    /// The value of a key/value preference.
    fn value(&self, key: &str, export: bool) -> String {
        let flag = |on: bool| {
            match (on, export) {
                (true, true) => "True",
                (false, true) => "False",
                (true, false) => "1",
                (false, false) => "0",
            }
            .to_string()
        };
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        match key {
            "categories" => self.categories.join(","),
            "language" => self.language.clone(),
            "locale" => text(&self.locale),
            "autocomplete" => text(&self.autocomplete),
            "favicon_resolver" => text(&self.favicon_resolver),
            "image_proxy" => flag(self.image_proxy),
            "method" => self.method.clone().unwrap_or_else(|| "GET".into()),
            "safesearch" => self.safesearch.to_string(),
            "theme" => "simple".into(),
            "results_on_new_tab" => flag(self.results_on_new_tab),
            "doi_resolver" => text(&self.doi_resolver),
            "simple_style" => text(&self.theme),
            "center_alignment" => flag(self.center_alignment),
            "query_in_title" => flag(self.query_in_title),
            "search_on_category_select" => flag(self.search_on_category_select),
            "url_formatting" => self.url_formatting.clone(),
            "infinite_scroll" => flag(self.infinite_scroll),
            "time_range" => text(&self.time_range),
            _ => String::new(),
        }
    }

    /// Set a key/value preference like upstream's `Setting.parse`: an
    /// invalid value changes nothing (`false`).
    fn set(&mut self, key: &str, value: &str, choices: &Choices) -> bool {
        let known = |list: &[String]| value.is_empty() || list.iter().any(|item| item == value);
        let option = || (!value.is_empty()).then(|| value.to_string());
        match key {
            "categories" => {
                let list: Vec<&str> = if value.is_empty() {
                    Vec::new()
                } else {
                    value.split(',').collect()
                };
                if !list
                    .iter()
                    .all(|category| choices.categories.iter().any(|known| known == category))
                {
                    return false;
                }
                self.categories = list.into_iter().map(str::to_string).collect();
            }
            "language" => match parse_language(value, &self.language, &choices.languages) {
                Some(language) => self.language = language,
                None => return false,
            },
            "locale" => {
                if !(value.is_empty() || LOCALE_NAMES.iter().any(|(tag, _)| *tag == value)) {
                    return false;
                }
                self.locale = option();
            }
            "autocomplete" if known(&choices.autocomplete) => self.autocomplete = option(),
            "favicon_resolver" if known(&choices.favicon_resolvers) => {
                self.favicon_resolver = option()
            }
            "doi_resolver" if known(&choices.doi_resolvers) => self.doi_resolver = option(),
            "method" if value == "GET" || value == "POST" => self.method = option(),
            "safesearch" => match value.parse::<u8>() {
                Ok(level @ 0..=2) => self.safesearch = level,
                _ => return false,
            },
            // upstream's only theme; the colour scheme is `simple_style`
            "theme" => return value == "simple",
            "simple_style" if value.is_empty() || SIMPLE_STYLES.contains(&value) => {
                self.theme = option()
            }
            "url_formatting" if URL_FORMATTING.contains(&value) => {
                self.url_formatting = value.to_string()
            }
            "time_range" if value.is_empty() || TimeRange::parse(value).is_some() => {
                self.time_range = option()
            }
            key if BOOLEANS.contains(&key) => {
                let Some(on) = parse_bool(value) else {
                    return false;
                };
                match key {
                    "image_proxy" => self.image_proxy = on,
                    "results_on_new_tab" => self.results_on_new_tab = on,
                    "center_alignment" => self.center_alignment = on,
                    "query_in_title" => self.query_in_title = on,
                    "search_on_category_select" => self.search_on_category_select = on,
                    _ => self.infinite_scroll = on,
                }
            }
            _ => return false,
        }
        true
    }

    /// Rebuild the engine switches: `on` gets the engine, the category and
    /// the current state; engines the instance does not have are dropped.
    fn set_engines(&mut self, choices: &Choices, on: impl Fn(&str, &str, bool) -> bool) {
        let mut disabled = BTreeSet::new();
        for (name, category) in &choices.engines {
            if !on(name, category, !self.engine_disabled(name, category)) {
                disabled.insert(format!("{name}__{category}"));
            }
        }
        self.disabled_engines = disabled;
    }

    /// Rebuild the plugin switches: only what differs from the default of
    /// the instance is kept (upstream saves the changed ones).
    fn set_plugins(&mut self, choices: &Choices, on: impl Fn(&str, bool) -> bool) {
        let (mut enabled, mut disabled) = (BTreeSet::new(), BTreeSet::new());
        for (id, default_on) in &choices.plugins {
            match (on(id, self.plugin_enabled(id, *default_on)), default_on) {
                (true, false) => enabled.insert(id.clone()),
                (false, true) => disabled.insert(id.clone()),
                _ => false,
            };
        }
        self.enabled_plugins = enabled;
        self.disabled_plugins = disabled;
    }

    /// upstream: the oa_doi_rewrite plugin runs when a DOI resolver is set.
    fn follow_doi_resolver(&mut self, choices: &Choices) {
        if choices.plugins.iter().any(|(id, _)| id == "oa_doi_rewrite") {
            let on = self.doi_resolver.is_some();
            self.set_plugins(
                choices,
                |id, current| {
                    if id == "oa_doi_rewrite" {
                        on
                    } else {
                        current
                    }
                },
            );
        }
    }
}

/// The form field of an engine in a category (upstream's `engine_id`).
pub fn engine_field(name: &str, category: &str) -> String {
    format!(
        "engine_{}__{}",
        name.replace(' ', "_"),
        category.replace(' ', "_")
    )
}

/// The items of a comma separated value.
fn csv(value: &str) -> Vec<&str> {
    value.split(',').filter(|item| !item.is_empty()).collect()
}

/// upstream `MAP_STR2BOOL`.
fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "1" | "on" | "True" => Some(true),
        "0" | "off" | "False" | "none" => Some(false),
        _ => None,
    }
}

/// upstream `SearchLanguageSetting.parse`: a value that is not offered
/// becomes its language (`de_AT` -> `de-AT` -> `de`), else the current one
/// stays.
fn parse_language(value: &str, current: &str, choices: &[String]) -> Option<String> {
    static VALID_LANGUAGE_CODE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^[a-z]{2,3}(-[a-zA-Z]{2})?$").expect("valid regex"));
    let offered = |tag: &str| tag.is_empty() || choices.iter().any(|choice| choice == tag);
    let mut language = value.to_string();
    if !offered(&language) && language != current {
        language = language.replace('_', "-");
        let lang = language.split('-').next().unwrap_or_default().to_string();
        if offered(&language) {
        } else if offered(&lang) {
            language = lang;
        } else {
            language = current.to_string();
        }
    }
    (language.is_empty() || language == "auto" || VALID_LANGUAGE_CODE.is_match(&language))
        .then_some(language)
}

/// The base64 of the `preferences` value: urlsafe, the padding may be left
/// out.
const URL_SAFE: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    base64::engine::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
);

/// Encode preferences like upstream: `urlencode`, zlib, urlsafe base64.
pub fn encode_url_params(pairs: &[(String, String)]) -> String {
    let query = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", quote_plus(key), quote_plus(value)))
        .collect::<Vec<_>>()
        .join("&");
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // writing into a Vec cannot fail
    let _ = encoder.write_all(query.as_bytes());
    URL_SAFE.encode(encoder.finish().unwrap_or_default())
}

/// Decode a `preferences` value (upstream `parse_encoded_data`): the pairs,
/// the first value of a key wins.
pub fn decode_url_params(value: &str) -> Option<Vec<(String, String)>> {
    let compressed = URL_SAFE.decode(value.trim()).ok()?;
    let mut text = Vec::new();
    flate2::read::ZlibDecoder::new(compressed.as_slice())
        .take(MAX_DECODED_SIZE)
        .read_to_end(&mut text)
        .ok()?;
    if !text.is_ascii() {
        return None;
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (key, value) in url::form_urlencoded::parse(&text) {
        if !pairs.iter().any(|(known, _)| *known == key) {
            pairs.push((key.into_owned(), value.into_owned()));
        }
    }
    Some(pairs)
}

/// Python's `quote_plus` (what upstream's `urlencode` uses).
fn quote_plus(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Percent encode a string (cookie safe).
pub fn url_encode(input: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(input, SET).to_string()
}

/// Percent decode a string.
pub fn url_decode(input: &str) -> String {
    percent_encoding::percent_decode_str(input)
        .decode_utf8_lossy()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let prefs = Preferences {
            language: "de-DE".into(),
            safesearch: 2,
            ..Default::default()
        };
        let cookie = prefs.to_cookie();
        let restored = Preferences::from_cookie(&cookie, &Preferences::default());
        assert_eq!(restored.language, "de-DE");
        assert_eq!(restored.safesearch, 2);
    }

    #[test]
    fn the_defaults_come_from_the_settings() {
        let yaml = r#"
use_default_settings: false
search:
  safe_search: 2
  default_lang: "de"
server:
  method: post
ui:
  default_theme: simple
  theme_args:
    simple_style: dark
  results_on_new_tab: true
  query_in_title: true
  center_alignment: true
  infinite_scroll: true
  default_locale: fr
"#;
        let defaults = Preferences::from_settings(&Settings::from_yaml(yaml).unwrap());
        assert_eq!(defaults.safesearch, 2);
        assert_eq!(defaults.language, "de");
        assert_eq!(defaults.method.as_deref(), Some("POST"));
        assert_eq!(defaults.theme.as_deref(), Some("dark"));
        assert!(defaults.results_on_new_tab && defaults.query_in_title);
        assert!(defaults.center_alignment && defaults.infinite_scroll);
        assert_eq!(defaults.locale.as_deref(), Some("fr"));

        // a cookie that only holds the categories keeps the other defaults
        let cookie = url_encode(r#"{"categories":["images"]}"#);
        let prefs = Preferences::from_cookie(&cookie, &defaults);
        assert_eq!(prefs.categories, vec!["images".to_string()]);
        assert_eq!(prefs.safesearch, 2);
        assert_eq!(prefs.language, "de");

        // what the user saved wins, a broken cookie gives the defaults
        let cookie = url_encode(r#"{"safesearch":0}"#);
        assert_eq!(Preferences::from_cookie(&cookie, &defaults).safesearch, 0);
        assert_eq!(
            Preferences::from_cookie("%7Bbroken", &defaults).safesearch,
            2
        );

        // an empty default language is "auto", an out of range level is capped
        let yaml = "use_default_settings: false\nsearch:\n  safe_search: 7\n  default_lang: \"\"\n";
        let defaults = Preferences::from_settings(&Settings::from_yaml(yaml).unwrap());
        assert_eq!(defaults.language, "auto");
        assert_eq!(defaults.safesearch, 2);
    }

    #[test]
    fn the_language_follows_upstream() {
        let choices = vec![
            "all".to_string(),
            "auto".into(),
            "de".into(),
            "de-AT".into(),
        ];
        let parse = |value| parse_language(value, "auto", &choices);
        assert_eq!(parse("de-AT").as_deref(), Some("de-AT"));
        // an old cookie with an underscore, a region that is not offered
        assert_eq!(parse("de_AT").as_deref(), Some("de-AT"));
        assert_eq!(parse("de-CH").as_deref(), Some("de"));
        // unknown: the current value stays
        assert_eq!(parse("xx-YY").as_deref(), Some("auto"));
        assert_eq!(parse("").as_deref(), Some(""));
        // the current value is kept even if it is no choice, if it is valid
        assert_eq!(parse_language("fr", "fr", &choices).as_deref(), Some("fr"));
        assert_eq!(parse_language("<x>", "<x>", &choices), None);
    }

    #[test]
    fn quote_plus_is_pythons() {
        assert_eq!(quote_plus("a b,c~d*é"), "a+b%2Cc~d%2A%C3%A9");
    }
}
