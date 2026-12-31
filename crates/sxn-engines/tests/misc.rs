//! The engines of the family "misc" (`fam_misc`): the requests they build
//! and the results they read from saved answers (`tests/fixtures/<engine>/`).

use std::sync::Arc;

use sxn_core::engine::SearchContext;
use sxn_core::http::HttpClient;
use sxn_core::model::{Package, Paper, ResultKind, SafeSearch, SearchResult, TimeRange, Torrent};
use sxn_core::settings::EngineSettings;
use sxn_engines::fam_misc::{MiscEngine, Request};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The engine of a module, named like upstream (the traits follow the name).
fn engine(name: &str, module: &str) -> MiscEngine {
    engine_with(&format!("name: {name}\nengine: {module}"))
}

fn engine_with(yaml: &str) -> MiscEngine {
    try_engine(yaml).unwrap()
}

/// The engine of settings, or why the settings do not fit the module.
fn try_engine(yaml: &str) -> Result<MiscEngine, String> {
    let settings: EngineSettings = serde_yaml::from_str(yaml).unwrap();
    let module = settings.engine.clone();
    MiscEngine::new(&module, settings).expect("a module of the family")
}

/// Page 2 of `linux kernel` in a language, with a time range.
fn context(language: &str, time_range: Option<TimeRange>) -> SearchContext {
    SearchContext {
        query: "linux kernel".into(),
        pageno: 2,
        safesearch: SafeSearch::Moderate,
        time_range,
        language: language.into(),
        locale: None,
        http: Arc::new(HttpClient::new(&Default::default()).unwrap()),
        deadline: None,
        params: Default::default(),
        settings: Arc::new(EngineSettings::default()),
    }
}

fn request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    engine.request(ctx)
}

fn url(engine: &MiscEngine) -> String {
    request(engine, &context("de-DE", Some(TimeRange::Week))).url
}

fn parse(engine: &MiscEngine, fixture_name: &str) -> Vec<SearchResult> {
    parse_in(engine, "all", fixture_name)
}

fn parse_in(engine: &MiscEngine, language: &str, fixture_name: &str) -> Vec<SearchResult> {
    let ctx = context(language, None);
    engine.parse(&ctx, &fixture(fixture_name)).unwrap()
}

fn torrent(result: &SearchResult) -> &Torrent {
    match &result.kind {
        ResultKind::Torrent(torrent) => torrent,
        other => panic!("not a torrent: {other:?}"),
    }
}

fn package(result: &SearchResult) -> &Package {
    match &result.kind {
        ResultKind::Package(package) => package,
        other => panic!("not a package: {other:?}"),
    }
}

fn metadata(result: &SearchResult, key: &str) -> Option<String> {
    let metadata = result.metadata.as_ref()?;
    let entry = metadata.iter().find(|(name, _)| name == key);
    entry.map(|(_, value)| value.clone())
}

// mediawiki

#[test]
fn mediawiki_gentoo() {
    let yaml = "name: gentoo\nengine: mediawiki\ncategories: [it, software wikis]\n\
                base_url: https://wiki.gentoo.org/\napi_path: api.php\nsearch_type: text";
    let engine = engine_with(yaml);
    assert_eq!(
        url(&engine),
        "https://wiki.gentoo.org/api.php?action=query&list=search&format=json\
         &srsearch=linux+kernel&sroffset=5&srlimit=5&srwhat=text\
         &srprop=sectiontitle%7Csnippet%7Ctimestamp%7Ccategorysnippet&srsort=relevance\
         &srenablerewrites=1"
    );
    let results = parse(&engine, "gentoo/search.json");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(first.title, "Installkernel");
    assert_eq!(first.url, "https://wiki.gentoo.org/wiki/Installkernel");
    assert!(first.content.contains("kernel"), "{}", first.content);
    assert!(!first.content.contains("searchmatch"), "{}", first.content);
    assert_eq!(first.published_date.as_deref(), Some("2026-07-13T22:31:30"));
    assert_eq!(first.category, "it");
    assert_eq!(
        results[1].url,
        "https://wiki.gentoo.org/wiki/Installkernel/en"
    );
}

