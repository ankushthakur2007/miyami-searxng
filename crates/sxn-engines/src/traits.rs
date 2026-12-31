//! Engine traits (upstream `searx/enginelib/traits.py`) and the locale
//! matching of upstream `searx/locales.py`: how a SearXNG locale (`de`,
//! `fr-BE`, `zh-TW`, `all`) becomes the language / region value of an engine.
//!
//! Upstream asks babel (CLDR) for the official languages of a territory; the
//! part of CLDR that this needs is embedded in `data/territory_languages.txt`.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use serde::Deserialize;
use sxn_core::settings::EngineSettings;

/// The languages and regions an engine supports.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EngineTraits {
    /// SearXNG region (`fr-BE`) -> the region value of the engine.
    pub regions: HashMap<String, String>,
    /// SearXNG language (`ca`, `zh_Hant`) -> the language value of the engine.
    pub languages: HashMap<String, String>,
    /// The value SearXNG's `all` maps to.
    pub all_locale: Option<String>,
    /// Engine specific traits (`wiki_netloc`, `ui_lang`, ...).
    pub custom: serde_json::Value,
}

/// Upstream `searx/data/engine_traits.json` (key: engine name).
pub(crate) static ENGINE_TRAITS: Lazy<HashMap<String, EngineTraits>> = Lazy::new(|| {
    serde_json::from_str(include_str!("../data/engine_traits.json"))
        .expect("data/engine_traits.json is valid")
});

