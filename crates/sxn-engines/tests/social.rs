//! The engines of the family "social" (`fam_social`): the requests they
//! build and what they read from saved answers (`tests/fixtures/<engine>/`).

use std::sync::Arc;

use sxn_core::engine::{EngineError, EngineResponse, SearchContext};
use sxn_core::http::HttpClient;
use sxn_core::model::{AnswerKind, ResultKind, SafeSearch, SearchResult, TimeRange, Weather};
use sxn_core::settings::EngineSettings;
use sxn_engines::fam_social::{boardreader_session_of, open_meteo_place_of, Request, SocialEngine};

#[test]
fn upstream_settings_load_the_social_engines() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sxn-core/tests/fixtures/upstream_settings.yml"
    );
    let settings = sxn_core::settings::Settings::from_file(std::path::Path::new(path)).unwrap();
    let registry = sxn_engines::EngineRegistry::from_settings(&settings);
    let enabled = [
        "lemmy communities",
        "lemmy users",
        "lemmy posts",
        "lemmy comments",
        "mastodon users",
        "mastodon hashtags",
        "tootfinder",
        "reuters",
        "chefkoch",
        "photon",
        "wttr.in",
        "pdbe",
        "arch linux wiki",
        "pypi",
    ];
    for name in enabled {
        assert!(registry.get(name).is_some(), "{name} is not loaded");
        assert!(registry.enabled_by_default(name), "{name} is off");
    }
    for name in [
        "9gag",
        "discuss.python",
        "caddy.community",
        "pi-hole.community",
        "imdb",
    ] {
        assert!(registry.get(name).is_some(), "{name} is not loaded");
        assert!(!registry.enabled_by_default(name), "{name} is on");
    }
    let wttr = registry.get("wttr.in").unwrap();
    assert_eq!(wttr.engine_type(), "wttr");
    assert_eq!(wttr.categories()[0], "weather");
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The engine of a module, named like upstream (the traits follow the name).
fn named(name: &str, module: &str) -> SocialEngine {
    engine_with(&format!("name: {name}\nengine: {module}"))
}

fn engine_with(yaml: &str) -> SocialEngine {
    let settings: EngineSettings = serde_yaml::from_str(yaml).unwrap();
    let module = settings.engine.clone();
    SocialEngine::new(&module, settings).unwrap()
}

/// Page 2 of `linux` in a language, with a time range.
fn context(language: &str, time_range: Option<TimeRange>) -> SearchContext {
    SearchContext {
        query: "linux".into(),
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

fn request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    engine.request(ctx, "TOKEN").expect("a request")
}

fn url(engine: &SocialEngine, language: &str, time_range: Option<TimeRange>) -> String {
    request(engine, &context(language, time_range)).url
}

fn response(engine: &SocialEngine, fixture_name: &str) -> EngineResponse {
    let ctx = context("all", None);
    engine.parse(&ctx, &fixture(fixture_name), "").unwrap()
}

fn parse(engine: &SocialEngine, fixture_name: &str) -> Vec<SearchResult> {
    response(engine, fixture_name).results
}

fn metadata(result: &SearchResult, key: &str) -> Option<String> {
    let metadata = result.metadata.as_ref()?;
    let entry = metadata.iter().find(|(name, _)| name == key);
    entry.map(|(_, value)| value.clone())
}

fn weather(response: &EngineResponse) -> &Weather {
    assert_eq!(response.answers.len(), 1);
    match &response.answers[0].kind {
        AnswerKind::Weather(weather) => weather,
        other => panic!("not a weather answer: {other:?}"),
    }
}

#[test]
fn lemmy() {
    let communities =
        engine_with("name: lemmy communities\nengine: lemmy\nlemmy_type: Communities");
    assert_eq!(
        url(&communities, "de-DE", None),
        "https://lemmy.ml/api/v3/search?q=linux&page=2&type_=Communities"
    );
    let results = parse(&communities, "lemmy/communities.json");
    assert_eq!(results.len(), 10);
    assert_eq!(results[0].url, "https://lemmy.ml/c/rustthai");
    assert_eq!(results[0].title, "Thai Rust Programming Language Community");
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2021-09-24T02:32:10")
    );
    assert_eq!(metadata(&results[0], "subscribers").as_deref(), Some("106"));
    // the icon, else the banner
    assert!(results[1]
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://lemmy.ml/pictrs/"));

    let users = engine_with("name: lemmy users\nengine: lemmy\nlemmy_type: Users");
    let results = parse(&users, "lemmy/users.json");
    assert_eq!(results.len(), 10);
    assert_eq!(results[1].url, "https://lemmy.world/u/rustyfish");
    assert_eq!(results[1].content, "Alt: @rustyfish@piefed.world");

    let posts = engine_with("name: lemmy posts\nengine: lemmy\nlemmy_type: Posts");
    let results = parse(&posts, "lemmy/posts.json");
    assert_eq!(results.len(), 4);
    assert_eq!(results[0].url, "https://sh.itjust.works/post/70996238");
    assert_eq!(metadata(&results[0], "upvotes").as_deref(), Some("41"));
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2026-12-05T23:48:14")
    );
    let thumbnail = results[1].thumbnail.as_deref().unwrap();
    assert!(
        thumbnail.ends_with("?format=webp&thumbnail=208"),
        "{thumbnail}"
    );
    assert_eq!(metadata(&results[1], "user").as_deref(), Some("rss"));

    let comments = engine_with("name: lemmy comments\nengine: lemmy\nlemmy_type: Comments");
    let results = parse(&comments, "lemmy/comments.json");
    assert_eq!(results.len(), 4);
    assert_eq!(results[0].url, "https://lemmy.world/comment/27216182");
    // the title of the post of the comment
    assert_eq!(
        results[0].title,
        "The tricky reason people aren’t signing up for a free $1,000 from Trump"
    );
    assert!(metadata(&results[0], "community").is_some());

    let error = SocialEngine::new(
        "lemmy",
        serde_yaml::from_str("name: x\nengine: lemmy\nlemmy_type: Votes").unwrap(),
    );
    assert!(error.is_err());
}