#[test]
fn mediawiki_wikinews_follows_the_language() {
    let yaml = "name: wikinews\nengine: mediawiki\ncategories: [news, wikimedia]\n\
                base_url: \"https://{language}.wikinews.org/\"\nsearch_type: text\n\
                srsort: create_timestamp_desc\nsrenablerewrites: false";
    let engine = engine_with(yaml);
    let url = url(&engine);
    assert!(
        url.starts_with("https://de.wikinews.org/w/api.php?action=query&list=search"),
        "{url}"
    );
    assert!(url.contains("&srsort=create_timestamp_desc"), "{url}");
    assert!(!url.contains("srenablerewrites"), "{url}");
    // all languages: English
    let all = request(&engine, &context("all", None)).url;
    assert!(
        all.starts_with("https://en.wikinews.org/w/api.php?"),
        "{all}"
    );

    let results = parse_in(&engine, "en", "wikinews/search.json");
    assert_eq!(results.len(), 5);
    // a result of a section links to the section
    let first = &results[0];
    assert_eq!(
        first.title,
        "Wikinews 2020: An 'Original reporting' year in review / \
         18th Gregory Kurtzer discusses plans for Rocky Linux"
    );
    assert_eq!(
        first.url,
        "https://en.wikinews.org/wiki/Wikinews_2020%3A_An_%27Original_reporting%27_year_in_review\
         #18th_Gregory_Kurtzer_discusses_plans_for_Rocky_Linux"
    );
    assert_eq!(
        metadata(&results[1], "categories").as_deref(),
        Some("Linux")
    );
    assert_eq!(first.category, "news");
}

#[test]
fn mediawiki_defaults_and_redirects() {
    // upstream's defaults: Wikipedia, `nearmatch`
    let engine = engine("wikipedia mw", "mediawiki");
    let url = request(&engine, &context("fr-BE", None)).url;
    assert!(
        url.starts_with("https://fr.wikipedia.org/w/api.php?"),
        "{url}"
    );
    assert!(url.contains("&srwhat=nearmatch&"), "{url}");
    let body = r##"{"query":{"search":[
        {"title":"Old","snippet":"#REDIRECT [[New]]"},
        {"title":"New page","snippet":"<b>x</b>","timestamp":"2024-01-02T03:04:05Z"}]}}"##;
    let results = engine.parse(&context("en", None), body).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/New_page");
    let empty = engine.parse(&context("en", None), r#"{"batchcomplete":""}"#);
    assert!(empty.unwrap().is_empty());
}

// torrents

#[test]
fn kickass() {
    let engine = engine_with(
        "name: kickass\nengine: kickass\nbase_url:\n  - https://kickass.example\n  - https://kat.example",
    );
    assert_eq!(
        url(&engine),
        "https://kickass.example/usearch/linux%20kernel/2/"
    );
    let results = parse(&engine, "kickass/search.html");
    assert_eq!(results.len(), 3);
    // sorted by the seeders
    let first = &results[0];
    assert_eq!(first.title, "Ubuntu Server 24.04 LTS");
    assert_eq!(
        first.url,
        "https://kickass.example/ubuntu-server-24-04-t6012345.html"
    );
    assert_eq!(torrent(first).seed, Some(1205));
    assert_eq!(torrent(first).leech, Some(87));
    assert_eq!(torrent(first).filesize, "2.6 GB");
    let second = torrent(&results[1]);
    assert_eq!(second.seed, Some(34));
    assert!(
        second.magnetlink.starts_with("magnet:?xt=urn:btih:2C6B"),
        "{}",
        second.magnetlink
    );
    assert!(results[1]
        .content
        .starts_with("Posted by canonical in Applications"));
    assert_eq!(results[0].category, "files");
}

#[test]
fn piratebay() {
    let engine = engine_with("name: piratebay\nengine: piratebay\nurl: https://thepiratebay.org/");
    assert_eq!(
        url(&engine),
        "https://apibay.org/q.php?q=linux%20kernel&cat=0"
    );
    // the category of the search chooses the type
    let mut ctx = context("all", None);
    ctx.params.insert("category".into(), "videos".into());
    assert!(request(&engine, &ctx).url.ends_with("&cat=200"));
    let music = engine_with("name: tpb music\nengine: piratebay\ncategories: [music]");
    assert!(url(&music).ends_with("&cat=100"));

    let results = parse(&engine, "piratebay/search.json");
    assert_eq!(results.len(), 100);
    let first = &results[0];
    assert_eq!(first.title, "ubuntu-24.04.1-desktop-amd64.iso");
    assert_eq!(
        first.url,
        "https://thepiratebay.org/description.php?id=76519964"
    );
    let fields = torrent(first);
    assert_eq!(
        (fields.seed, fields.leech, fields.files),
        (Some(51), Some(8), Some(1))
    );
    assert_eq!(fields.filesize, "5.78 GB");
    assert!(fields.magnetlink.starts_with("magnet:?xt=urn:btih:"));
    assert!(fields
        .magnetlink
        .contains("&dn=ubuntu-24.04.1-desktop-amd64.iso&tr=udp://"));
    assert_eq!(first.published_date.as_deref(), Some("2024-09-08T18:18:48"));
    let seeds: Vec<u64> = results.iter().map(|r| torrent(r).seed.unwrap()).collect();
    assert!(seeds.windows(2).all(|pair| pair[0] >= pair[1]));
    let none = r#"[{"id":"0","name":"No results returned","info_hash":"0","seeders":"0"}]"#;
    assert!(engine
        .parse(&context("all", None), none)
        .unwrap()
        .is_empty());
}