impl EngineTraits {
    /// The traits of a configured engine (upstream `EngineTraitsMap.set_traits`):
    /// looked up by the engine name, else by the engine type.  The settings
    /// `language:` / `region:` restrict an engine to one language / region;
    /// a value the engine does not know is an error.
    pub fn of(settings: &EngineSettings) -> Result<Self, String> {
        let mut traits = ENGINE_TRAITS
            .get(&settings.name)
            .or_else(|| ENGINE_TRAITS.get(settings.engine_type()))
            .cloned()
            .unwrap_or_default();
        let setting = |key: &str| {
            settings
                .extra
                .get(key)
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        // an engine without languages supports only the one `language:`
        if let Some(language) = setting("language").filter(|_| !traits.languages.is_empty()) {
            if traits.languages.len() < 2 {
                return Err(format!(
                    "engine {}: language support with one language or less",
                    settings.name
                ));
            }
            let Some(value) = traits.languages.remove(&language) else {
                return Err(format!(
                    "engine {}: language '{language}' not supported",
                    settings.name
                ));
            };
            traits.languages = HashMap::from([(language, value)]);
        }
        if let Some(region) = setting("region") {
            let Some(value) = traits.regions.remove(&region) else {
                return Err(format!(
                    "engine {}: region '{region}' not supported",
                    settings.name
                ));
            };
            traits.regions = HashMap::from([(region, value)]);
        }
        Ok(traits)
    }

    /// Does the engine support languages or regions (upstream `language_support`)?
    pub fn language_support(&self) -> bool {
        !self.languages.is_empty() || !self.regions.is_empty()
    }

    /// The language of the engine that fits the SearXNG locale best.
    pub fn get_language(&self, locale: &str, default: Option<&str>) -> Option<String> {
        match (&self.all_locale, locale) {
            (Some(all), "all") => Some(all.clone()),
            _ => get_engine_locale(locale, &self.languages, default),
        }
    }

    /// The region of the engine that fits the SearXNG locale best.
    pub fn get_region(&self, locale: &str, default: Option<&str>) -> Option<String> {
        match (&self.all_locale, locale) {
            (Some(all), "all") => Some(all.clone()),
            _ => get_engine_locale(locale, &self.regions, default),
        }
    }

    /// A string of the `custom` traits (`custom[key]`).
    pub fn custom_str(&self, key: &str) -> Option<&str> {
        self.custom.get(key).and_then(serde_json::Value::as_str)
    }

    /// A map of the `custom` traits (`custom[key]`, e.g. `wiki_netloc`).
    pub fn custom_map(&self, key: &str) -> HashMap<String, String> {
        self.custom
            .get(key)
            .and_then(serde_json::Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A parsed locale tag (what upstream gets from `babel.Locale.parse`).
#[derive(Debug, Clone, PartialEq)]
struct Locale {
    language: String,
    script: Option<String>,
    territory: Option<String>,
}

impl Locale {
    /// Parse `de`, `de-DE`, `zh-Hant-TW`; an unknown territory or script
    /// falls back to the language alone (like upstream).
    fn parse(tag: &str) -> Option<Self> {
        let mut parts = tag.split(['-', '_']);
        let language = parts.next()?.to_ascii_lowercase();
        if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let (mut script, mut territory) = (None, None);
        for part in parts {
            let alpha = part.bytes().all(|b| b.is_ascii_alphabetic());
            if part.len() == 4 && alpha && script.is_none() && territory.is_none() {
                script = Some(format!(
                    "{}{}",
                    part[..1].to_uppercase(),
                    part[1..].to_lowercase()
                ));
            } else if part.len() == 2 && alpha && territory.is_none() {
                territory = Some(part.to_ascii_uppercase());
            } else {
                return Some(Self {
                    language,
                    script: None,
                    territory: None,
                });
            }
        }
        // babel resolves the script of the languages written in several
        // scripts (zh-TW -> zh_Hant_TW) from CLDR's likely subtags
        if script.is_none() {
            if let Some(territory) = &territory {
                script = likely_script(&language, territory).map(str::to_string);
            }
        }
        Some(Self {
            language,
            script,
            territory,
        })
    }

    /// SearXNG's language tag (`en`, `zh_Hant`).
    fn language_tag(&self) -> String {
        match &self.script {
            Some(script) => format!("{}_{script}", self.language),
            None => self.language.clone(),
        }
    }
}

/// CLDR likely subtags of the languages that the engine traits know in
/// several scripts (`az_Latn`, `bs_Latn`, `sr_Cyrl`, `sr_Latn`, `zh_Hans`,
/// `zh_Hant`).
fn likely_script(language: &str, territory: &str) -> Option<&'static str> {
    Some(match (language, territory) {
        ("az", "IQ" | "IR") => "Arab",
        ("az", "RU") => "Cyrl",
        ("az", _) | ("bs", _) => "Latn",
        ("pa", "PK") => "Arab",
        ("pa", _) => "Guru",
        ("sr", "ME" | "RO" | "TR") => "Latn",
        ("sr", _) => "Cyrl",
        ("uz", "AF") => "Arab",
        ("uz", "CN") => "Cyrl",
        ("uz", _) => "Latn",
        (
            "zh",
            "AU" | "BN" | "GB" | "GF" | "HK" | "ID" | "MO" | "PA" | "PF" | "PH" | "SR" | "TH"
            | "TW" | "US" | "VN",
        ) => "Hant",
        ("zh", _) => "Hans",
        _ => return None,
    })
}

/// A language of a territory (CLDR `territoryInfo`).
struct TerritoryLanguage {
    language: &'static str,
    population_percent: f64,
    /// `official` or `de_facto_official` (the others are `official_regional`).
    official: bool,
}

/// The languages with an official status, per territory (in CLDR order).
static TERRITORIES: Lazy<Vec<(&'static str, Vec<TerritoryLanguage>)>> = Lazy::new(|| {
    include_str!("../data/territory_languages.txt")
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            let mut fields = line.split_whitespace();
            let territory = fields.next().unwrap_or_default();
            let languages = fields
                .filter_map(|field| {
                    let mut parts = field.split(':');
                    let language = parts.next()?;
                    let population_percent = parts.next()?.parse().ok()?;
                    let official = matches!(parts.next()?, "o" | "d");
                    Some(TerritoryLanguage {
                        language,
                        population_percent,
                        official,
                    })
                })
                .collect();
            (territory, languages)
        })
        .collect()
});

/// The official languages of a territory, the most spoken first (babel
/// `get_official_languages(territory, de_facto=True)`).
fn official_languages(territory: &str) -> Vec<&'static str> {
    let mut languages: Vec<&TerritoryLanguage> = TERRITORIES
        .iter()
        .find(|(code, _)| *code == territory)
        .map(|(_, languages)| languages.iter().filter(|l| l.official).collect())
        .unwrap_or_default();
    languages.sort_by(|a, b| {
        b.population_percent
            .total_cmp(&a.population_percent)
            .then_with(|| b.language.cmp(a.language))
    });
    languages.into_iter().map(|l| l.language).collect()
}