#[test]
fn mastodon() {
    let accounts = engine_with(
        "name: mastodon users\nengine: mastodon\nmastodon_type: accounts\nbase_url: https://mastodon.social",
    );
    assert_eq!(
        url(&accounts, "de-DE", None),
        "https://mastodon.social/api/v2/search?q=linux&resolve=false&type=accounts&limit=40"
    );
    let results = parse(&accounts, "mastodon/accounts.json");
    assert_eq!(results.len(), 5);
    assert_eq!(results[0].url, "https://linuxrocks.online/users/Linux");
    assert_eq!(results[0].title, "Linux (11080 followers)");
    // the note is HTML
    assert!(results[0]
        .content
        .starts_with("Linux: a free computer operating system family."));
    assert_eq!(results[1].published_date.as_deref(), Some("2023-06-13"));
    assert!(results[1].thumbnail.is_some());

    let hashtags =
        engine_with("name: mastodon hashtags\nengine: mastodon\nmastodon_type: hashtags");
    let results = parse(&hashtags, "mastodon/hashtags.json");
    assert_eq!(results.len(), 5);
    assert_eq!(results[0].url, "https://mastodon.social/tags/linux");
    assert_eq!(results[0].title, "linux");
    assert_eq!(
        results[0].content,
        "Hashtag has been used 3904 times by 1427 different users"
    );
}

#[test]
fn tootfinder() {
    let engine = named("tootfinder", "tootfinder");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.tootfinder.ch/rest/api/search/linux"
    );
    // PHP warnings before the JSON line
    let results = parse(&engine, "tootfinder/search.json");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://social.heise.de/@heiseonline/117539655609511215"
    );
    assert_eq!(
        first.title,
        "Erneut kritischer Bug in Linux TCP/IP aufgedeckt – Updates in Arbeit"
    );
    // a hashtag is one word
    assert!(
        first
            .content
            .starts_with("Einige der zuletzt hier besonders häufig geteilten #News:"),
        "{}",
        first.content
    );
    assert_eq!(first.published_date.as_deref(), Some("2026-11-01T06:00:11"));
    // the preview of the first image
    assert!(results[1].thumbnail.as_deref().unwrap().contains("/small/"));
}

#[test]
fn ninegag() {
    let engine = named("9gag", "9gag");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://9gag.com/v1/search-posts?query=linux&c=10"
    );
    let response = response(&engine, "9gag/search.json");
    assert_eq!(response.results.len(), 4);
    let photo = &response.results[0];
    assert_eq!(photo.url, "http://9gag.com/gag/a9zb9e1");
    assert_eq!(photo.title, "Impossible to tell the difference");
    assert!(matches!(photo.kind, ResultKind::Image(_)));
    assert_eq!(
        photo.img_src.as_deref(),
        Some("https://img-9gag-fun.9cache.com/photo/a9zb9e1_700b.jpg")
    );
    // a tall image: the uncropped thumbnail
    assert!(photo
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("_fbthumbnail.jpg"));
    let animated = &response.results[1];
    assert!(matches!(animated.kind, ResultKind::Video(_)));
    assert_eq!(
        animated.iframe_src.as_deref(),
        Some("https://img-9gag-fun.9cache.com/photo/aLLRY5v_460sv.mp4")
    );
    assert_eq!(response.suggestions.len(), 10);
    assert_eq!(response.suggestions[0], "cat");
}