#[test]
fn solidtorrents() {
    let engine = engine_with(
        "name: solidtorrents\nengine: solidtorrents\nbase_url:\n  - https://solidtorrents.to\n  - https://bitsearch.to",
    );
    assert_eq!(
        url(&engine),
        "https://solidtorrents.to/search?q=linux+kernel&page=2"
    );
    let results = parse(&engine, "solidtorrents/search.html");
    // the anime result without a torrent is left out
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "ubuntu-22.04.3-desktop-amd64.iso");
    assert_eq!(
        first.url,
        "https://solidtorrents.to/torrent/ubuntu-22-04-3-desktop-amd64-iso/64f0a1b2c3d4e5f6a7b8c9d0"
    );
    let fields = torrent(first);
    assert_eq!((fields.seed, fields.leech), (Some(345), Some(12)));
    assert_eq!(fields.filesize, "4.7 GB");
    assert!(fields.torrentfile.ends_with(".torrent"));
    assert!(fields.magnetlink.starts_with("magnet:?xt=urn:btih:a783"));
    assert_eq!(first.published_date.as_deref(), Some("2023-08-10T00:00:00"));
    assert_eq!(metadata(first, "category").as_deref(), Some("Software"));
}

#[test]
fn bt4g() {
    let engine = engine("bt4g", "bt4g");
    assert_eq!(
        url(&engine),
        "https://bt4gprx.com/search?q=linux%20kernel&orderby=time&category=all&p=2&page=rss"
    );
    let plain = request(&engine, &context("all", None)).url;
    assert!(plain.contains("&orderby=relevance&"), "{plain}");

    let results = parse(&engine, "bt4g/search.rss");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "ubuntu-24.04.1-desktop-amd64.iso");
    assert_eq!(
        first.url,
        "https://bt4gprx.com/magnet/4a3f5e08bcef825718eda30637230585e3330599"
    );
    let fields = torrent(first);
    assert_eq!(fields.filesize, "5.69GB");
    assert_eq!((fields.seed, fields.leech), (None, None));
    assert!(fields.magnetlink.starts_with("magnet:?xt=urn:btih:4a3f"));
    assert!(fields.magnetlink.contains("&dn="));
    assert_eq!(first.published_date.as_deref(), Some("2024-08-30T12:01:02"));
    // CDATA
    assert_eq!(torrent(&results[1]).filesize, "8.16MB");
    let html = "<!DOCTYPE html><html><head><title>Attention Required!</title></head></html>";
    assert!(engine.parse(&context("all", None), html).is_err());
}

#[test]
fn x1337() {
    let engine = engine("1337x", "1337x");
    assert_eq!(url(&engine), "https://1337x.to/search/linux%20kernel/2/");
    let results = parse(&engine, "1337x/search.html");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "Ubuntu 22.04 Desktop amd64");
    assert_eq!(
        first.url,
        "https://1337x.to/torrent/5839201/Ubuntu-22-04-Desktop-amd64/"
    );
    let fields = torrent(first);
    assert_eq!((fields.seed, fields.leech), (Some(1034), Some(56)));
    assert_eq!(fields.filesize, "3.4 GB");
}

