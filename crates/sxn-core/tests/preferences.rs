//! The preferences: every preference survives the cookies and the
//! `preferences` value, the defaults come from the settings, the lock holds
//! and a value of an upstream instance is understood.

use std::collections::{BTreeSet, HashMap};

use sxn_core::preferences::{decode_url_params, encode_url_params, Choices, Preferences};
use sxn_core::settings::Settings;

/// The choices of a small instance.
fn choices() -> Choices {
    let settings = Settings::from_yaml("use_default_settings: false\n").unwrap();
    let mut choices = Choices::from_settings(&settings);
    choices.categories = ["general", "images", "none"].map(String::from).to_vec();
    choices.engines = [
        ("demo", "general"),
        ("other demo", "general"),
        ("other demo", "images"),
    ]
    .map(|(name, category)| (name.to_string(), category.to_string()))
    .to_vec();
    choices.plugins = vec![
        ("calculator".into(), true),
        ("hash_plugin".into(), false),
        ("oa_doi_rewrite".into(), false),
    ];
    choices.autocomplete = vec!["duckduckgo".into(), "google".into()];
    choices.favicon_resolvers = vec!["duckduckgo".into()];
    choices.doi_resolvers = vec!["doi.org".into(), "oadoi.org".into()];
    choices
}

/// Preferences with every value changed from the defaults.
fn changed() -> Preferences {
    Preferences {
        categories: vec!["images".into()],
        language: "de-AT".into(),
        safesearch: 2,
        time_range: Some("week".into()),
        theme: Some("black".into()),
        results_on_new_tab: true,
        query_in_title: true,
        center_alignment: true,
        infinite_scroll: true,
        autocomplete: Some("google".into()),
        favicon_resolver: Some("duckduckgo".into()),
        method: Some("POST".into()),
        image_proxy: true,
        locale: Some("fr".into()),
        disabled_engines: BTreeSet::from(["other demo__images".to_string()]),
        // a DOI resolver switches oa_doi_rewrite on (upstream)
        enabled_plugins: BTreeSet::from(["hash_plugin".to_string(), "oa_doi_rewrite".to_string()]),
        disabled_plugins: BTreeSet::from(["calculator".to_string()]),
        doi_resolver: Some("doi.org".into()),
        search_on_category_select: false,
        url_formatting: "host".into(),
        tokens: BTreeSet::from(["abc".to_string(), "def".to_string()]),
        ..Preferences::default()
    }
}

/// The fields that travel (`cookies` is miyami-internal).
fn fields(preferences: &Preferences) -> serde_json::Value {
    let mut value = serde_json::to_value(preferences).unwrap();
    value.as_object_mut().unwrap().remove("cookies");
    value
}

#[test]
fn every_preference_survives_the_cookies() {
    let choices = choices();
    let saved = changed();
    let cookies = saved.to_cookies(&choices);
    // one cookie per preference, booleans like upstream's cookies
    for name in [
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
        "disabled_engines",
        "enabled_engines",
        "disabled_plugins",
        "enabled_plugins",
        "tokens",
    ] {
        assert!(cookies.iter().any(|(key, _)| key == name), "{name}");
    }
    assert!(cookies.contains(&("image_proxy".into(), "1".into())));
    assert!(cookies.contains(&("search_on_category_select".into(), "0".into())));

    let mut restored = Preferences::default();
    assert!(restored.parse_dict(&cookies, &choices));
    assert_eq!(fields(&restored), fields(&saved));
}