#[test]
fn discourse() {
    let engine = engine_with(
        "name: discuss.python\nengine: discourse\nbase_url: 'https://discuss.python.org'\nshow_avatar: true",
    );
    let request = request(&engine, &context("de-DE", Some(TimeRange::Month)));
    let after = jiff::Zoned::now() - jiff::SignedDuration::from_hours(31 * 24);
    assert_eq!(
        request.url,
        format!(
            "https://discuss.python.org/search.json?q=linux+order%3Alikes+after%3A{}&page=2",
            after.strftime("%Y-%m-%d")
        )
    );
    assert!(request
        .headers
        .contains(&("X-Requested-With", "XMLHttpRequest".into())));
    // a query of two letters is not searched
    let mut ctx = context("all", None);
    ctx.query = "py".into();
    assert!(engine.request(&ctx, "").is_none());

    let results = parse(&engine, "discourse/search.json");
    assert_eq!(results.len(), 4);
    let first = &results[0];
    assert_eq!(first.url, "https://discuss.python.org/p/276993");
    assert_eq!(first.title, "PEP 814: Add frozendict built-in type");
    assert_eq!(first.published_date.as_deref(), Some("2025-11-13T09:53:50"));
    assert!(metadata(first, "user").unwrap().starts_with('@'));
    assert!(first
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://discuss.python.org/"));

    let missing = serde_yaml::from_str("name: x\nengine: discourse").unwrap();
    assert!(SocialEngine::new("discourse", missing).is_err());
}

#[test]
fn boardreader() {
    let engine = named("boardreader", "boardreader");
    assert_eq!(
        url(&engine, "de-DE", Some(TimeRange::Month)),
        "https://boardreader.com/return.php?query=linux&page=2&language=German&session_id=TOKEN&period=30"
    );
    assert!(url(&engine, "all", None).contains("&language=All&"));
    assert_eq!(
        boardreader_session_of(&fixture("boardreader/home.html")).as_deref(),
        Some("dc4fd22a767767dd7927551c8a7b43636b14cb49ac0566.32738460")
    );

    let results = parse(&engine, "boardreader/search.json");
    assert_eq!(results.len(), 4);
    let first = &results[0];
    assert_eq!(first.url, "https://tieba.baidu.com/p/11073590166?pn=2");
    // the markers of the keyword go
    assert_eq!(
        first.title,
        "RE:8里有没有做双系统的8U？ 你们的盘一般给Linux多少空"
    );
    assert_eq!(first.published_date.as_deref(), Some("2026-12-05T21:48:00"));
    assert_eq!(metadata(first, "author").as_deref(), Some("東雲門風子"));
}

#[test]
fn reuters() {
    let engine = named("reuters", "reuters");
    let url = url(&engine, "de-DE", Some(TimeRange::Week));
    let query = url.split_once("?query=").unwrap().1;
    let query: String = url::form_urlencoded::parse(format!("q={query}").as_bytes())
        .next()
        .unwrap()
        .1
        .into();
    assert!(
        query.starts_with(
            r#"{"keyword": "linux", "offset": 20, "orderby": "relevance", "size": 20, "website": "reuters", "start_date": ""#
        ),
        "{query}"
    );

    let results = parse(&engine, "reuters/search.json");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.reuters.com/sustainability/climate-energy/un-climate-talks-2026-12-05/"
    );
    assert_eq!(first.title, "UN climate talks enter final week");
    assert_eq!(first.published_date.as_deref(), Some("2026-12-05T20:41:20"));
    assert_eq!(
        metadata(first, "kicker").as_deref(),
        Some("Climate & Energy")
    );
    assert!(first.thumbnail.as_deref().unwrap().ends_with("&height=80"));

    // DataDome's captcha (HTTP 401: an empty answer, or its page)
    let ctx = context("all", None);
    for page in ["", &fixture("reuters/datadome.html")] {
        assert!(matches!(
            engine.parse(&ctx, page, ""),
            Err(EngineError::Captcha)
        ));
    }
}

