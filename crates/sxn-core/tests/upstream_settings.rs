//! An upstream `settings.yml` loads unchanged (the fixture is a copy of
//! `searx/settings.yml` of upstream SearXNG), and the upstream forms of the
//! settings mean what they mean upstream.

use std::path::Path;

use sxn_core::settings::{EngineNetwork, Proxies, RetryOnHttpError, Settings, Verify};

fn fixture() -> Settings {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/upstream_settings.yml");
    Settings::from_file(&path).expect("the upstream settings load")
}

#[test]
fn the_upstream_settings_load_unchanged() {
    let settings = fixture();
    // no use_default_settings: the file is the whole configuration
    assert!(!settings.use_default_settings);
    assert_eq!(settings.general.instance_name, "SearXNG");
    assert_eq!(settings.general.privacypolicy_url, None);
    assert_eq!(settings.server.base_url, None);
    assert_eq!(settings.valkey, None);
    assert_eq!(
        settings.search.suspended_time("cf_SearxEngineCaptcha"),
        1_296_000
    );
    assert_eq!(
        settings
            .search
            .suspended_time("recaptcha_SearxEngineCaptcha"),
        604_800
    );
    assert_eq!(settings.categories_as_tabs[0], "general");
    assert!(settings
        .categories_as_tabs
        .contains(&"social media".to_string()));
    assert_eq!(settings.ui.theme_args["simple_style"], "auto");
    assert!(settings.preferences.lock.is_empty());
    assert_eq!(settings.default_doi_resolver.as_deref(), Some("oadoi.org"));
    // every key of the file is known
    assert!(
        settings.unknown_keys.is_empty(),
        "{:?}",
        settings.unknown_keys
    );
    assert!(settings.ignored_keys.contains(&"ui.hotkeys".to_string()));
    // the tabs are upstream's
    assert!(!settings
        .ignored_keys
        .contains(&"categories_as_tabs".to_string()));
    assert!(!settings.ignored_keys.contains(&"valkey".to_string()));

    // the plugins map decides the plugins
    let plugins = &settings.search.plugins;
    assert!(plugins.contains(&"calculator".to_string()));
    assert!(plugins.contains(&"tracker_url_remover".to_string()));
    assert!(!plugins.contains(&"oa_doi_rewrite".to_string()));

    // the engines: inactive ones and onions (no Tor) are not loaded
    assert!(settings.engines.len() > 200, "{}", settings.engines.len());
    assert!(settings.engine("ayo").is_none());
    assert!(settings.engine("ahmia").is_none());
    let abc = settings.engine("abcnyheter").unwrap();
    assert_eq!(abc.categories, ["general"]);
    assert_eq!(
        abc.extra["search_url"].as_str().unwrap(),
        "https://startsiden.abcnyheter.no/sok/?q={query}&page={pageno}"
    );
    assert!(abc.extra.contains_key("about"));
    let annas = settings.engine("annas archive").unwrap();
    assert_eq!(annas.base_url.as_deref(), Some("https://annas-archive.gl"));
    // upstream picks one of the mirrors for each request
    assert_eq!(annas.base_url_mirrors.len(), 4);
    let picked = annas.pick_base_url().unwrap();
    assert!(annas.base_url_mirrors.iter().any(|mirror| mirror == picked));
    let gentoo = settings.engine("gentoo").unwrap();
    assert!(gentoo.base_url_mirrors.is_empty());
    assert_eq!(gentoo.pick_base_url(), gentoo.base_url.as_deref());
    assert_eq!(annas.timeout, Some(5.0));
    let nixos = settings.engine("nixos wiki").unwrap();
    assert_eq!(nixos.categories, ["it", "software wikis"]);
    let images = settings.engine("brave.images").unwrap();
    assert_eq!(images.network, Some(EngineNetwork::Name("brave".into())));
    assert!(settings.engine_network(images).is_ok());
}