#[test]
fn nyaa() {
    let engine = engine("nyaa", "nyaa");
    assert_eq!(url(&engine), "https://nyaa.si/?q=linux+kernel&p=2");
    let results = parse(&engine, "nyaa/search.html");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "Ubuntu 24.04 LTS Desktop amd64");
    assert_eq!(first.url, "https://nyaa.si/view/1234567");
    assert_eq!(
        first.content,
        "Category: \"Software - Applications\". Downloaded 3456 times."
    );
    let fields = torrent(first);
    assert_eq!((fields.seed, fields.leech), (Some(120), Some(4)));
    assert_eq!(fields.filesize, "5.7 GiB");
    assert_eq!(
        fields.torrentfile,
        "https://nyaa.si/download/1234567.torrent"
    );
    assert!(fields.magnetlink.starts_with("magnet:?xt=urn:btih:abcdef"));
}

#[test]
fn tokyotoshokan() {
    let engine = engine("tokyotoshokan", "tokyotoshokan");
    assert_eq!(
        url(&engine),
        "https://www.tokyotosho.info/search.php?page=2&terms=linux+kernel"
    );
    let results = parse(&engine, "tokyotoshokan/search.html");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(
        first.title,
        "[SubsPlease] One Piece - 1100 (1080p) [ABCD1234].mkv"
    );
    assert_eq!(first.url, "https://nyaa.si/download/1790001.torrent");
    assert_eq!(first.content, "Comment: https://subsplease.org");
    assert_eq!(first.published_date.as_deref(), Some("2024-03-10T15:02:00"));
    let fields = torrent(first);
    assert_eq!((fields.seed, fields.leech), (Some(1234), Some(56)));
    assert_eq!(fields.filesize, "1.42GB");
    assert!(fields
        .magnetlink
        .starts_with("magnet:?xt=urn:btih:ONEPIECE"));
    // no magnet link
    assert_eq!(torrent(&results[1]).magnetlink, "");
    assert_eq!(torrent(&results[1]).filesize, "512MB");
}

#[test]
fn btdigg() {
    let engine = engine("btdigg", "btdigg");
    // the pages count from 0
    assert_eq!(
        url(&engine),
        "https://btdig.com/search?q=linux%20kernel&p=1"
    );
    let results = parse(&engine, "btdigg/search.html");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.title, "Ubuntu MATE ISO Archive (2025)");
    assert_eq!(
        first.url,
        "https://btdig.com/f4f4b2530901b9ec81ae9cbea124a21a82826bfa/ubuntu"
    );
    assert!(
        first
            .content
            .starts_with("Ubuntu MATE ISO Archive (2025) | 14.04 | amd64 |"),
        "{}",
        first.content
    );
    let fields = torrent(first);
    assert_eq!(fields.filesize, "181.26 GB");
    assert_eq!(fields.files, Some(396));
    assert!(fields
        .magnetlink
        .starts_with("magnet:?xt=urn:btih:f4f4b2530901"));
}

// software

#[test]
fn gitea() {
    let engine = engine_with("name: gitea.com\nengine: gitea\nbase_url: https://gitea.com");
    assert_eq!(
        url(&engine),
        "https://gitea.com/api/v1/repos/search?q=linux+kernel&limit=10&sort=updated&order=desc&page=2"
    );
    let results = parse(&engine, "gitea/search.json");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.title, "gitea/helm-gitea");
    assert_eq!(first.url, "https://gitea.com/gitea/helm-gitea");
    assert!(first
        .content
        .starts_with("Go Template / Helm chart for gitea"));
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://gitea.com/avatars/35dea380390772b3130aafbac7ca49e6")
    );
    assert_eq!(first.published_date.as_deref(), Some("2026-12-06T00:06:09"));
    let fields = package(first);
    assert_eq!(fields.package_name, "helm-gitea");
    assert_eq!(fields.maintainer, "gitea");
    assert_eq!(fields.popularity, "88");
    assert_eq!(fields.tags, ["gitea", "kubernetes", "helm-charts"]);
    assert_eq!(
        fields.source_code_url,
        "https://gitea.com/gitea/helm-gitea.git"
    );
    assert_eq!(first.category, "it");
    // upstream's setup(): an instance is required
    assert!(try_engine("name: gitea\nengine: gitea").is_err());
}