#[test]
fn news_of_germany() {
    let engine = named("tagesschau", "tagesschau");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.tagesschau.de/api2u/search?searchText=linux&pageSize=10&resultPage=1"
    );
    let results = parse(&engine, "tagesschau/search.json");
    assert_eq!(results.len(), 5);
    assert_eq!(
        results[0].url,
        "https://www1.wdr.de/nrw/sauerland-siegerland/kreis-soest/gruenkohl-kale-trend-soest-110.html"
    );
    assert_eq!(
        results[0].title,
        "Trendiges Wintergemüse: Grünkohl macht Karriere"
    );
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2026-12-05T06:02:00")
    );
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("16x9-256.jpg"));
    // a video with an adaptive stream only: the page of the video
    let video = &results[3];
    assert!(matches!(video.kind, ResultKind::Video(_)));
    assert_eq!(video.iframe_src, None);
    assert!(video
        .url
        .starts_with("https://www.tagesschau.de/multimedia/video/wdr-simon-jakobs"));

    let engine = named("bpb", "bpb");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.bpb.de/bpbapi/filter/search?query%5Bterm%5D=linux&page=1\
         &sort%5Bdirection%5D=descending&payload%5Bnid%5D=65350"
    );
    let results = parse(&engine, "bpb/search.json");
    assert_eq!(results.len(), 15);
    assert_eq!(results[0].url, "https://www.bpb.de/themen/bildung/dekos/");
    assert_eq!(results[0].title, "Demokratiekosmos Schule");
    assert_eq!(
        metadata(&results[0], "overline").as_deref(),
        Some("Dossier")
    );
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2022-09-08T22:00:00")
    );
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://www.bpb.de/cache/"));

    let engine = named("destatis", "destatis");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.destatis.de/SiteGlobals/Forms/Suche/Expertensuche_Formular.html\
         ?templateQueryString=linux&gtp=474_list%253D2"
    );
    let results = parse(&engine, "destatis/search.html");
    assert_eq!(results.len(), 4);
    assert!(results[0]
        .url
        .starts_with("https://www.destatis.de/Europa/DE/Thema/"));
    assert_eq!(
        results[0].title,
        "Publikation: \"Qualität der Arbeit 2025\""
    );
    assert_eq!(results[1].title, "Mikrozensus");
    assert_eq!(
        metadata(&results[1], "doctype").as_deref(),
        Some("Übersichtsseite")
    );
}

#[test]
fn news_of_italy() {
    let engine = named("il post", "il_post");
    assert_eq!(
        url(&engine, "it-IT", Some(TimeRange::Month)),
        "https://api.ilpost.org/search/api/site_search/?qs=linux&pg=2&sort=date_d\
         &filters=ctype%3Aarticoli%3Bpub_date%3Aultimi_30_giorni"
    );
    // no filter for a day: upstream does not search
    assert!(engine
        .request(&context("all", Some(TimeRange::Day)), "")
        .is_none());
    let results = parse(&engine, "il_post/search.json");
    assert_eq!(results.len(), 10);
    assert_eq!(
        results[0].url,
        "https://www.ilpost.it/2026/12/05/russia-espropri-case-ucraina-occupata/"
    );
    assert_eq!(
        results[0].title,
        "La Russia si sta prendendo anche le case dell’Ucraina occupata"
    );
    assert!(results[0].thumbnail.is_some());

    let engine = named("ansa", "ansa");
    assert_eq!(
        url(&engine, "it-IT", Some(TimeRange::Month)),
        "https://www.ansa.it/ricerca/ansait/search.shtml?any=linux&start=12&sort=data%3Adesc&periodo=31"
    );
    let results = parse(&engine, "ansa/search.html");
    assert_eq!(results.len(), 4);
    assert!(results[0]
        .url
        .starts_with("https://www.ansa.it/sito/notizie/politica/2026/12/05/meloni-ad-atreju"));
    assert_eq!(
        results[0].title,
        "Meloni attacca il campo largo e promette 2,5 miliardi contro il caro bollette"
    );
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2026-12-05T20:41:20")
    );
}

#[test]
fn pypi() {
    let engine = named("pypi", "pypi");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://pypi.org/search/?q=linux&page=2"
    );
    let results = parse(&engine, "pypi/search.html");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://pypi.org/project/requests/");
    assert_eq!(first.title, "requests");
    assert_eq!(first.content, "Python HTTP for Humans.");
    assert_eq!(first.published_date.as_deref(), Some("2025-08-18T20:46:02"));
    match &first.kind {
        ResultKind::Package(package) => {
            assert_eq!(package.package_name, "requests");
            assert_eq!(package.version, "2.32.5");
        }
        other => panic!("not a package: {other:?}"),
    }
    // Fastly's bot challenge
    let ctx = context("all", None);
    let challenge = engine.parse(&ctx, &fixture("pypi/challenge.html"), "");
    assert!(matches!(challenge, Err(EngineError::Captcha)));
}