/// The engine locale that fits a SearXNG locale best (upstream
/// `locales.get_engine_locale`):
///
/// 1. the locale itself, then its language (`zh-HK` -> `zh_Hant`)
/// 2. a locale with a territory: an official language of the territory
/// 3. the language in a territory where it is official: first `de-DE`
///    (`en-US`), then by the share of the population that speaks it
pub fn get_engine_locale(
    locale: &str,
    engine_locales: &HashMap<String, String>,
    default: Option<&str>,
) -> Option<String> {
    if let Some(found) = engine_locales.get(locale) {
        return Some(found.clone());
    }
    let Some(parsed) = Locale::parse(locale) else {
        return default.map(str::to_string);
    };
    let language = parsed.language_tag();
    if let Some(found) = engine_locales.get(&language) {
        return Some(found.clone());
    }
    if let Some(territory) = &parsed.territory {
        for official in official_languages(territory) {
            if let Some(found) = engine_locales.get(&format!("{official}-{territory}")) {
                return Some(found.clone());
            }
        }
    }
    // the territories where the language has an official status
    let mut territories: Vec<(&str, f64)> = TERRITORIES
        .iter()
        .filter_map(|(territory, languages)| {
            let entry = languages.iter().find(|l| l.language == language)?;
            Some((*territory, entry.population_percent))
        })
        .collect();
    let own = match parsed.language.to_uppercase().as_str() {
        "EN" => "US".to_string(),
        other => other.to_string(),
    };
    if territories.iter().any(|(territory, _)| *territory == own) {
        if let Some(found) = engine_locales.get(&format!("{}-{own}", parsed.language)) {
            return Some(found.clone());
        }
    }
    // a stable sort: equal shares keep the CLDR order (like upstream)
    territories.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (territory, _) in territories {
        if let Some(found) = engine_locales.get(&format!("{}-{territory}", parsed.language)) {
            return Some(found.clone());
        }
    }
    default.map(str::to_string)
}