#[test]
fn the_shipped_defaults_have_no_unknown_keys() {
    let settings = Settings::from_yaml("use_default_settings: true").unwrap();
    assert!(
        settings.unknown_keys.is_empty(),
        "{:?}",
        settings.unknown_keys
    );
}

#[test]
fn unknown_and_ignored_keys_are_reported() {
    let settings = Settings::from_yaml(
        "server:\n  prot: 80\nsearch:\n  default_locale: de\nvalkey:\n  url: false\nfoo: 1\nengines:\n  - {name: e, engine: demo, enable_http3: true}\n",
    )
    .unwrap();
    assert_eq!(settings.unknown_keys, ["server.prot", "foo"]);
    // valkey.url false is not set
    assert_eq!(
        settings.ignored_keys,
        ["search.default_locale", "engines[].enable_http3"]
    );
}

#[test]
fn the_upstream_forms_of_the_sections() {
    let settings = Settings::from_yaml(
        r#"
server:
  port: "8080"
valkey:
  url: valkey://localhost:6379/0
brand:
  wiki_url: false
  custom:
    links:
      About: https://example.org/about
plugins:
  searx.plugins.calculator.SXNGPlugin:
    active: true
  searx.plugins.hash_plugin.SXNGPlugin:
    active: false
outgoing:
  max_request_timeout: null
  useragent_suffix: false
  verify: /etc/ssl/ca.pem
  source_ips: 192.168.0.1
  retries: 2
"#,
    )
    .unwrap();
    assert_eq!(settings.server.port, 8080);
    assert_eq!(
        settings.valkey.as_deref(),
        Some("valkey://localhost:6379/0")
    );
    assert_eq!(settings.brand.wiki_url, None);
    assert_eq!(
        settings.brand.custom.links["About"],
        "https://example.org/about"
    );
    assert_eq!(settings.search.plugins, ["calculator"]);
    let outgoing = &settings.outgoing;
    assert_eq!(outgoing.max_request_timeout, 0.0);
    assert_eq!(outgoing.useragent_suffix, None);
    assert_eq!(outgoing.verify, Verify::CaFile("/etc/ssl/ca.pem".into()));
    assert_eq!(
        outgoing.source_ips.as_deref(),
        Some(&["192.168.0.1".to_string()][..])
    );

    // miyami's own forms still work
    let settings = Settings::from_yaml(
        "valkey: redis://x\nplugins:\n  - {name: hostnames, enabled: true}\n  - {name: calculator}\n",
    )
    .unwrap();
    assert_eq!(settings.valkey.as_deref(), Some("redis://x"));
    assert_eq!(settings.search.plugins, ["hostnames"]);
}

#[test]
fn the_proxies_are_parsed_like_upstream() {
    let settings = Settings::from_yaml(
        r#"
outgoing:
  proxies:
    all://:
      - http://proxy1:8080
      - http://proxy2:8080
    https: socks5h://tor:9050
engines:
  - name: own
    engine: demo
    proxies: socks5://user:password@proxy3:1080
"#,
    )
    .unwrap();
    let proxies = settings.outgoing.proxies.clone().unwrap();
    assert_eq!(
        proxies,
        Proxies(vec![
            (
                "all://".into(),
                vec!["http://proxy1:8080".into(), "http://proxy2:8080".into()]
            ),
            ("https://".into(), vec!["socks5h://tor:9050".into()]),
        ])
    );
    // a URL alone is all://, and the engine's own proxy wins
    let network = settings.engine_network(&settings.engines[0]).unwrap();
    assert_eq!(
        network.proxies.unwrap().0,
        [(
            "all://".to_string(),
            vec!["socks5://user:password@proxy3:1080".to_string()]
        )]
    );
}