#[test]
fn app_stores() {
    let engine = named("steam", "steam");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://store.steampowered.com/api/storesearch/?term=linux&cc=us&l=en"
    );
    let results = parse(&engine, "steam/search.json");
    assert_eq!(results.len(), 10);
    assert_eq!(results[0].url, "https://store.steampowered.com/app/620");
    assert_eq!(results[0].title, "Portal 2");
    assert_eq!(
        results[0].content,
        "Price: 9.99 USD | Platforms: windows, linux"
    );
    assert!(results[0].thumbnail.is_some());

    let engine = named("apple app store", "apple_app_store");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://itunes.apple.com/search?term=linux&media=software&explicit=No"
    );
    let mut ctx = context("all", None);
    ctx.safesearch = SafeSearch::Off;
    assert!(request(&engine, &ctx).url.ends_with("&explicit=Yes"));
    let results = parse(&engine, "apple_app_store/search.json");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].title, "Firefox Fast & Private Browser");
    assert!(results[0]
        .url
        .starts_with("https://apps.apple.com/us/app/firefox-fast-private-browser/"));
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2026-11-30T02:08:21")
    );
    assert_eq!(
        metadata(&results[0], "author").as_deref(),
        Some("Mozilla Corporation")
    );

    let engine = engine_with("name: google play apps\nengine: google_play\nplay_categ: apps");
    let request = request(&engine, &context("de-DE", None));
    assert_eq!(
        request.url,
        "https://play.google.com/store/search?q=linux&c=apps"
    );
    assert_eq!(request.headers, [("Cookie", "CONSENT=YES+".to_string())]);
    let results = parse(&engine, "google_play/apps.html");
    assert_eq!(results.len(), 20);
    assert_eq!(
        results[0].url,
        "https://play.google.com/store/apps/details?id=org.mozilla.firefox"
    );
    assert_eq!(results[0].title, "Firefox Fast & Private Browser");
    assert_eq!(results[0].content, "Mozilla");
    assert!(results[0].img_src.is_some());

    let engine = engine_with("name: google play movies\nengine: google_play\nplay_categ: movies");
    let results = parse(&engine, "google_play/movies.html");
    assert_eq!(results.len(), 39);
    assert_eq!(results[0].title, "Star Trek Into Darkness");
    assert!(results[0]
        .url
        .starts_with("https://play.google.com/store/movies/details/"));
    assert!(matches!(results[0].kind, ResultKind::Video(_)));
    assert!(results[0].thumbnail.is_some());

    let engine = named("fdroid", "fdroid");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://search.f-droid.org/?q=linux&page=2&lang="
    );
    let results = parse(&engine, "fdroid/search.html");
    assert_eq!(results.len(), 20);
    assert_eq!(
        results[0].url,
        "https://f-droid.org/packages/de.marmaro.krt.ffupdater"
    );
    assert_eq!(results[0].title, "FFUpdater");
    assert_eq!(
        results[0].content,
        "Updater for privacy friendly browsers - GPL-3.0-or-later"
    );
    assert!(results[0].thumbnail.is_some());

    let engine = named("apk mirror", "apkmirror");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.apkmirror.com/?post_type=app_release&searchtype=apk&page=2&s=linux"
    );
    let results = parse(&engine, "apkmirror/search.html");
    assert_eq!(results.len(), 4);
    assert_eq!(results[0].title, "Firefox Nightly for Developers 164.0a1");
    assert!(results[0]
        .url
        .ends_with("/firefox-nightly-for-developers-164-0a1-release/#downloads"));
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://www.apkmirror.com/"));
}

#[test]
fn chefkoch() {
    let engine = named("chefkoch", "chefkoch");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://api.chefkoch.de/v2/search-gateway/recipes?query=linux&limit=20&offset=20"
    );
    // the premium recipe is skipped
    let results = parse(&engine, "chefkoch/search.json");
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0].url,
        "https://www.chefkoch.de/rezepte/1/Pizzateig.html"
    );
    assert_eq!(results[0].title, "Pizzateig");
    assert_eq!(
        results[0].content,
        "Schwierigkeitsstufe (1-3): 1 | Zubereitungszeit: 15min | Anzahl der Zutaten: 5"
    );
    assert_eq!(
        results[0].published_date.as_deref(),
        Some("2004-05-25T13:46:19")
    );
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .contains("/crop-240x300/"));
    assert!(results[1].content.starts_with("wie in Neapel | "));
    let engine = engine_with("name: chefkoch\nengine: chefkoch\nskip_premium: false");
    assert_eq!(parse(&engine, "chefkoch/search.json").len(), 3);
}