#[test]
fn every_preference_survives_the_url() {
    let choices = choices();
    let saved = changed();
    let value = saved.to_url_params(&choices);
    let pairs = decode_url_params(&value).unwrap();
    // upstream's booleans and the complete lists of engines and plugins
    assert!(pairs.contains(&("center_alignment".into(), "True".into())));
    assert!(pairs.contains(&("theme".into(), "simple".into())));
    assert!(pairs.contains(&("simple_style".into(), "black".into())));
    assert!(pairs.contains(&("disabled_engines".into(), "other demo__images".into())));
    assert!(pairs.contains(&(
        "enabled_engines".into(),
        "demo__general,other demo__general".into()
    )));
    assert!(pairs.contains(&(
        "enabled_plugins".into(),
        "hash_plugin,oa_doi_rewrite".into()
    )));

    let mut restored = Preferences::default();
    assert!(restored.parse_encoded(&value, &choices));
    assert_eq!(fields(&restored), fields(&saved));
}

#[test]
fn a_value_of_an_upstream_instance_is_understood() {
    // computed with upstream's algorithm (python):
    //   urlsafe_b64encode(compress(urlencode(settings_kv).encode())).decode()
    // for the preferences of an upstream instance (with `hotkeys`, an
    // engine this instance does not have and the plugins of upstream)
    const UPSTREAM: &str = "eJxdkTtPBDEMhH8NaRAU16fi0YIEfeTLzmaj9dpH7Bzsv0fHHsejcGGPZj7LzuQo2iosFgga8dXuri5UYIFJSqeCOODm_iGwZmLEsQXqrlmXA8MRi2phhJGONaukBlM-osWh5_lURcNXXjo0_Vjja-sIC3zSIT4_vbwGoxEGanmKu-ATFkSrp-zQYJ3dkkoSvCenfXwkNoRB6y-O1lttJWymZL4y4p4pzyFDHC0R1yILxDf4W0dbU5Xk1RnnyG2DEypvF1mTgZH9rE_qM1aLx7qE3jiN2hZyr1LipOZhqEZ7xpAgpQosDlg0pZ-bdplF3-V60y9KgPz1qU9o1__dv6fn71yIB-6lisVMnDuTa7uEfksT2XRugusMsUj7fLW7GzB-Ahuqxn4=";
    let pairs = decode_url_params(UPSTREAM).unwrap();
    assert_eq!(pairs[0], ("categories".into(), "general,images".into()));
    assert!(pairs.contains(&("hotkeys".into(), "vim".into())));

    let choices = choices();
    let mut preferences = Preferences::default();
    // `hotkeys` and the unknown engine are ignored, everything else is valid
    assert!(preferences.parse_encoded(UPSTREAM, &choices));
    assert_eq!(preferences.categories, ["general", "images"]);
    assert_eq!(preferences.language, "de-DE");
    assert_eq!(preferences.locale.as_deref(), Some("fr"));
    assert_eq!(preferences.autocomplete.as_deref(), Some("google"));
    assert_eq!(preferences.favicon_resolver.as_deref(), Some("duckduckgo"));
    assert!(preferences.image_proxy);
    assert_eq!(preferences.method.as_deref(), Some("POST"));
    assert_eq!(preferences.safesearch, 2);
    assert!(!preferences.results_on_new_tab);
    assert_eq!(preferences.doi_resolver.as_deref(), Some("doi.org"));
    assert_eq!(preferences.theme.as_deref(), Some("black"));
    assert!(preferences.center_alignment);
    assert!(!preferences.query_in_title);
    assert!(!preferences.search_on_category_select);
    assert_eq!(preferences.url_formatting, "host");
    assert!(preferences.engine_disabled("demo", "general"));
    assert!(!preferences.engine_disabled("other demo", "images"));
    assert_eq!(
        preferences.disabled_engines,
        BTreeSet::from(["demo__general".to_string()])
    );
    assert!(!preferences.plugin_enabled("calculator", true));
    assert!(preferences.plugin_enabled("hash_plugin", false));
    assert_eq!(
        preferences.tokens,
        BTreeSet::from(["abc".to_string(), "def".to_string()])
    );

    // a broken value changes nothing
    let mut untouched = Preferences::default();
    assert!(!untouched.parse_encoded("not base64 at all!", &choices));
    assert!(!untouched.parse_encoded("aGVsbG8=", &choices));
    assert_eq!(fields(&untouched), fields(&Preferences::default()));
}