#[test]
fn gitlab() {
    let engine = engine_with("name: gitlab\nengine: gitlab\nbase_url: https://gitlab.com");
    assert_eq!(
        url(&engine),
        "https://gitlab.com/api/v4/projects?search=linux+kernel&page=2"
    );
    let results = parse(&engine, "gitlab/search.json");
    assert_eq!(results.len(), 20);
    let first = &results[0];
    assert_eq!(first.title, "searxng");
    assert_eq!(first.url, "https://gitlab.com/ajavid88/searxng");
    assert_eq!(first.published_date.as_deref(), Some("2026-11-30T09:33:00"));
    let fields = package(first);
    assert_eq!(fields.maintainer, "Ahmad Javid");
    assert_eq!(fields.popularity, "0");
    assert_eq!(
        fields.homepage,
        "https://gitlab.com/ajavid88/searxng/-/blob/master/README.rst"
    );
    assert_eq!(
        fields.source_code_url,
        "https://gitlab.com/ajavid88/searxng.git"
    );
}

#[test]
fn sourcehut() {
    let engine = engine("sourcehut", "sourcehut");
    let request = request(&engine, &context("all", None));
    assert_eq!(
        request.url,
        "https://sr.ht/projects?search=linux+kernel&page=2&sort=recently-updated"
    );
    // the User-Agent of SearXNG
    assert!(request
        .headers
        .iter()
        .any(|(name, _)| *name == "User-Agent"));

    let results = parse(&engine, "sourcehut/search.html");
    // only the first list of events
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "~sircmpwn/sourcehut");
    assert_eq!(first.url, "https://sr.ht/~sircmpwn/sourcehut");
    assert_eq!(first.content, "The sourcehut software forge");
    let fields = package(first);
    assert_eq!(fields.package_name, "sourcehut");
    assert_eq!(fields.maintainer, "sircmpwn");
    assert_eq!(fields.tags, ["forge", "python"]);
}

#[test]
fn npm() {
    let engine = engine("npm", "npm");
    assert_eq!(
        url(&engine),
        "https://api.npms.io/v2/search?from=25&q=linux+kernel&size=25"
    );
    let results = parse(&engine, "npm/search.json");
    assert_eq!(results.len(), 25);
    let first = &results[0];
    assert_eq!(first.title, "express");
    assert_eq!(first.url, "https://www.npmjs.com/package/express");
    assert_eq!(first.published_date.as_deref(), Some("2022-04-29T19:33:40"));
    let fields = package(first);
    assert_eq!(fields.version, "4.18.1");
    assert_eq!(fields.maintainer, "TJ Holowaychuk");
    assert_eq!(fields.tags[0], "express");
    assert_eq!(fields.homepage, "http://expressjs.com/");
    assert_eq!(
        fields.source_code_url,
        "https://github.com/expressjs/express"
    );
}

#[test]
fn pkg_go_dev() {
    let engine = engine("pkg.go.dev", "pkg_go_dev");
    assert_eq!(url(&engine), "https://pkg.go.dev/v1/search?q=linux+kernel");
    let results = parse(&engine, "pkg_go_dev/search.json");
    assert_eq!(results.len(), 26);
    let first = &results[0];
    assert_eq!(first.title, "gopkg.in/yaml.v2");
    assert_eq!(first.url, "https://pkg.go.dev/gopkg.in/yaml.v2");
    assert_eq!(
        first.content,
        "Package yaml implements YAML support for the Go language."
    );
    assert_eq!(package(first).version, "v2.4.0");
    assert_eq!(first.category, "packages");
}

#[test]
fn lib_rs() {
    let engine = engine("lib.rs", "lib_rs");
    assert_eq!(url(&engine), "https://lib.rs/search?q=linux+kernel");
    let results = parse(&engine, "lib_rs/search.html");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.title, "serde");
    assert_eq!(first.url, "https://lib.rs/crates/serde");
    assert_eq!(
        first.content,
        "A generic serialization/deserialization framework"
    );
    let fields = package(first);
    assert_eq!(fields.version, "v1.0.215");
    assert_eq!(fields.popularity, "29.2M");
    assert_eq!(fields.tags, ["#serde", "#serialization", "#no-std"]);
}

#[test]
fn metacpan() {
    let engine = engine("metacpan", "metacpan");
    let request = request(&engine, &context("all", None));
    assert_eq!(request.url, "https://fastapi.metacpan.org/v1/file/_search");
    let body: serde_json::Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["from"], 20);
    assert_eq!(body["size"], 20);
    let query = &body["query"]["bool"]["must"][0]["multi_match"]["query"];
    assert_eq!(query, "linux kernel");
    let results = parse(&engine, "metacpan/search.json");
    assert_eq!(results.len(), 20);
    assert_eq!(results[0].title, "JSON");
    assert_eq!(results[0].url, "https://metacpan.org/pod/JSON");
    assert_eq!(
        results[0].content,
        "JSON (JavaScript Object Notation) encoder/decoder"
    );
}