#[test]
fn movies() {
    let engine = named("imdb", "imdb");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://v2.sg.media-imdb.com/suggestion/l/linux.json"
    );
    let results = parse(&engine, "imdb/search.json");
    assert_eq!(results.len(), 6);
    assert_eq!(results[0].url, "https://imdb.com/title/tt0076759");
    assert_eq!(
        results[0].title,
        "Star Wars: Episode IV - A New Hope (feature)"
    );
    assert_eq!(
        results[0].content,
        "(811) 1977 - Mark Hamill, Harrison Ford"
    );
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("._V1_QL75_UX280_CR0,0,280,414_.jpg"));

    let engine = named("rottentomatoes", "rottentomatoes");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.rottentomatoes.com/search?search=linux"
    );
    let results = parse(&engine, "rottentomatoes/search.html");
    assert_eq!(results.len(), 4);
    assert_eq!(
        results[0].url,
        "https://www.rottentomatoes.com/m/star_wars_the_mandalorian_and_grogu"
    );
    assert_eq!(results[0].title, "Star Wars: The Mandalorian and Grogu");
    assert_eq!(
        results[0].content,
        "From 2026, Score: 60, Starring Pedro Pascal,Sigourney Weaver,Jeremy Allen White"
    );
    assert!(results[0].thumbnail.is_some());

    let engine = named("moviepilot", "moviepilot");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.moviepilot.de/api/search?q=linux&page=2&type=suggest"
    );
    let mut ctx = context("de-DE", None);
    ctx.query = "genre-actionfilm jahr-2020".into();
    assert_eq!(
        request(&engine, &ctx).url,
        "https://www.moviepilot.de/api/discovery?page=2&order=beste\
         &filters[]=genre-actionfilm&filters[]=jahr-2020"
    );
    let results = parse(&engine, "moviepilot/search.json");
    assert_eq!(results.len(), 5);
    assert_eq!(
        results[0].url,
        "https://www.moviepilot.de/movies/star-wars-episode-7-das-erwachen-der-macht"
    );
    assert_eq!(results[0].title, "Star Wars 7: Das Erwachen der Macht");
    assert!(results[0]
        .content
        .starts_with("Movie, Film · Star Wars: The Force Awakens"));
    assert!(results[0].thumbnail.is_some());

    let engine = named("senscritique", "senscritique");
    let request = request(&engine, &context("fr-FR", None));
    assert_eq!(request.url, "https://apollo.senscritique.com/");
    let body: serde_json::Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["variables"]["offset"], 16);
    assert_eq!(body["variables"]["query"], "linux");
    let results = parse(&engine, "senscritique/search.json");
    assert_eq!(results.len(), 16);
    assert_eq!(
        results[0].url,
        "https://www.senscritique.com/film/star_wars_episode_i_la_menace_fantome/423661"
    );
    assert_eq!(
        results[0].title,
        "Star Wars - Épisode I : La Menace fantôme (1999)"
    );
    assert!(results[0].content.contains("| Director(s): George Lucas |"));
    assert!(results[0].content.ends_with("Rating: 6.2/10 (75475 votes)"));
}

#[test]
fn goodreads() {
    let engine = named("goodreads", "goodreads");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.goodreads.com/search?q=linux&page=2"
    );
    let results = parse(&engine, "goodreads/search.html");
    assert_eq!(results.len(), 4);
    assert!(results[0]
        .url
        .starts_with("https://www.goodreads.com/book/show/44767458-dune?"));
    assert_eq!(results[0].title, "Dune (Dune, #1)");
    assert!(results[0].content.starts_with("4.29 avg rating"));
    assert!(results[0].thumbnail.is_some());
    assert_eq!(
        metadata(&results[0], "author").as_deref(),
        Some("Frank Herbert")
    );
    // several authors
    let authors = metadata(&results[1], "author").unwrap();
    assert!(authors.starts_with("Frank Herbert, "), "{authors}");
}

#[test]
fn photon() {
    let engine = named("photon", "photon");
    let request = request(&engine, &context("de-DE", None));
    assert_eq!(
        request.url,
        "https://photon.komoot.io/api/?q=linux&limit=10&lang=de"
    );
    assert_eq!(request.headers[0].0, "User-Agent");
    assert!(!url(&engine, "es-ES", None).contains("lang="));
    assert!(!url(&engine, "all", None).contains("lang="));

    let results = parse(&engine, "photon/search.json");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.url, "https://openstreetmap.org/node/30217208");
    assert_eq!(first.title, "Berlin Alexanderplatz");
    let ResultKind::Map(place) = &first.kind else {
        panic!("not a place: {:?}", first.kind);
    };
    assert_eq!(
        (place.latitude.as_str(), place.longitude.as_str()),
        ("52.5214574", "13.4110794")
    );
    assert_eq!(place.osm.as_ref().unwrap().kind, "node");
    assert!(place.geojson.is_some());
    // a railway has no address; the extent is the bounding box
    assert!(place.address.is_none());
    let ResultKind::Map(place) = &results[1].kind else {
        panic!("not a place");
    };
    assert_eq!(
        place.boundingbox,
        ["52.5201457", "52.5238113", "13.4103097", "13.4160801"]
    );
    // a hotel has one
    let hotel = results
        .iter()
        .find(|r| r.title.starts_with("Park Inn"))
        .unwrap();
    let ResultKind::Map(place) = &hotel.kind else {
        panic!("not a place");
    };
    assert_eq!(place.address.as_ref().unwrap().road, "Alexanderplatz");
}