#[test]
fn a_value_computed_like_upstream_is_understood() {
    use base64::Engine as _;
    use std::io::Write as _;
    // upstream `get_as_url_params`, step by step: Python's `urlencode` of
    // the settings (quote_plus, upstream's key order, `hotkeys` included),
    // zlib's `compress`, `urlsafe_b64encode` with the padding
    let urlencoded = "categories=general%2Cimages&language=fr-FR&locale=de&autocomplete=duckduckgo\
&favicon_resolver=&image_proxy=True&method=GET&safesearch=1&theme=simple&results_on_new_tab=False\
&doi_resolver=oadoi.org&simple_style=light&center_alignment=False&query_in_title=True\
&search_on_category_select=True&hotkeys=default&url_formatting=full\
&disabled_engines=other+demo__images&enabled_engines=demo__general%2Cother+demo__general\
&disabled_plugins=&enabled_plugins=calculator&tokens=";
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zlib.write_all(urlencoded.as_bytes()).unwrap();
    let value = base64::engine::general_purpose::URL_SAFE.encode(zlib.finish().unwrap());

    let mut preferences = changed();
    assert!(preferences.parse_encoded(&value, &choices()));
    assert_eq!(preferences.categories, ["general", "images"]);
    assert_eq!(preferences.language, "fr-FR");
    assert_eq!(preferences.locale.as_deref(), Some("de"));
    assert_eq!(preferences.autocomplete.as_deref(), Some("duckduckgo"));
    assert_eq!(preferences.favicon_resolver, None);
    assert!(preferences.image_proxy);
    assert_eq!(preferences.method.as_deref(), Some("GET"));
    assert_eq!(preferences.safesearch, 1);
    assert!(!preferences.results_on_new_tab);
    assert_eq!(preferences.doi_resolver.as_deref(), Some("oadoi.org"));
    assert_eq!(preferences.theme.as_deref(), Some("light"));
    assert!(!preferences.center_alignment);
    assert!(preferences.query_in_title);
    assert!(preferences.search_on_category_select);
    assert_eq!(preferences.url_formatting, "full");
    assert!(preferences.engine_disabled("other demo", "images"));
    assert!(!preferences.engine_disabled("other demo", "general"));
    assert!(preferences.plugin_enabled("calculator", true));
    // a plugin the value does not name keeps its state (upstream)
    assert!(preferences.plugin_enabled("hash_plugin", false));
    assert!(preferences.tokens.is_empty());

    // and miyami's own value of the same preferences is the same text
    let exported = decode_url_params(&preferences.to_url_params(&choices())).unwrap();
    for pair in [
        "categories=general,images",
        "url_formatting=full",
        "image_proxy=True",
    ] {
        let (key, value) = pair.split_once('=').unwrap();
        assert!(exported.contains(&(key.into(), value.into())), "{pair}");
    }
}