#[test]
fn alpinelinux() {
    let engine = engine("alpine linux packages", "alpinelinux");
    assert_eq!(
        url(&engine),
        "https://pkgs.alpinelinux.org/packages?name=%2Alinux+kernel%2A&page=2&arch=x86_64"
    );
    // an architecture in the query
    let mut ctx = context("all", None);
    ctx.query = "curl aarch64".into();
    assert_eq!(
        request(&engine, &ctx).url,
        "https://pkgs.alpinelinux.org/packages?name=%2Acurl%2A&page=2&arch=aarch64"
    );
    let results = parse(&engine, "alpinelinux/search.html");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(first.title, "font-iosevka-curly");
    assert_eq!(
        first.url,
        "https://pkgs.alpinelinux.org/package/edge/community/x86_64/font-iosevka-curly"
    );
    assert_eq!(first.published_date.as_deref(), Some("2026-12-04T19:19:31"));
    let fields = package(first);
    assert_eq!(fields.version, "34.9.2-r0");
    assert_eq!(fields.homepage, "https://typeof.net/Iosevka/");
    assert_eq!(fields.maintainer, "Will Sinatra");
    assert_eq!(fields.license_name, "OFL-1.1");
    assert_eq!(fields.tags, ["community"]);
}

#[test]
fn voidlinux() {
    let engine = engine("voidlinux", "voidlinux");
    assert_eq!(
        url(&engine),
        "https://xq-api.voidlinux.org/v1/query/x86_64?q=linux+kernel"
    );
    let mut ctx = context("all", None);
    ctx.query = "curl x86_64-musl".into();
    assert_eq!(
        request(&engine, &ctx).url,
        "https://xq-api.voidlinux.org/v1/query/x86_64-musl?q=curl"
    );
    let results = parse(&engine, "voidlinux/search.json");
    // the packages of one template are one result
    assert_eq!(results.len(), 15);
    let first = &results[0];
    assert_eq!(first.title, "coeurl | coeurl-32bit | coeurl-dbg");
    assert_eq!(
        first.url,
        "https://github.com/void-linux/void-packages/tree/master/srcpkgs/coeurl"
    );
    assert!(first.content.ends_with(" - 30.46 KB"), "{}", first.content);
    let fields = package(first);
    assert_eq!(fields.version, "v0.3.1_2");
    assert_eq!(fields.tags, ["current", "multilib", "debug"]);
}

#[test]
fn cachy_os() {
    let engine = engine("cachy os packages", "cachy_os");
    assert_eq!(
        url(&engine),
        "https://packages.cachyos.org/api/search?search=linux+kernel&page_size=15&current_page=2"
    );
    let results = parse(&engine, "cachy_os/search.json");
    assert_eq!(results.len(), 15);
    let first = &results[0];
    assert_eq!(first.title, "archlinux-keyring (cachyos)");
    assert_eq!(
        first.url,
        "https://packages.cachyos.org/package/cachyos/any/archlinux-keyring"
    );
    assert_eq!(first.content, "Arch Linux PGP keyring");
    assert!(first.published_date.is_some());
    let fields = package(first);
    assert_eq!(fields.version, "1:20261204-1");
    assert_eq!(fields.tags, ["any"]);
}

#[test]
fn huggingface() {
    let engine = engine("huggingface", "huggingface");
    assert_eq!(
        url(&engine),
        "https://huggingface.co/api/models?direction=-1&search=linux+kernel&limit=20"
    );
    let results = parse(&engine, "huggingface/models.json");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.title, "llamaindex/OCRia-nano-1");
    assert_eq!(first.url, "https://huggingface.co/llamaindex/OCRia-nano-1");
    assert!(
        first
            .content
            .starts_with("Likes: 537 | Downloads: 26,814 | Tags: liteparse, onnx"),
        "{}",
        first.content
    );
    assert_eq!(first.published_date.as_deref(), Some("2026-11-03T21:44:40"));

    let datasets = engine_with(
        "name: huggingface datasets\nengine: huggingface\nhuggingface_endpoint: datasets",
    );
    assert!(url(&datasets).starts_with("https://huggingface.co/api/datasets?"));
    let results = parse(&datasets, "huggingface/datasets.json");
    assert_eq!(results.len(), 5);
    assert_eq!(
        results[0].url,
        "https://huggingface.co/datasets/wikimedia/wikipedia"
    );
    let wrong = "name: hf\nengine: huggingface\nhuggingface_endpoint: papers";
    assert!(try_engine(wrong).is_err());
}