#[test]
fn pdbe() {
    let engine = named("pdbe", "pdbe");
    let request = request(&engine, &context("de-DE", None));
    assert_eq!(request.url, "https://www.ebi.ac.uk/pdbe/search/pdb/select?");
    assert_eq!(request.body.as_deref(), Some("q=linux&wt=json"));

    // the unpublished entry is skipped
    let results = parse(&engine, "pdbe/search.json");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(first.url, "https://www.ebi.ac.uk/pdbe/entry/pdb/3a59");
    assert_eq!(
        first.title,
        "Structure of Hemoglobin from flightless bird (Struthio camelus)"
    );
    assert_eq!(
        first.content,
        "Structure of Hemoglobin from flightless bird (Struthio camelus) - \
         Jaimohan SM, Naresh MD, Mandal AB To be published (2009)"
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some(
            "https://www.ebi.ac.uk/pdbe/static/entry/3a59_deposited_chain_front_image-200x200.png"
        )
    );
    let obsolete = &results[4];
    assert_eq!(obsolete.title, "OLD HEMOGLOBIN (OBSOLETE)");
    assert!(obsolete.content.ends_with("/pdb/2xyz (2xyz)"));
    assert_eq!(obsolete.thumbnail, None);
    let engine = engine_with("name: pdbe\nengine: pdbe\nhide_obsolete: true");
    assert_eq!(parse(&engine, "pdbe/search.json").len(), 4);
}

#[test]
fn archlinux() {
    let engine = named("arch linux wiki", "archlinux");
    // a wiki of its own
    let german = request(&engine, &context("de-DE", None));
    assert_eq!(
        german.url,
        "https://wiki.archlinux.de/index.php?search=linux&title=Spezial%3ASuche&limit=20&offset=20&profile=default"
    );
    assert!(german.headers.is_empty());
    // the main wiki: the translated pages, with the SearXNG user agent
    let french = request(&engine, &context("fr-FR", None));
    assert_eq!(
        french.url,
        "https://wiki.archlinux.org/index.php?search=linux+%28Fran%C3%A7ais%29&title=Special%3ASearch\
         &limit=20&offset=20&profile=default"
    );
    assert_eq!(french.headers[0].0, "User-Agent");
    assert!(url(&engine, "all", None).contains("search=linux+%28English%29"));

    let ctx = context("de-DE", None);
    let results = engine
        .parse(&ctx, &fixture("archlinux/search.html"), "")
        .unwrap()
        .results;
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, "https://wiki.archlinux.de/title/Pacman");
    assert_eq!(results[0].title, "Pacman");
    assert!(results[0].content.starts_with("The pacman package manager"));
    // Anubis' proof of work
    let anubis = engine.parse(&ctx, &fixture("archlinux/anubis.html"), "");
    assert!(matches!(anubis, Err(EngineError::Captcha)));
}

#[test]
fn dictionaries() {
    let engine = named("jisho", "jisho");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://jisho.org/api/v1/search/words?keyword=linux"
    );
    let response = response(&engine, "jisho/search.json");
    assert_eq!(response.results.len(), 20);
    let first = &response.results[0];
    assert_eq!(first.url, "https://jisho.org/word/%E5%AE%B6");
    assert_eq!(first.title, "家 (いえ)");
    assert!(first
        .content
        .starts_with("house; residence; dwelling; home. family; household."));
    // the infobox of the first word
    assert_eq!(response.infoboxes.len(), 1);
    let infobox = &response.infoboxes[0];
    assert_eq!(infobox.id, "https://jisho.org/word/%E5%AE%B6");
    assert_eq!(infobox.content["label"], "家 (いえ)");
    assert_eq!(infobox.content["properties"][0]["name"], "Noun");

    let engine = named("duden", "duden");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://www.duden.de/suchen/dudenonline/linux?search_api_fulltext=&page=1"
    );
    let mut ctx = context("de-DE", None);
    ctx.pageno = 1;
    assert_eq!(
        request(&engine, &ctx).url,
        "https://www.duden.de/suchen/dudenonline/linux"
    );
    let results = parse(&engine, "duden/search.html");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, "https://www.duden.de/rechtschreibung/Haus");
    assert_eq!(results[0].title, "Haus");
    assert_eq!(results[0].content, "Substantiv, Neutrum");
    // without the soft hyphens
    assert_eq!(results[1].title, "Haus halten");
    // HTTP 404: no word
    assert!(engine.parse(&ctx, "", "").unwrap().results.is_empty());
}