#[test]
fn the_networks_of_the_engines() {
    let settings = Settings::from_yaml(
        r#"
outgoing:
  retries: 1
  enable_http2: false
  using_tor_proxy: false
  extra_proxy_timeout: 10
  networks:
    tor:
      using_tor_proxy: true
      proxies: socks5h://127.0.0.1:9050
engines:
  - {name: plain, engine: demo}
  - {name: own, engine: demo, retries: 3, enable_http: true, verify: false, retry_on_http_error: [403, 429]}
  - {name: map, engine: demo, retries: 4, network: {retries: 5, retry_on_http_error: true}}
  - {name: named, engine: demo, network: tor, timeout: 4}
  - {name: other, engine: demo, network: own}
  - {name: v6, engine: demo, network: ipv6}
  - {name: onion, engine: demo, categories: onions, network: tor}
  - {name: dark, engine: demo, categories: onions}
  - {name: private, engine: demo, tokens: [secret]}
  - {name: old, engine: demo, inactive: true}
"#,
    )
    .unwrap();
    let network = |name: &str| {
        settings
            .engine_network(settings.engine(name).unwrap())
            .unwrap()
    };

    let plain = network("plain");
    assert_eq!(plain.retries, Some(1));
    assert_eq!(plain.enable_http, Some(false));
    assert_eq!(plain.enable_http2, Some(false));
    assert_eq!(plain.retry_on_http_error, None);

    let own = network("own");
    assert_eq!(own.retries, Some(3));
    assert_eq!(own.enable_http, Some(true));
    assert_eq!(own.verify, Some(Verify::Enabled(false)));
    assert_eq!(
        own.retry_on_http_error,
        Some(RetryOnHttpError::Statuses(vec![403, 429]))
    );
    assert!(own.retry_on_http_error.unwrap().retries(429));

    // a network map wins over the keys of the engine
    let map = network("map");
    assert_eq!(map.retries, Some(5));
    assert!(map.retry_on_http_error.unwrap().retries(500));

    // a name: outgoing.networks, another engine, ipv4 / ipv6
    assert_eq!(network("named").using_tor_proxy, Some(true));
    assert_eq!(network("other"), network("own"));
    assert_eq!(network("v6").local_addresses, Some(vec!["::".to_string()]));

    // Tor engines wait longer, onion engines need Tor, private and inactive
    // engines are not loaded
    assert_eq!(settings.engine("named").unwrap().timeout, Some(14.0));
    assert!(settings.engine("onion").is_some());
    for name in ["dark", "private", "old"] {
        assert!(settings.engine(name).is_none(), "{name}");
    }

    // an unknown network is an error (the engine would bypass its proxy)
    let error = Settings::from_yaml("engines:\n  - {name: e, engine: demo, network: nowhere}\n")
        .unwrap_err();
    assert!(error.to_string().contains("unknown network"), "{error}");
}

#[test]
fn the_useragent_suffix() {
    let settings =
        Settings::from_yaml("general:\n  contact_url: mailto:admin@example.org\n").unwrap();
    assert!(settings.searxng_useragent().ends_with(" admin@example.org"));
    let settings = Settings::from_yaml(
        "general:\n  contact_url: mailto:admin@example.org\noutgoing:\n  useragent_suffix: ops@example.org\n",
    )
    .unwrap();
    assert!(settings.searxng_useragent().ends_with(" ops@example.org"));
    let settings = Settings::from_yaml("general:\n  contact_url: false\n").unwrap();
    assert!(settings.searxng_useragent().starts_with("searxng-rs/"));
    assert!(!settings.searxng_useragent().ends_with(' '));
}

#[test]
fn the_settings_file_is_located_like_upstream() {
    let folder = std::env::temp_dir().join(format!("sxn-locate-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // a folder without settings.yml: the defaults
    assert_eq!(Settings::locate(Some(&folder)).unwrap(), None);
    let file = folder.join("settings.yml");
    std::fs::write(&file, "use_default_settings: true\n").unwrap();
    assert_eq!(Settings::locate(Some(&folder)).unwrap(), Some(file.clone()));
    assert_eq!(Settings::locate(Some(&file)).unwrap(), Some(file));
    assert!(Settings::locate(Some(&folder.join("missing.yml"))).is_err());
    std::fs::remove_dir_all(&folder).unwrap();
}