#[test]
fn ollama() {
    let engine = engine("ollama", "ollama");
    assert_eq!(url(&engine), "https://ollama.com/search?q=linux+kernel");
    let results = parse(&engine, "ollama/search.html");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(first.title, "llama3.1");
    assert_eq!(first.url, "https://ollama.com/library/llama3.1");
    assert!(first
        .content
        .starts_with("Llama 3.1 is a new state-of-the-art model"));
    assert_eq!(first.published_date.as_deref(), Some("2024-11-30T00:00:00"));
}

#[test]
fn microsoft_learn() {
    let engine = engine("microsoft learn", "microsoft_learn");
    assert_eq!(
        url(&engine),
        "https://learn.microsoft.com/api/search?search=linux+kernel&locale=de-de\
         &scoringprofile=semantic-answers&facet=category&facet=products&facet=tags\
         &%24top=10&%24skip=10&expandScope=true&includeQuestion=false&applyOperator=false\
         &partnerId=LearnSite"
    );
    let all = request(&engine, &context("all", None)).url;
    assert!(all.contains("&locale=en-us&"), "{all}");
    let results = parse(&engine, "microsoft_learn/search.json");
    assert_eq!(results.len(), 10);
    assert_eq!(results[0].title, "What is PowerShell? - PowerShell");
    assert_eq!(
        results[0].url,
        "https://learn.microsoft.com/en-us/powershell/scripting/overview"
    );
    assert!(results[0].content.starts_with("Command-line Shell"));
}

#[test]
fn nvd() {
    let engine = engine("national vulnerability database", "nvd");
    let request = request(&engine, &context("all", None));
    assert_eq!(
        request.url,
        "https://nvd.nist.gov/extensions/nudp/services/json/nvd/cve/search/results\
         ?resultType=records&keyword=linux+kernel&rowCount=10&offset=10"
    );
    let referer = ("Referer", "https://nvd.nist.gov/vuln/search".to_string());
    assert!(request.headers.contains(&referer));
    let results = parse(&engine, "nvd/search.json");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.title, "CVE-2026-9661");
    assert_eq!(first.url, "https://nvd.nist.gov/vuln/detail/CVE-2026-9661");
    assert!(first.content.starts_with("Poste Italiane Postecert"));
    assert_eq!(first.published_date.as_deref(), Some("2026-11-13T22:17:27"));
    assert_eq!(metadata(first, "severity").as_deref(), Some("HIGH"));
    assert_eq!(metadata(first, "cvss score").as_deref(), Some("7.0"));
}

// files

#[test]
fn annas_archive() {
    let yaml = "name: annas archive\nengine: annas_archive\nbase_url:\n  - https://annas-archive.gl\n  - https://annas-archive.vg";
    let engine = engine_with(yaml);
    assert_eq!(
        url(&engine),
        "https://annas-archive.gl/search?lang=de&q=linux+kernel&page=2"
    );
    let all = request(&engine, &context("all", None)).url;
    assert_eq!(all, "https://annas-archive.gl/search?q=linux+kernel&page=2");
    let sorted = engine_with(&format!("{yaml}\naa_sort: newest\naa_ext: pdf"));
    let sorted = request(&sorted, &context("all", None)).url;
    assert_eq!(
        sorted,
        "https://annas-archive.gl/search?ext=pdf&sort=newest&q=linux+kernel&page=2"
    );
    // upstream's setup()
    assert!(try_engine(&format!("{yaml}\naa_sort: best")).is_err());
    assert!(try_engine("name: annas archive\nengine: annas_archive").is_err());
    // another name: still checked against the traits of `annas archive`
    let articles = engine_with(
        "name: annas articles\nengine: annas_archive\nbase_url: https://annas-archive.gl\n\
         aa_content: magazine\naa_ext: pdf\naa_sort: newest",
    );
    assert_eq!(
        request(&articles, &context("de", None)).url,
        "https://annas-archive.gl/search?content=magazine&ext=pdf&sort=newest&q=linux+kernel&page=2"
    );
    let bad = "name: annas articles\nengine: annas_archive\nbase_url: x\naa_sort: best";
    assert!(try_engine(bad).is_err());

    let results = parse(&engine, "annas_archive/search.html");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "The Rust Programming Language, 2nd Edition");
    assert_eq!(
        first.url,
        "https://annas-archive.gl/md5/0a1b2c3d4e5f60718293a4b5c6d7e8f9"
    );
    assert!(first.content.starts_with("The official book on the Rust"));
    assert!(first
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("rust-book.jpg"));
    let ResultKind::Paper(Paper {
        authors,
        publisher,
        tags,
        ..
    }) = &first.kind
    else {
        panic!("not a paper: {:?}", first.kind);
    };
    assert_eq!(authors, &["Steve Klabnik; Carol Nichols"]);
    assert_eq!(publisher, "No Starch Press, 2023");
    assert_eq!(tags[..3], ["English [en]", "EPUB", "5.9MB"]);
    assert_eq!(first.category, "files");
}