#[test]
fn wttr() {
    let engine = named("wttr.in", "wttr");
    assert_eq!(
        url(&engine, "de-DE", None),
        "https://wttr.in/linux?format=j1&lang=de"
    );
    assert!(url(&engine, "all", None).ends_with("&lang=en"));
    let response = response(&engine, "wttr/berlin.json");
    assert!(response.results.is_empty());
    let weather = weather(&response);
    assert_eq!(weather.service, "wttr.in");
    let current = &weather.current;
    assert_eq!(current.location.name, "Berlin");
    assert_eq!(current.temperature.val, -1.0);
    assert_eq!(current.condition, "cloudy");
    assert_eq!(current.summary, "Berlin: -1 °C, cloudy");
    assert_eq!(current.wind_speed.as_ref().unwrap().unit, "km/h");
    assert_eq!(current.cloud_cover, Some(65));
    assert!(!weather.forecasts.is_empty());
    assert_eq!(
        weather.forecasts[0].datetime.as_deref(),
        Some("2026-12-06T00:00:00")
    );
    // HTTP 404: an unknown place
    let ctx = context("all", None);
    assert!(engine.parse(&ctx, "", "").unwrap().answers.is_empty());
}

#[test]
fn open_meteo() {
    let engine = named("openmeteo", "open_meteo");
    let place = open_meteo_place_of(&fixture("open_meteo/geocoding.json"));
    let ctx = context("de-DE", None);
    let url = engine.request(&ctx, &place).unwrap().url;
    assert!(
        url.starts_with(
            "https://api.open-meteo.com/v1/forecast?latitude=52.52437&longitude=13.41053\
         &timeformat=unixtime&timezone=auto&format=json&current=temperature_2m%2C"
        ),
        "{url}"
    );
    assert!(url.contains("&forecast_days=3&hourly="));
    // no place: no search
    assert_eq!(open_meteo_place_of(r#"{"generationtime_ms": 0.1}"#), "");
    assert!(engine.request(&ctx, "").is_none());

    let response = engine
        .parse(&ctx, &fixture("open_meteo/forecast.json"), &place)
        .unwrap();
    let weather = weather(&response);
    assert_eq!(weather.service, "Open-meteo");
    let current = &weather.current;
    assert_eq!(current.location.name, "Berlin");
    assert_eq!(current.location.country_code, "DE");
    assert_eq!(current.location.timezone, "Europe/Berlin");
    assert_eq!(current.temperature.val, -2.3);
    assert_eq!(current.condition, "fog");
    // the forecasts from now on, in the time of the place
    assert_eq!(
        weather.forecasts[0].datetime.as_deref(),
        Some("2026-12-06T04:00:00")
    );
    assert_eq!(response.answers[0].engine, "openmeteo");
}

#[test]
fn duckduckgo_weather() {
    let engine = named("duckduckgo weather", "duckduckgo_weather");
    let request = request(&engine, &context("de-DE", None));
    assert_eq!(
        request.url,
        "https://duckduckgo.com/js/spice/forecast/linux/de"
    );
    assert_eq!(
        request.headers,
        [("Cookie", "ad=de_DE; ah=de-de; l=de-de".to_string())]
    );
    let response = response(&engine, "duckduckgo_weather/berlin.js");
    let weather = weather(&response);
    assert_eq!(weather.service, "duckduckgo weather");
    let current = &weather.current;
    assert_eq!(current.location.name, "Berlin, Germany");
    assert_eq!(current.temperature.val, -1.58);
    assert_eq!(current.condition, "cloudy");
    assert_eq!(current.humidity.as_ref().unwrap().val, 96.0);
    assert_eq!(current.cloud_cover, Some(100));
    assert_eq!(
        weather.forecasts[0].datetime.as_deref(),
        Some("2026-12-06T02:00:00")
    );
    // an unknown place
    let ctx = context("all", None);
    let empty = engine.parse(&ctx, "ddg_spice_forecast();", "").unwrap();
    assert!(empty.answers.is_empty());
}