/// The tag of `tags` that fits a SearXNG locale best (upstream
/// `locales.match_locale`).
pub fn match_locale(locale: &str, tags: &[&str], fallback: Option<&str>) -> Option<String> {
    let Some(parsed) = Locale::parse(locale) else {
        return fallback.map(str::to_string);
    };
    let locale = match &parsed.territory {
        Some(territory) => format!("{}-{territory}", parsed.language),
        None => parsed.language_tag(),
    };
    // upstream `build_engine_locales`
    let mut engine_locales = HashMap::new();
    for tag in tags {
        if matches!(*tag, "all" | "auto" | "dv" | "oc" | "szl" | "pap") {
            continue;
        }
        let Some(parsed) = Locale::parse(tag) else {
            continue;
        };
        match &parsed.territory {
            Some(territory) => {
                engine_locales.insert(format!("{}-{territory}", parsed.language), tag.to_string());
                if parsed.script.is_some() {
                    engine_locales.insert(parsed.language_tag(), tag.to_string());
                }
            }
            None => {
                engine_locales.insert(parsed.language_tag(), tag.to_string());
            }
        }
    }
    get_engine_locale(&locale, &engine_locales, fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traits(name: &str) -> EngineTraits {
        let settings = EngineSettings {
            name: name.into(),
            ..Default::default()
        };
        EngineTraits::of(&settings).unwrap()
    }

    #[test]
    fn locales_are_parsed_like_babel() {
        let zh = Locale::parse("zh-TW").unwrap();
        assert_eq!(zh.language_tag(), "zh_Hant");
        assert_eq!(Locale::parse("zh-CN").unwrap().language_tag(), "zh_Hans");
        assert_eq!(Locale::parse("zh").unwrap().language_tag(), "zh");
        assert_eq!(Locale::parse("sr-ME").unwrap().language_tag(), "sr_Latn");
        assert_eq!(Locale::parse("de-DE").unwrap().language_tag(), "de");
        assert_eq!(Locale::parse("de-1996x").unwrap().territory, None);
        assert_eq!(Locale::parse("x"), None);
        assert_eq!(official_languages("CH"), ["de", "gsw", "fr", "it"]);
    }

    #[test]
    fn the_locale_of_an_engine_is_narrowed_like_upstream() {
        let google = traits("google");
        // a language
        assert_eq!(google.get_language("de", None).as_deref(), Some("lang_de"));
        assert_eq!(
            google.get_language("de-CH", None).as_deref(),
            Some("lang_de")
        );
        // `all` is the all_locale
        assert_eq!(google.get_language("all", None).as_deref(), Some("ZZ"));
        // a language without a region: the region where it is official
        assert_eq!(google.get_region("de", None).as_deref(), Some("DE"));
        assert_eq!(google.get_region("en", None).as_deref(), Some("US"));
        assert_eq!(google.get_region("fr-BE", None).as_deref(), Some("BE"));

        let ddg = traits("duckduckgo");
        assert_eq!(ddg.get_region("de", None).as_deref(), Some("de-de"));
        assert_eq!(ddg.get_region("en", None).as_deref(), Some("us-en"));
        assert_eq!(ddg.get_region("all", None).as_deref(), Some("wt-wt"));

        let wikipedia = traits("wikipedia");
        assert_eq!(wikipedia.get_region("zh-TW", None).as_deref(), Some("zh"));
        assert_eq!(wikipedia.get_language("nb", None).as_deref(), Some("no"));
        assert_eq!(
            wikipedia.get_language("xx", Some("en")).as_deref(),
            Some("en")
        );
        assert!(wikipedia.custom_map("wiki_netloc").contains_key("de"));
    }

    #[test]
    fn a_territory_picks_one_of_its_official_languages() {
        let map = HashMap::from([("fr-CH".to_string(), "fr_CH".to_string())]);
        // en is no official language of CH, but fr is
        assert_eq!(
            get_engine_locale("en-CH", &map, None).as_deref(),
            Some("fr_CH")
        );
        // fr: fr-FR is not there, CH is the next territory where fr is official
        assert_eq!(
            get_engine_locale("fr", &map, None).as_deref(),
            Some("fr_CH")
        );
        assert_eq!(
            get_engine_locale("it-CH", &map, None).as_deref(),
            Some("fr_CH")
        );
        assert_eq!(
            get_engine_locale("it", &map, Some("x")).as_deref(),
            Some("x")
        );
        assert_eq!(
            get_engine_locale("ja", &map, Some("x")).as_deref(),
            Some("x")
        );
    }

    #[test]
    fn the_settings_restrict_the_traits() {
        let mut settings = EngineSettings {
            name: "google italian".into(),
            engine: "google".into(),
            ..Default::default()
        };
        settings.extra.insert("language".into(), "it".into());
        settings.extra.insert("region".into(), "it-IT".into());
        let traits = EngineTraits::of(&settings).unwrap();
        assert_eq!(traits.languages.len(), 1);
        assert_eq!(traits.get_region("de", Some("x")).as_deref(), Some("x"));
        assert_eq!(traits.get_region("it", None).as_deref(), Some("IT"));
        settings.extra.insert("region".into(), "xx-XX".into());
        assert!(EngineTraits::of(&settings).is_err());
        // an engine without traits keeps its single language
        let mut settings = EngineSettings {
            name: "searchch".into(),
            engine: "xpath".into(),
            ..Default::default()
        };
        settings.extra.insert("language".into(), "ch".into());
        assert!(!EngineTraits::of(&settings).unwrap().language_support());
    }

    #[test]
    fn match_locale_picks_a_tag() {
        let tags = ["en", "en-US", "de", "zh-CN", "zh-TW", "all"];
        assert_eq!(match_locale("de-AT", &tags, None).as_deref(), Some("de"));
        assert_eq!(match_locale("zh-HK", &tags, None).as_deref(), Some("zh-TW"));
        assert_eq!(match_locale("en-GB", &tags, None).as_deref(), Some("en"));
        assert_eq!(match_locale("fr", &tags, Some("en")).as_deref(), Some("en"));
        assert_eq!(match_locale("", &tags, Some("en")).as_deref(), Some("en"));
    }
}