#[test]
fn the_encoding_is_upstreams() {
    // upstream's `urlencode` (quote_plus) under the zlib and the base64
    let pairs = vec![
        ("disabled_engines".to_string(), "a b__general,c".to_string()),
        ("tokens".to_string(), String::new()),
    ];
    let value = encode_url_params(&pairs);
    assert!(value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-_=".contains(&byte)));
    assert_eq!(decode_url_params(&value).unwrap(), pairs);
    // without the padding too
    assert_eq!(
        decode_url_params(value.trim_end_matches('=')).unwrap(),
        pairs
    );
}

#[test]
fn invalid_values_are_refused_one_by_one() {
    let choices = choices();
    let mut preferences = Preferences::default();
    let pairs: Vec<(String, String)> = [
        ("safesearch", "7"),
        ("method", "PUT"),
        ("autocomplete", "nonsense"),
        ("simple_style", "pink"),
        ("url_formatting", "short"),
        ("categories", "general,nope"),
        ("image_proxy", "maybe"),
        ("locale", "xx-XX"),
        ("theme", "oscar"),
        // the valid ones still count
        ("query_in_title", "on"),
        ("language", "de_AT"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .to_vec();
    assert!(!preferences.parse_dict(&pairs, &choices));
    let defaults = Preferences::default();
    assert_eq!(preferences.safesearch, defaults.safesearch);
    assert_eq!(preferences.method, defaults.method);
    assert_eq!(preferences.autocomplete, defaults.autocomplete);
    assert_eq!(preferences.theme, defaults.theme);
    assert_eq!(preferences.url_formatting, "pretty");
    assert_eq!(preferences.categories, ["general"]);
    assert!(!preferences.image_proxy);
    assert_eq!(preferences.locale, None);
    assert!(preferences.query_in_title);
    // de_AT is offered as de-AT
    assert_eq!(preferences.language, "de-AT");
}

#[test]
fn the_defaults_come_from_the_settings() {
    let settings = Settings::from_yaml(
        r#"
use_default_settings: false
search:
  autocomplete: google
  favicon_resolver: duckduckgo
server:
  image_proxy: false
  public_instance: true
ui:
  search_on_category_select: false
  url_formatting: full
doi_resolvers:
  doi.org: https://doi.org/
default_doi_resolver: doi.org
"#,
    )
    .unwrap();
    let defaults = Preferences::from_settings(&settings);
    assert_eq!(defaults.autocomplete.as_deref(), Some("google"));
    assert_eq!(defaults.favicon_resolver.as_deref(), Some("duckduckgo"));
    assert_eq!(defaults.doi_resolver.as_deref(), Some("doi.org"));
    assert!(!defaults.search_on_category_select);
    assert_eq!(defaults.url_formatting, "full");
    // upstream: a public instance proxies the images and locks it
    assert!(defaults.image_proxy);
    let choices = Choices::from_settings(&settings);
    assert!(choices.is_locked("image_proxy"));
    assert_eq!(choices.doi_resolvers, ["doi.org"]);
    // every sxng locale is a search language by default
    assert!(choices.languages.iter().any(|tag| tag == "de-CH"));
    assert!(choices.languages.iter().any(|tag| tag == "all"));
}

#[test]
fn a_locked_preference_cannot_be_changed() {
    let mut choices = choices();
    choices.lock = vec!["method".into(), "safesearch".into(), "image_proxy".into()];
    let defaults = Preferences {
        method: Some("GET".into()),
        image_proxy: true,
        ..Preferences::default()
    };

    // not by a cookie, an imported value or the form
    let mut preferences = defaults.clone();
    let pairs = [
        ("method", "POST"),
        ("safesearch", "2"),
        ("image_proxy", "0"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .to_vec();
    assert!(preferences.parse_dict(&pairs, &choices));
    assert!(preferences.parse_encoded(&encode_url_params(&pairs), &choices));
    let form: HashMap<String, String> = pairs.into_iter().collect();
    preferences.parse_form(&form, &choices);
    assert_eq!(preferences.method.as_deref(), Some("GET"));
    assert_eq!(preferences.safesearch, 0);
    assert!(preferences.image_proxy, "a missing box does not unlock it");

    // and it is neither saved nor exported
    let cookies = preferences.to_cookies(&choices);
    assert!(!cookies
        .iter()
        .any(|(key, _)| key == "method" || key == "image_proxy"));
    let exported = decode_url_params(&preferences.to_url_params(&choices)).unwrap();
    assert!(!exported.iter().any(|(key, _)| key == "safesearch"));
}

#[test]
fn the_form_follows_upstream() {
    let choices = choices();
    let mut preferences = Preferences {
        results_on_new_tab: true,
        disabled_engines: BTreeSet::from(["demo__general".to_string()]),
        ..Preferences::default()
    };
    let form: HashMap<String, String> = [
        // a box that is not sent is off
        ("query_in_title", "1"),
        ("category", "images"),
        ("simple_style", "dark"),
        // the hidden "off", then the checked box: on
        ("engine_demo__general", "on"),
        ("engine_other_demo__images", "off"),
        ("plugin_calculator", "off"),
        ("plugin_hash_plugin", "on"),
        ("tokens", "t1,t2"),
        ("doi_resolver", ""),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .into_iter()
    .collect();
    assert!(preferences.parse_form(&form, &choices));
    assert!(!preferences.results_on_new_tab);
    assert!(preferences.query_in_title);
    assert_eq!(preferences.categories, ["images"]);
    assert_eq!(preferences.theme.as_deref(), Some("dark"));
    assert_eq!(
        preferences.disabled_engines,
        BTreeSet::from(["other demo__images".to_string()])
    );
    assert!(!preferences.engine_disabled("other demo", "general"));
    assert!(!preferences.plugin_enabled("calculator", true));
    assert!(preferences.plugin_enabled("hash_plugin", false));
    // no DOI resolver: oa_doi_rewrite is off (upstream)
    assert!(!preferences.plugin_enabled("oa_doi_rewrite", false));
    assert_eq!(preferences.tokens.len(), 2);
}

#[test]
fn an_old_cookie_is_migrated() {
    // the JSON cookie of earlier versions disabled an engine by its name
    let old = Preferences {
        safesearch: 1,
        disabled_engines: BTreeSet::from(["other demo".to_string()]),
        ..Preferences::default()
    };
    let preferences = Preferences::from_cookie(&old.to_cookie(), &Preferences::default());
    assert_eq!(preferences.safesearch, 1);
    assert!(preferences.engine_disabled("other demo", "images"));
    assert!(preferences.engine_disabled("other demo", "general"));
    // saved again it is upstream's pairs
    let cookies = preferences.to_cookies(&choices());
    assert!(cookies.contains(&(
        "disabled_engines".into(),
        "other demo__general,other demo__images".into()
    )));
}

#[test]
fn the_engines_that_are_off_by_default_are_saved_when_switched_on() {
    // upstream `BooleanChoices.save`: only what differs from the defaults
    let mut choices = choices();
    choices.default_disabled = BTreeSet::from(["other demo__images".to_string()]);
    let defaults = Preferences {
        disabled_engines: choices.default_disabled.clone(),
        ..Preferences::default()
    };
    let cookie = |preferences: &Preferences, name: &str| {
        let cookies = preferences.to_cookies(&choices);
        cookies.into_iter().find(|(key, _)| key == name).unwrap().1
    };
    assert_eq!(cookie(&defaults, "disabled_engines"), "");
    assert_eq!(cookie(&defaults, "enabled_engines"), "");

    // switched on and another one off
    let mut preferences = defaults.clone();
    let pairs = [
        ("disabled_engines".to_string(), "demo__general".to_string()),
        (
            "enabled_engines".to_string(),
            "other demo__images".to_string(),
        ),
    ];
    preferences.parse_dict(&pairs, &choices);
    assert!(!preferences.engine_disabled("other demo", "images"));
    assert!(preferences.engine_disabled("demo", "general"));
    assert_eq!(cookie(&preferences, "disabled_engines"), "demo__general");
    assert_eq!(
        cookie(&preferences, "enabled_engines"),
        "other demo__images"
    );

    // a cookie without the engine keeps the default (off)
    let mut preferences = defaults.clone();
    let pairs = [("disabled_engines".to_string(), String::new())];
    preferences.parse_dict(&pairs, &choices);
    assert!(preferences.engine_disabled("other demo", "images"));

    // miyami's older cookie never had it on
    let old = Preferences::default().to_cookie();
    let migrated = Preferences::from_cookie(&old, &defaults);
    assert!(migrated.engine_disabled("other demo", "images"));
}