#[test]
fn findfiles() {
    let engine =
        engine_with("name: findfiles\nengine: findfiles\nfindfiles_categ: all\ncategories: files");
    assert_eq!(
        url(&engine),
        "https://findfiles.net/en/serp/all/?query=linux+kernel&contentguard=contentguard.moderate&page=2"
    );
    let results = parse(&engine, "findfiles/search.html");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.title, "linux-6.12.tar.xz");
    assert_eq!(
        first.url,
        "https://mirrors.example.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz"
    );
    assert_eq!(first.content, "140.2 MB application/x-xz 2024-11-17");
    let ResultKind::File(file) = &first.kind else {
        panic!("not a file: {:?}", first.kind);
    };
    assert_eq!(file.filename, "linux-6.12.tar.xz");
    assert_eq!(file.size, "140.2 MB");

    let images = engine_with("name: findfiles images\nengine: findfiles\nfindfiles_categ: image");
    assert!(url(&images).starts_with("https://findfiles.net/en/serp/image/?"));
    let results = parse(&images, "findfiles/search.html");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://example.org/images/tux.png");
    assert_eq!(results[0].title, "tux.png");
    assert_eq!(
        results[0].thumbnail.as_deref(),
        Some("https://findfiles.net/thumb/tux.png")
    );
    assert!(matches!(results[0].kind, ResultKind::Image(_)));

    let videos = engine_with("name: findfiles videos\nengine: findfiles\nfindfiles_categ: video");
    let results = parse(&videos, "findfiles/search.html");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].url, "https://example.org/videos/linux-intro.mp4");
    assert_eq!(results[0].iframe_src, Some(results[0].url.clone()));
    assert_eq!(results[0].title, "linux-intro.mp4");

    let wrong = "name: findfiles\nengine: findfiles\nfindfiles_categ: books";
    assert!(try_engine(wrong).is_err());
}

#[test]
fn the_upstream_settings_load_every_engine_of_the_family() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sxn-core/tests/fixtures/upstream_settings.yml"
    );
    let settings = sxn_core::settings::Settings::from_file(std::path::Path::new(path)).unwrap();
    let registry = sxn_engines::EngineRegistry::from_settings(&settings);
    let modules = [
        "mediawiki",
        "kickass",
        "piratebay",
        "solidtorrents",
        "bt4g",
        "1337x",
        "nyaa",
        "tokyotoshokan",
        "btdigg",
        "gitea",
        "gitlab",
        "sourcehut",
        "npm",
        "pkg_go_dev",
        "lib_rs",
        "metacpan",
        "alpinelinux",
        "voidlinux",
        "cachy_os",
        "huggingface",
        "ollama",
        "microsoft_learn",
        "nvd",
        "annas_archive",
        "findfiles",
    ];
    let ours = settings
        .engines
        .iter()
        .filter(|e| modules.contains(&e.engine_type()));
    let names: Vec<&str> = ours.map(|engine| engine.name.as_str()).collect();
    assert!(names.len() > 40, "{names:?}");
    for name in &names {
        let engine = registry
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not loaded"));
        assert!(modules.contains(&engine.engine_type()), "{name}");
    }
    // upstream's default engines of the family
    for name in [
        "gentoo",
        "wikinews",
        "wiktionary",
        "kickass",
        "piratebay",
        "solidtorrents",
        "bt4g",
    ] {
        assert!(registry.enabled_by_default(name), "{name} is off");
    }
    assert!(registry.capabilities("bt4g").time_range_support);
    assert!(!registry.capabilities("piratebay").paging);
}
