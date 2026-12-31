//! The built-in engines, built by the factory from their settings, search
//! through a mocked HTTP client: the request they send (URL, key parameters
//! and headers) and the results they read from a saved answer
//! (`tests/fixtures/`; COVERAGE.md says which answers are live recordings).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sxn_core::engine::{EngineResponse, SearchContext};
use sxn_core::http::{HttpClient, MockRequest};
use sxn_core::model::{AnswerKind, ResultKind, SafeSearch, SearchResult, TimeRange};
use sxn_core::settings::{EngineSettings, Settings};
use sxn_engines::EngineRegistry;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// What a search sent and what it found.
struct Search {
    requests: Vec<MockRequest>,
    response: EngineResponse,
}

impl Search {
    fn url(&self, index: usize) -> &str {
        &self.requests[index].url
    }

    /// The first result; every result has a title and a link.
    fn first(&self) -> &SearchResult {
        let results = &self.response.results;
        for result in results {
            assert!(
                !result.title.is_empty() && result.url.starts_with("http"),
                "{result:?}"
            );
        }
        results
            .first()
            .unwrap_or_else(|| panic!("no results: {:?}", self.requests))
    }
}

/// The page 1 search of `query` in en-US.
fn context(query: &str) -> SearchContext {
    SearchContext {
        query: query.into(),
        pageno: 1,
        safesearch: SafeSearch::Moderate,
        time_range: None,
        language: "en-US".into(),
        locale: None,
        http: Arc::new(HttpClient::mocked(|_| (500, String::new()))),
        deadline: None,
        params: HashMap::new(),
        settings: Arc::new(EngineSettings::default()),
    }
}

/// Search with the engine `name` (more settings in `yaml`): each request is
/// answered by the fixture of the first route whose part is in its URL
/// (a fixture that is a number is that status without a body), else 404.
async fn search(name: &str, yaml: &str, ctx: SearchContext, routes: &[(&str, &str)]) -> Search {
    let engine_yaml = format!("name: {name}\n{yaml}");
    let settings = Settings::from_yaml(&format!(
        "use_default_settings: false\nengines:\n  - {}\n",
        engine_yaml.replace('\n', "\n    ")
    ))
    .unwrap();
    let registry = EngineRegistry::from_settings(&settings);
    let engine = registry
        .get(name)
        .unwrap_or_else(|| panic!("the factory did not build {name}"));
    let answers: Vec<(String, u16, String)> = routes
        .iter()
        .map(|(part, file)| match file.parse::<u16>() {
            Ok(status) => (part.to_string(), status, String::new()),
            Err(_) => (part.to_string(), 200, fixture(file)),
        })
        .collect();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let client = HttpClient::mocked(move |request| {
        seen.lock().unwrap().push(request.clone());
        let answer = answers.iter().find(|(part, ..)| request.url.contains(part));
        answer.map_or((404, String::new()), |(_, status, body)| {
            (*status, body.clone())
        })
    });
    let ctx = SearchContext {
        http: Arc::new(client),
        settings: Arc::new(serde_yaml::from_str(&engine_yaml).unwrap()),
        ..ctx
    };
    let response = engine.search(&ctx).await;
    let requests = requests.lock().unwrap().clone();
    let response = response.unwrap_or_else(|error| panic!("{name}: {error} {requests:#?}"));
    Search { requests, response }
}

fn metadata<'a>(result: &'a SearchResult, key: &str) -> Option<&'a str> {
    let metadata = result.metadata.as_ref()?;
    let (_, value) = metadata.iter().find(|(name, _)| name == key)?;
    Some(value)
}

// --- web search -----------------------------------------------------------

#[tokio::test]
async fn duckduckgo() {
    let search = search(
        "duckduckgo",
        "engine: duckduckgo",
        context("paris"),
        &[("html.duckduckgo.com/html", "duckduckgo/search.html")],
    )
    .await;
    let request = &search.requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.url, "https://html.duckduckgo.com/html/");
    assert_eq!(request.body, "q=paris&kl=us-en");
    assert_eq!(
        request.header("Referer"),
        Some("https://html.duckduckgo.com/")
    );
    assert_eq!(search.response.results.len(), 3);
    let first = search.first();
    assert_eq!(first.url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(first.title, "Paris - Wikipedia");
    assert!(first.content.contains("capital"), "{}", first.content);
}

#[tokio::test]
async fn duckduckgo_definitions() {
    let search = search(
        "ddg definitions",
        "engine: duckduckgo_definitions",
        context("paris"),
        &[("api.duckduckgo.com", "duckduckgo_definitions/paris.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://api.duckduckgo.com/?q=paris&format=json&no_html=1"
    );
    // a disambiguation: no abstract, the topics are suggestions
    assert!(search.response.results.is_empty());
    assert!(
        search
            .response
            .suggestions
            .iter()
            .any(|suggestion| suggestion.contains("Paris")),
        "{:?}",
        search.response.suggestions
    );

    // an article: its abstract is the answer, the official website a result
    let search = self::search(
        "ddg definitions",
        "engine: duckduckgo_definitions",
        context("github"),
        &[("api.duckduckgo.com", "duckduckgo_definitions/github.json")],
    )
    .await;
    let answer = &search.response.answers[0];
    assert!(answer
        .answer
        .starts_with("GitHub is a proprietary developer platform"));
    assert_eq!(
        answer.url.as_deref(),
        Some("https://en.wikipedia.org/wiki/GitHub")
    );
    let site = search.first();
    assert_eq!(
        (site.url.as_str(), site.title.as_str()),
        ("https://github.com/", "GitHub")
    );
    assert!(!site.content.is_empty());
}

#[tokio::test]
async fn google() {
    let search = search(
        "google",
        "engine: google",
        context("paris"),
        &[("www.google.com/search", "google/search.html")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://www.google.com/search?q=paris&num=20"),
        "{url}"
    );
    assert!(url.contains("hl=en"), "{url}");
    // upstream pops the Accept-Language header
    assert_eq!(search.requests[0].header("Accept-Language"), None);
    let results = &search.response.results;
    assert_eq!(results.len(), 2, "{results:#?}");
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(results[0].content.starts_with("Paris is the capital"));
    // the redirect is unwrapped
    assert_eq!(results[1].url, "https://www.britannica.com/place/Paris");
}

#[tokio::test]
async fn bing() {
    let search = search(
        "bing",
        "engine: bing",
        context("paris"),
        &[("www.bing.com/search", "bing/search.html")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://www.bing.com/search?q=paris&count=20&first=1"),
        "{url}"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    // the click-tracking link is decoded
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(!results[0].content.is_empty());
    assert_eq!(results[2].url, "https://www.britannica.com/place/Paris");
}

#[tokio::test]
async fn brave() {
    let ctx = SearchContext {
        pageno: 2,
        time_range: Some(TimeRange::Week),
        ..context("paris")
    };
    let live = search(
        "brave",
        "engine: brave\nbrave_category: search",
        ctx,
        &[("search.brave.com/search", "brave/web.html")],
    )
    .await;
    assert_eq!(
        live.url(0),
        "https://search.brave.com/search?q=paris&source=web&offset=1&tf=pw"
    );
    let cookie = live.requests[0].header("Cookie").unwrap();
    assert!(
        cookie.starts_with("safesearch=moderate; country=us; "),
        "{cookie}"
    );
    assert!(cookie.contains("ui_lang=en-us"), "{cookie}");
    // the live page cloaks its links (`/go/v1/...`): no result, the reason
    // brave is off in the deploy
    assert!(live.response.results.is_empty());

    let direct = search(
        "brave",
        "engine: brave",
        context("paris"),
        &[("search.brave.com/search", "brave/web_direct.html")],
    )
    .await;
    let results = &direct.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(results[0].content.starts_with("Paris is the capital"));
}

#[tokio::test]
async fn brave_images() {
    let search = search(
        "brave.images",
        "engine: brave\nbrave_category: images\nsafesearch: true",
        SearchContext {
            safesearch: SafeSearch::Strict,
            ..context("paris")
        },
        &[("search.brave.com/images", "brave/images.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://search.brave.com/images?q=paris&source=web"
    );
    let cookie = search.requests[0].header("Cookie").unwrap();
    assert!(cookie.starts_with("safesearch=strict; "), "{cookie}");
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://stock.adobe.com/search?k=paris");
    assert!(
        first.title.starts_with("Skyline of Paris"),
        "{}",
        first.title
    );
    assert_eq!(first.category, "images");
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://t4.ftcdn.net/jpg/02/14/74/11/360_F_214741146_jApjeGkU3GSPSpLhzyMsupP7frpAh1XH.jpg")
    );
    assert!(first
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://imgs.search.brave.com/"));
    let ResultKind::Image(image) = &first.kind else {
        panic!("not an image: {first:?}");
    };
    assert_eq!(image.source, "stock.adobe.com");
    assert!(image.resolution.contains(" x "), "{}", image.resolution);
    // a value of the IIFE's arguments (`url:n`) is resolved
    assert!(results.iter().all(|result| result
        .img_src
        .as_deref()
        .is_some_and(|src| src.starts_with("http"))));
}

#[tokio::test]
async fn brave_videos() {
    let search = search(
        "brave.videos",
        "engine: brave\nbrave_category: videos",
        context("paris"),
        &[("search.brave.com/videos", "brave/videos.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://search.brave.com/videos?q=paris&source=web"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://www.youtube.com/watch?v=ZZWf9EVYqEA");
    assert_eq!(first.title, "What Happened to Paris?! … - YouTube");
    assert!(first.content.starts_with("We made it back to Paris"));
    assert_eq!(first.category, "videos");
    assert_eq!(first.published_date.as_deref(), Some("2026-11-13T14:00:17"));
    let ResultKind::Video(video) = &first.kind else {
        panic!("not a video: {first:?}");
    };
    assert_eq!(video.length, "30:02");
    assert_eq!(video.author, "Two Mad Explorers");
}

#[tokio::test]
async fn brave_news() {
    let search = search(
        "brave.news",
        "engine: brave\nbrave_category: news",
        context("paris"),
        &[("search.brave.com/news", "brave/news.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://search.brave.com/news?q=paris&source=web"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.amny.com/entertainment/emily-in-paris-cast-the-paley-museum/"
    );
    assert!(first.title.starts_with("Au revoir"), "{}", first.title);
    assert!(first.content.starts_with("It was a bittersweet evening"));
    assert_eq!(first.category, "news");
    // "12 hours ago" is no date (upstream: dateutil fails too)
    assert_eq!(first.published_date, None);
    assert!(first.thumbnail.is_some());
}

#[tokio::test]
async fn startpage() {
    let search = search(
        "startpage",
        "engine: startpage",
        context("paris"),
        &[("startpage.com/sp/search", "startpage/search.html")],
    )
    .await;
    let request = &search.requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.url, "https://www.startpage.com/sp/search");
    assert!(
        request.body.starts_with("query=paris&cat=web"),
        "{}",
        request.body
    );
    assert!(request
        .header("Cookie")
        .unwrap()
        .starts_with("preferences=language"));
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(results[0].content.starts_with("Paris is the capital"));
}

#[tokio::test]
async fn mojeek() {
    let ctx = SearchContext {
        pageno: 2,
        ..context("paris")
    };
    let search = search(
        "mojeek",
        "engine: mojeek",
        ctx,
        &[("www.mojeek.com/search", "mojeek/search.html")],
    )
    .await;
    assert_eq!(search.url(0), "https://www.mojeek.com/search?q=paris&s=10");
    assert!(search.requests[0].header("Cookie").is_some());
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert_eq!(
        results[0].content,
        "Paris is the capital and largest city of France."
    );
}

#[tokio::test]
async fn wikipedia() {
    let search = search(
        "wikipedia",
        "engine: wikipedia",
        context("paris"),
        &[
            ("/w/api.php", "wikipedia/search.json"),
            ("/api/rest_v1/page/summary/", "wikipedia/summary.json"),
        ],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch=paris&format=json&srlimit=20&origin=*"
    );
    // upstream: a query in lower case asks the summary of its title case
    assert_eq!(
        search.url(1),
        "https://en.wikipedia.org/api/rest_v1/page/summary/Paris"
    );
    // Wikimedia wants the identifying User-Agent
    assert!(search.requests[1]
        .header("User-Agent")
        .unwrap()
        .contains("searx"));
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris");
    assert!(results[0].content.starts_with("Paris is the capital"));
    // the panel: title, summary, image, article link
    let [infobox] = &search.response.infoboxes[..] else {
        panic!("{:?}", search.response.infoboxes);
    };
    assert_eq!(infobox.id, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(infobox.engine, "wikipedia");
    assert_eq!(infobox.content["label"], "Paris");
    assert_eq!(
        infobox.content["description"],
        "Capital and largest city of France"
    );
    assert!(infobox.content["abstract"]
        .as_str()
        .unwrap()
        .starts_with("Paris is the capital"));
    assert!(infobox.content["image"]
        .as_str()
        .unwrap()
        .contains("La_Tour_Eiffel"));
    assert_eq!(infobox.urls[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(infobox.urls[0].title.as_deref(), Some("Wikipedia"));
}

#[tokio::test]
async fn wikipedia_without_a_page_has_no_panel() {
    let search = search(
        "wikipedia",
        "engine: wikipedia",
        context("how to cook pasta"),
        &[
            ("/w/api.php", "wikipedia/search.json"),
            ("/api/rest_v1/page/summary/", "404"),
        ],
    )
    .await;
    assert_eq!(
        search.url(1),
        "https://en.wikipedia.org/api/rest_v1/page/summary/How%20To%20Cook%20Pasta"
    );
    assert_eq!(search.response.results.len(), 3);
    assert!(search.response.infoboxes.is_empty());
}

#[tokio::test]
async fn wikipedia_preserves_results_when_the_summary_has_no_time_left() {
    let search = search(
        "wikipedia",
        "engine: wikipedia",
        SearchContext {
            deadline: Some(tokio::time::Instant::now()),
            ..context("paris")
        },
        &[("/w/api.php", "wikipedia/search.json")],
    )
    .await;
    assert_eq!(search.response.results.len(), 3);
    assert!(search.response.infoboxes.is_empty());
    assert_eq!(search.requests.len(), 1);
}

#[tokio::test]
async fn wikidata() {
    let search = search(
        "wikidata",
        "engine: wikidata",
        context("paris"),
        &[
            ("action=wbsearchentities", "wikidata/search.json"),
            ("ids=Q142", "wikidata/labels.json"),
            ("action=wbgetentities", "wikidata/entities.json"),
        ],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://www.wikidata.org/w/api.php?action=wbsearchentities&format=json&language=en&uselang=en&type=item&limit=3&search=paris"
    );
    assert!(
        search.url(1).ends_with("&ids=Q90|Q483020|Q830149"),
        "{}",
        search.url(1)
    );
    // the sitelinks name the article, the id of the panel
    assert!(search
        .url(1)
        .contains("&props=labels|descriptions|claims|sitelinks&"));
    assert!(search.requests[0]
        .header("User-Agent")
        .unwrap()
        .contains("searx"));
    assert!(search.response.results.is_empty());
    let [infobox] = &search.response.infoboxes[..] else {
        panic!("{:?}", search.response.infoboxes);
    };
    // the id is the article: the panel of the wikipedia engine merges into it
    assert_eq!(infobox.id, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(infobox.content["label"], "Paris");
    assert_eq!(
        infobox.content["description"],
        "capital and most populous city in France"
    );
    assert!(infobox.content["image"]
        .as_str()
        .unwrap()
        .starts_with("https://commons.wikimedia.org/wiki/Special:FilePath/La_Tour_Eiffel"));
    let properties = infobox.content["properties"].as_array().unwrap();
    let property = |name: &str| {
        let found = properties.iter().find(|property| property["name"] == name);
        found.map(|property| property["value"].clone())
    };
    assert_eq!(
        property("official website").unwrap(),
        "https://www.paris.fr/"
    );
    // the label of the referenced entity, not its id
    assert_eq!(property("country").unwrap(), "France");
    assert_eq!(infobox.urls[0].url, "https://www.wikidata.org/wiki/Q90");
}

#[tokio::test]
async fn wiby() {
    let search = search(
        "wiby",
        "engine: wiby",
        context("paris"),
        &[("wiby.me/json", "wiby/search.json")],
    )
    .await;
    assert_eq!(search.url(0), "https://wiby.me/json/?q=paris&p=1");
    let first = search.first();
    assert_eq!(first.url, "https://www.aparisguide.com/latin-quarter/");
    assert_eq!(
        first.title,
        "A Paris Guide: The Latin Quarter and St Michel"
    );
    assert!(!first.content.is_empty());
}

#[tokio::test]
async fn searxng_instances() {
    let search = search(
        "public instances",
        "engine: searxng instances",
        context("paris"),
        &[
            (
                "searx.space/data/instances.json",
                "searx_space/instances.json",
            ),
            ("baresearch.org/search", "searx_space/search.json"),
        ],
    )
    .await;
    assert_eq!(search.url(0), "https://searx.space/data/instances.json");
    // the fastest instance first; the one with an error is left out
    assert_eq!(
        search.url(1),
        "https://baresearch.org/search?q=paris&format=json"
    );
    let first = search.first();
    assert_eq!(first.url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(first.title, "Paris - Wikipedia");
    assert_eq!(first.engine, "wikipedia");
}

#[tokio::test]
async fn mwmbl() {
    let search = search(
        "mwmbl",
        "engine: mwmbl",
        context("paris"),
        &[("api.mwmbl.org", "mwmbl/search.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://api.mwmbl.org/api/v1/search/?s=paris&skip=0"
    );
    let first = search.first();
    assert_eq!(first.url, "http://www.paris.fr");
    assert_eq!(first.title, "Paris.fr, site officiel de la Ville de Paris");
    assert_eq!(search.response.results.len(), 3);
}

#[tokio::test]
async fn right_dao() {
    let search = search(
        "right dao",
        "engine: right_dao",
        context("paris"),
        &[("rightdao.com/search", "rightdao/search.html")],
    )
    .await;
    assert_eq!(search.url(0), "https://rightdao.com/search?q=paris");
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    assert_eq!(
        results[0].url,
        "https://en.wikipedia.org/wiki/Paris:_The_Song_of_a_Great_City"
    );
    assert!(!results[0].title.is_empty());
}

#[tokio::test]
async fn marginalia() {
    let search = search(
        "marginalia",
        "engine: marginalia",
        context("paris"),
        &[("search.marginalia.nu", "marginalia/search.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://search.marginalia.nu/search?query=paris"
    );
    let results = &search.response.results;
    // its own links are no results
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://www.paris.fr/");
    assert_eq!(results[0].title, "Paris.fr");
}

#[tokio::test]
async fn seznam() {
    let search = search(
        "seznam",
        "engine: seznam",
        context("paris"),
        &[("search.seznam.cz", "seznam/search.html")],
    )
    .await;
    assert_eq!(search.url(0), "https://search.seznam.cz/?q=paris&count=20");
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, "https://www.parys.cz/");
    assert!(!results[0].title.is_empty());
}

#[tokio::test]
async fn ecosia() {
    let ctx = SearchContext {
        time_range: Some(TimeRange::Month),
        ..context("paris")
    };
    let search = search(
        "ecosia",
        "engine: ecosia",
        ctx,
        &[("www.ecosia.org/search", "ecosia/search.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://www.ecosia.org/search?q=paris&time=month"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(results[0].content.starts_with("Paris is the capital"));
}

#[tokio::test]
async fn yahoo() {
    let ctx = SearchContext {
        pageno: 2,
        time_range: Some(TimeRange::Day),
        ..context("paris")
    };
    let search = search(
        "yahoo",
        "engine: yahoo",
        ctx,
        &[("/search?p=paris", "yahoo/search.html")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://search.yahoo.com/search?p=paris&ei=UTF-8"),
        "{url}"
    );
    assert!(url.ends_with("&btf=d&b=11"), "{url}");
    assert!(search.requests[0].header("Cookie").is_some());
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    // the redirect is decoded, the title is the aria-label
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(results[0].content.starts_with("Paris is the capital"));
    assert_eq!(
        search.response.suggestions,
        ["paris france", "paris hilton"]
    );
}

#[tokio::test]
async fn presearch() {
    let search = search(
        "presearch",
        "engine: presearch",
        context("paris"),
        &[("presearch.com/search", "presearch/search.html")],
    )
    .await;
    assert_eq!(search.url(0), "https://presearch.com/search?q=paris&page=1");
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert!(results[0].content.starts_with("Paris is the capital"));
}

#[tokio::test]
async fn qwant() {
    let search = search(
        "qwant",
        "engine: qwant\nqwant_categ: web",
        context("paris"),
        &[("api.qwant.com/v3/search/web", "qwant/web.json")],
    )
    .await;
    let request = &search.requests[0];
    assert_eq!(
        request.url,
        "https://api.qwant.com/v3/search/web?t=web&q=paris&count=10&locale=en_US&offset=0&tgp=1&device=desktop&safesearch=1"
    );
    assert_eq!(request.header("Origin"), Some("https://www.qwant.com"));
    // the ads and the other rows are left out
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Paris");
    assert_eq!(results[0].title, "Paris - Wikipedia");
    assert_eq!(results[0].engine, "qwant");
}

#[tokio::test]
async fn demo_engines_answer_offline() {
    let search_results = search("demo", "engine: demo_results", context("paris"), &[]).await;
    assert!(search_results.requests.is_empty());
    assert_eq!(search_results.first().title, "result for paris");
    let offline = search("offline", "engine: demo_offline", context("paris"), &[]).await;
    assert!(offline.requests.is_empty());
    assert_eq!(offline.response.answers[0].answer, "demo answer for paris");
}

// --- the generic engines (upstream's configurations) ------------------------

#[tokio::test]
async fn json_engine() {
    let search = search(
        "mankier",
        "engine: json_engine
search_url: https://www.mankier.com/api/v2/mans/?q={query}
results_query: results
url_query: url
title_query: name
content_query: description
categories: it",
        context("grep"),
        &[("www.mankier.com", "mankier.json")],
    )
    .await;
    assert_eq!(search.url(0), "https://www.mankier.com/api/v2/mans/?q=grep");
    let first = search.first();
    assert_eq!(first.url, "https://www.mankier.com/1/grep");
    assert_eq!(first.title, "grep");
    assert_eq!(first.content, "print lines that match patterns");
    assert_eq!(first.category, "it");
}

#[tokio::test]
async fn xpath() {
    let search = search(
        "pub.dev",
        r#"engine: xpath
search_url: https://pub.dev/packages?q={query}&page={pageno}
paging: true
results_xpath: //div[contains(@class,"packages-item")]
url_xpath: ./div/h3/a/@href
title_xpath: ./div/h3/a
content_xpath: ./div/div/div[contains(@class,"packages-description")]/span
first_page_num: 1"#,
        SearchContext {
            pageno: 2,
            ..context("http")
        },
        &[("pub.dev/packages", "pubdev.html")],
    )
    .await;
    assert_eq!(search.url(0), "https://pub.dev/packages?q=http&page=2");
    let first = search.first();
    // a relative link joined with the search URL
    assert_eq!(first.url, "https://pub.dev/packages/http");
    assert_eq!(first.title, "http");
    assert_eq!(
        first.content,
        "A composable, multi-platform, Future-based API for HTTP requests."
    );
}

// --- images, news, videos ---------------------------------------------------

#[tokio::test]
async fn duckduckgo_images() {
    let search = search(
        "duckduckgo images",
        "engine: duckduckgo_extra\nddg_category: images",
        context("paris"),
        &[
            ("duckduckgo.com/?q=", "duckduckgo_extra/vqd.html"),
            ("duckduckgo.com/i.js", "duckduckgo_extra/images.json"),
        ],
    )
    .await;
    assert!(search.url(0).starts_with("https://duckduckgo.com/?q=paris"));
    let url = search.url(1);
    assert!(
        url.starts_with("https://duckduckgo.com/i.js?l=us-en&o=json&q=paris&vqd=4-"),
        "{url}"
    );
    let first = search.first();
    assert_eq!(
        first.url,
        "https://thewanderlane.wordpress.com/2026/12/10/best-places-paris-first-timers/"
    );
    assert!(first.title.starts_with("Best Places to Visit in Paris"));
    assert_eq!(first.category, "images");
    assert!(first.img_src.as_deref().unwrap().ends_with(".jpg"));
    let ResultKind::Image(image) = &first.kind else {
        panic!("not an image");
    };
    assert_eq!(image.resolution, "1200 x 900");
}

#[tokio::test]
async fn duckduckgo_news() {
    let search = search(
        "duckduckgo news",
        "engine: duckduckgo_extra\nddg_category: news",
        context("paris"),
        &[
            ("duckduckgo.com/?q=", "duckduckgo_extra/vqd.html"),
            ("duckduckgo.com/news.js", "duckduckgo_extra/news.json"),
        ],
    )
    .await;
    assert!(search
        .url(1)
        .starts_with("https://duckduckgo.com/news.js?l=us-en&o=json&q=paris&vqd=4-"));
    let first = search.first();
    assert!(first.url.starts_with("https://www.nytimes.com/athletic/"));
    assert!(first.title.starts_with("PSG and Paris FC"));
    // the <b> of the excerpt is gone
    assert!(
        first.content.contains("PSG and Paris FC"),
        "{}",
        first.content
    );
    assert_eq!(first.category, "news");
    assert_eq!(
        first.published_date.as_deref(),
        Some("2026-12-11 23:59:00 UTC")
    );
    assert_eq!(metadata(first, "source"), Some("The New York Times"));
}

#[tokio::test]
async fn duckduckgo_videos() {
    let search = search(
        "duckduckgo videos",
        "engine: duckduckgo_extra\nddg_category: videos",
        context("paris"),
        &[
            ("duckduckgo.com/?q=", "duckduckgo_extra/vqd.html"),
            ("duckduckgo.com/v.js", "duckduckgo_extra/videos.json"),
        ],
    )
    .await;
    assert!(search
        .url(1)
        .starts_with("https://duckduckgo.com/v.js?l=us-en&o=json&q=paris&vqd=4-"));
    let first = search.first();
    assert!(
        first
            .url
            .starts_with("https://www.youtube.com/watch?v=uPQOKJDIRw0"),
        "{}",
        first.url
    );
    assert!(first.title.starts_with("22 November 2026 PARIS"));
    assert_eq!(first.category, "videos");
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://www.youtube.com/embed/uPQOKJDIRw0?autoplay=1")
    );
    let ResultKind::Video(video) = &first.kind else {
        panic!("not a video");
    };
    assert_eq!(video.length, "50:27");
    assert_eq!(video.author, "POSH TRAVELLER");
}

#[tokio::test]
async fn google_images() {
    let search = search(
        "google images",
        "engine: google_images",
        context("paris"),
        &[("www.google.com/search", "google_images/search.html")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://www.google.com/search?q=paris&tbm=isch"),
        "{url}"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://en.wikipedia.org/wiki/Eiffel_Tower");
    assert_eq!(results[0].title, "Eiffel Tower - Wikipedia");
    assert_eq!(results[0].category, "images");
    assert_eq!(
        results[0].img_src.as_deref(),
        Some("https://encrypted-tbn0.gstatic.com/images?q=tbn:eiffel")
    );
    assert_eq!(
        results[1].title,
        "Paris | History, Map, Population | Britannica"
    );
}

#[tokio::test]
async fn bing_images() {
    let search = search(
        "bing images",
        "engine: bing_images",
        context("paris"),
        &[("www.bing.com/images/search", "bing_images/search.html")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://www.bing.com/images/search?q=paris&first=1&count=35"),
        "{url}"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://wallpaperaccess.com/4k-paris");
    assert!(
        first.title.starts_with("4K Paris Wallpapers"),
        "{}",
        first.title
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://wallpaperaccess.com/full/1192224.jpg")
    );
    assert!(first
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://ts2.mm.bing.net/"));
    assert!(matches!(first.kind, ResultKind::Image(_)));
}

#[tokio::test]
async fn google_news() {
    let ctx = SearchContext {
        time_range: Some(TimeRange::Week),
        ..context("paris")
    };
    let search = search(
        "google news",
        "engine: google_news",
        ctx,
        &[("news.google.com/rss/search", "google_news/search.rss")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://news.google.com/rss/search?q=paris&hl=en-US"),
        "{url}"
    );
    assert!(url.contains("&gl=US&ceid=US%3Aen"), "{url}");
    assert!(url.ends_with("&when=7d"), "{url}");
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert!(first
        .url
        .starts_with("https://news.google.com/rss/articles/"));
    assert!(!first.title.is_empty());
    // the publisher is metadata, not the end of the title
    assert!(metadata(first, "source").is_some(), "{first:?}");
    assert!(first.published_date.is_some());
}

#[tokio::test]
async fn bing_news() {
    let search = search(
        "bing news",
        "engine: bing_news",
        context("paris"),
        &[("www.bing.com/news/search", "bing_news/search.html")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://www.bing.com/news/search?q=paris&qft=sortbydate%3d%221%22"),
        "{url}"
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    assert_eq!(
        results[0].url,
        "https://mashable.com/entertainment/psg-paris-fc-ligue-1-2026-live-stream-for-free"
    );
    assert_eq!(
        results[0].title,
        "How to watch PSG vs. Paris FC online for free"
    );
    assert!(
        results[0].content.starts_with("Ligue 1 is back"),
        "{}",
        results[0].content
    );
    assert_eq!(results[0].category, "news");
}

#[tokio::test]
async fn youtube() {
    let search = search(
        "youtube",
        "engine: youtube_noapi",
        context("paris"),
        &[("www.youtube.com/results", "youtube/search.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://www.youtube.com/results?search_query=paris&page=1"
    );
    assert_eq!(search.requests[0].header("Cookie"), Some("CONSENT=YES+"));
    assert_eq!(
        search.response.engine_data["next_page_token"],
        "next+page/token="
    );
    let results = &search.response.results;
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert!(first.url.starts_with("https://www.youtube.com/watch?v="));
    assert!(!first.title.is_empty());
    assert!(first
        .iframe_src
        .as_deref()
        .unwrap()
        .starts_with("https://www.youtube.com/embed/"));
    let ResultKind::Video(video) = &first.kind else {
        panic!("not a video");
    };
    assert!(
        !video.length.is_empty() && !video.author.is_empty(),
        "{video:?}"
    );
}

#[tokio::test]
async fn youtube_continues_the_previous_page() {
    let mut ctx = context("paris");
    ctx.pageno = 2;
    ctx.params
        .insert("next_page_token".into(), "next+page/token=".into());
    let search = search(
        "youtube",
        "engine: youtube_noapi",
        ctx,
        &[("www.youtube.com/youtubei/v1/search", "youtube/next.json")],
    )
    .await;
    assert_eq!(search.requests[0].method, "POST");
    assert_eq!(search.url(0), "https://www.youtube.com/youtubei/v1/search");
    let body: serde_json::Value = serde_json::from_str(&search.requests[0].body).unwrap();
    assert_eq!(body["continuation"], "next+page/token=");
    assert_eq!(search.first().title, "Second page video");
    assert_eq!(
        search.response.engine_data["next_page_token"],
        "third-page-token"
    );
}

#[tokio::test]
async fn youtube_numbered_pages_keep_the_time_range() {
    let mut ctx = context("paris");
    ctx.pageno = 3;
    ctx.time_range = Some(TimeRange::Week);
    let search = search(
        "youtube",
        "engine: youtube_noapi",
        ctx,
        &[("www.youtube.com/results", "youtube/search.html")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://www.youtube.com/results?search_query=paris&page=3&sp=EgIIAw%253D%253D"
    );
}

#[tokio::test]
async fn openverse() {
    let search = search(
        "openverse",
        "engine: openverse",
        context("paris"),
        &[("api.openverse.org", "openverse/search.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://api.openverse.org/v1/images/?q=paris&page_size=20"
    );
    let first = search.first();
    assert_eq!(
        first.url,
        "https://www.flickr.com/photos/75487768@N04/9115792334"
    );
    assert_eq!(first.title, "Paris");
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://live.staticflickr.com/5325/9115792334_5985249724_b.jpg")
    );
    assert!(matches!(first.kind, ResultKind::Image(_)));
}

#[tokio::test]
async fn wikicommons() {
    let search = search(
        "wikicommons.images",
        "engine: wikicommons\nwc_search_type: image",
        context("paris"),
        &[("commons.wikimedia.org/w/api.php", "commons.json")],
    )
    .await;
    let url = search.url(0);
    assert!(
        url.starts_with("https://commons.wikimedia.org/w/api.php?action=query"),
        "{url}"
    );
    assert!(
        url.contains("filetype%3Abitmap") || url.contains("filetype%3A"),
        "{url}"
    );
    let first = search.first();
    assert!(first
        .url
        .starts_with("https://commons.wikimedia.org/wiki/File:"));
    assert!(!first.title.is_empty());
}

// --- science, packages, reference -----------------------------------------

#[tokio::test]
async fn arxiv() {
    let search = search(
        "arxiv",
        "engine: arxiv",
        context("graphene"),
        &[("export.arxiv.org", "arxiv.xml")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://export.arxiv.org/api/query?search_query=all:graphene&start=0&max_results=20"
    );
    assert_eq!(search.first().url, "https://arxiv.org/abs/1404.5231v1");
    assert!(search
        .first()
        .title
        .starts_with("Opening of a Gap in Graphene"));
    assert!(!search.first().content.is_empty());
    assert!(matches!(search.first().kind, ResultKind::Paper(_)));
}

#[tokio::test]
async fn crossref() {
    let search = search(
        "crossref",
        "engine: crossref",
        context("graphene"),
        &[("api.crossref.org", "crossref.json")],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://api.crossref.org/works?query=graphene&rows=20&offset=0"));
    assert_eq!(
        search.first().url,
        "https://doi.org/10.1016/b978-0-323-90937-2.00013-7"
    );
}

#[tokio::test]
async fn semantic_scholar() {
    let search = search(
        "semantic scholar",
        "engine: semantic_scholar",
        context("graphene"),
        &[("api.semanticscholar.org", "semantic_scholar.json")],
    )
    .await;
    assert!(search.url(0).starts_with(
        "https://api.semanticscholar.org/graph/v1/paper/search?query=graphene&limit=20&offset=0"
    ));
    let ResultKind::Paper(paper) = &search.first().kind else {
        panic!("not a paper");
    };
    assert_eq!(paper.doi, "10.1126/science.1102896");
}

#[tokio::test]
async fn google_scholar() {
    let search = search(
        "google scholar",
        "engine: google_scholar",
        context("graphene"),
        &[("scholar.google.com", "google_scholar.html")],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://scholar.google.com/scholar?q=graphene"));
    assert_eq!(
        search.first().url,
        "https://www.nature.com/articles/nmat1849"
    );
    assert_eq!(search.first().title, "The rise of graphene");
}

#[tokio::test]
async fn openalex() {
    let search = search(
        "openalex",
        "engine: openalex",
        context("graphene"),
        &[("api.openalex.org", "openalex.json")],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://api.openalex.org/works?search=graphene&per-page=20"));
    assert!(matches!(search.first().kind, ResultKind::Paper(_)));
    assert_eq!(
        search.first().title,
        "Raman Spectrum of Graphene and Graphene Layers"
    );
    assert!(search.first().url.starts_with("https://"));
}

#[tokio::test]
async fn pubmed() {
    let search = search(
        "pubmed",
        "engine: pubmed",
        context("graphene"),
        &[
            ("esearch.fcgi", "pubmed/esearch.json"),
            ("esummary.fcgi", "pubmed_esummary.json"),
        ],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi?db=pubmed&term=graphene&retmax=20&retmode=json"
    );
    assert_eq!(
        search.url(1),
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi?db=pubmed&id=43138543,43137588&retmode=json"
    );
    assert_eq!(
        search.first().url,
        "https://pubmed.ncbi.nlm.nih.gov/43138543/"
    );
    assert_eq!(search.first().engine, "pubmed");
}

#[tokio::test]
async fn europepmc() {
    let search = search(
        "europepmc",
        "engine: europepmc",
        context("graphene"),
        &[("www.ebi.ac.uk/europepmc", "europepmc.json")],
    )
    .await;
    assert!(search.url(0).starts_with(
        "https://www.ebi.ac.uk/europepmc/webservices/rest/search?query=graphene&format=json"
    ));
    assert!(matches!(search.first().kind, ResultKind::Paper(_)));
}

#[tokio::test]
async fn package_registries() {
    for (name, module, file, url) in [
        (
            "crates.io",
            "crates",
            "crates.json",
            "https://crates.io/api/v1/crates?q=serde&per_page=20",
        ),
        (
            "docker hub",
            "docker_hub",
            "dockerhub.json",
            "https://hub.docker.com/v2/search/repositories/?query=serde&page_size=20",
        ),
        (
            "packagist",
            "packagist",
            "packagist.json",
            "https://packagist.org/search.json?q=serde&per_page=20&page=1",
        ),
        (
            "rubygems",
            "rubygems",
            "rubygems.json",
            "https://rubygems.org/api/v1/search.json?query=serde&page=1",
        ),
        (
            "nuget",
            "nuget",
            "nuget.json",
            "https://azuresearch-usnc.nuget.org/query?q=serde&take=20",
        ),
        (
            "hex",
            "hex",
            "hex.json",
            "https://hex.pm/api/packages?search=serde&sort=recent_downloads",
        ),
        (
            "maven",
            "maven",
            "maven.json",
            "https://search.maven.org/solrsearch/select?q=serde&rows=20&wt=json",
        ),
    ] {
        let search = search(
            name,
            &format!("engine: {module}"),
            context("serde"),
            &[("", file)],
        )
        .await;
        assert_eq!(search.url(0), url, "{name}");
        let first = search.first();
        assert!(first.url.starts_with("https://"), "{name}: {first:?}");
        assert!(!first.title.is_empty(), "{name}");
        assert!(
            matches!(first.kind, ResultKind::Package(_)),
            "{name}: {first:?}"
        );
    }
}

#[tokio::test]
async fn github() {
    let search = search(
        "github",
        "engine: github",
        context("serde"),
        &[("api.github.com", "github.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://api.github.com/search/repositories?q=serde&per_page=20&page=1"
    );
    assert!(search.first().url.starts_with("https://github.com/"));
    assert!(matches!(search.first().kind, ResultKind::Package(_)));
    assert_eq!(search.first().title, "serde-rs/serde");
    assert_eq!(
        search.first().content,
        "Rust / Serialization framework for Rust"
    );
}

#[tokio::test]
async fn stackexchange() {
    let search = search(
        "stackoverflow",
        "engine: stackexchange\napi_site: stackoverflow",
        context("rust borrow"),
        &[("api.stackexchange.com", "stackexchange/search.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://api.stackexchange.com/2.3/search/advanced?site=stackoverflow&q=rust%20borrow&pagesize=20&page=1&order=desc&sort=relevance"
    );
    let first = search.first();
    assert_eq!(
        first.url,
        "https://stackoverflow.com/questions/80022627/programming-language-that-suits-me-as-a-skilled-hobbyist-programmer"
    );
    assert!(first
        .title
        .starts_with("Programming language that suits me"));
    assert_eq!(first.content, "advice, programming-languages");
    assert_eq!(metadata(first, "score"), Some("-7"));
}

#[tokio::test]
async fn reddit() {
    let search = search(
        "reddit",
        "engine: reddit",
        context("rust"),
        &[("www.reddit.com/search.json", "reddit/search.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://www.reddit.com/search.json?q=rust&limit=20&sort=relevance"
    );
    let first = search.first();
    assert_eq!(
        first.url,
        "https://www.reddit.com/r/rust/comments/abc123/why_the_borrow_checker_rejects_this/"
    );
    assert_eq!(first.title, "Why the borrow checker rejects this");
    assert_eq!(
        first.content,
        "I have a mutable reference and a shared one."
    );
    assert_eq!(metadata(first, "comments"), Some("17"));
}

#[tokio::test]
async fn hackernews() {
    let search = search(
        "hackernews",
        "engine: hackernews",
        context("rust"),
        &[("hn.algolia.com", "hackernews/search.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://hn.algolia.com/api/v1/search?query=rust&hitsPerPage=20&page=0"
    );
    let first = search.first();
    assert_eq!(
        first.url,
        "https://blog.discordapp.com/why-discord-is-switching-from-go-to-rust-a190bbca2b1f"
    );
    assert_eq!(first.title, "Why Discord is switching from Go to Rust");
}

#[tokio::test]
async fn openlibrary() {
    let search = search(
        "openlibrary",
        "engine: openlibrary",
        context("dune"),
        &[("openlibrary.org/search.json", "openlibrary/search.json")],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://openlibrary.org/search.json?q=dune&limit=20"));
    let first = search.first();
    assert_eq!(first.url, "https://openlibrary.org/works/OL893414W");
    assert_eq!(first.title, "Dune");
    assert!(
        first.content.contains("Frank Herbert (1965)"),
        "{}",
        first.content
    );
}

#[tokio::test]
async fn openstreetmap() {
    let search = search(
        "openstreetmap",
        "engine: openstreetmap",
        context("eiffel tower"),
        &[("nominatim.openstreetmap.org", "nominatim.json")],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://nominatim.openstreetmap.org/search?q=eiffel%20tower&format=jsonv2"));
    assert!(matches!(search.first().kind, ResultKind::Map(_)));
    assert_eq!(search.first().title, "Brandenburger Tor");
    assert_eq!(
        search.first().url,
        "https://www.openstreetmap.org/way/518071791"
    );
}

#[tokio::test]
async fn musicbrainz() {
    let search = search(
        "musicbrainz",
        "engine: musicbrainz",
        context("nevermind"),
        &[("musicbrainz.org/ws/2/release", "musicbrainz/search.json")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://musicbrainz.org/ws/2/release/?query=nevermind&fmt=json&limit=20"
    );
    let first = search.first();
    assert_eq!(
        first.url,
        "https://musicbrainz.org/release/d3300886-34e9-43af-b90b-da3c297ba8ed"
    );
    assert_eq!(first.title, "Nevermind");
    assert!(first.content.contains("Dennis Lloyd"), "{}", first.content);
}

#[tokio::test]
async fn internet_archive() {
    let search = search(
        "internet archive",
        "engine: archive.org",
        context("apollo"),
        &[("archive.org/advancedsearch.php", "archive.json")],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://archive.org/advancedsearch.php?q=apollo&output=json&rows=20"));
    assert!(search
        .first()
        .url
        .starts_with("https://archive.org/details/"));
}

#[tokio::test]
async fn open_food_facts() {
    let search = search(
        "products",
        "engine: open food facts",
        context("nutella"),
        &[
            ("search.openfoodfacts.org", "off_search.json"),
            ("/api/v0/product/", "off_product.json"),
        ],
    )
    .await;
    assert!(search
        .url(0)
        .starts_with("https://search.openfoodfacts.org/search?q=nutella"));
    assert!(search
        .url(1)
        .starts_with("https://fr.openfoodfacts.org/api/v0/product/"));
    assert!(matches!(search.first().kind, ResultKind::Product(_)));
}

// --- answers ------------------------------------------------------------------

#[tokio::test]
async fn currency() {
    let search = search(
        "currency",
        "engine: currency_convert",
        context("10 usd in eur"),
        &[("duckduckgo.com/js/spice/currency", "currency_ddg.js")],
    )
    .await;
    assert_eq!(
        search.url(0),
        "https://duckduckgo.com/js/spice/currency/1/USD/EUR"
    );
    let answer = &search.response.answers[0];
    assert!(
        answer.answer.starts_with("10.0 USD = 9.23579801"),
        "{}",
        answer.answer
    );
}

/// The translations of the only answer.
fn translations(search: &Search) -> usize {
    let [answer] = &search.response.answers[..] else {
        panic!("{:?}", search.response.answers);
    };
    match &answer.kind {
        AnswerKind::Translations { translations } => translations.len(),
        other => panic!("not translations: {other:?}"),
    }
}

#[tokio::test]
async fn translators() {
    for (name, yaml, file, method, url) in [
        (
            "lingva",
            "engine: lingva",
            "lingva.json",
            "GET",
            "https://lingva.ml/api/v1/en/de/house",
        ),
        (
            "dictzone",
            "engine: dictzone",
            "dictzone.html",
            "GET",
            "https://dictzone.com/english-german-dictionary/house",
        ),
        (
            "mymemory translated",
            "engine: translated",
            "mymemory.json",
            "GET",
            "https://api.mymemory.translated.net/get?q=house&langpair=en%7Cde",
        ),
        (
            "libretranslate",
            "engine: libretranslate\nbase_url: https://lt.example.org",
            "libretranslate.json",
            "POST",
            "https://lt.example.org/translate",
        ),
        (
            "mozhi",
            "engine: mozhi",
            "mozhi.json",
            "GET",
            "https://mozhi.aryak.me/api/translate?from=en&to=de&text=house&engine=google",
        ),
        (
            "deepl",
            "engine: deepl\napi_key: KEY",
            "deepl.json",
            "POST",
            "https://api-free.deepl.com/v2/translate",
        ),
    ] {
        let routes = [(url, file)];
        let search = search(name, yaml, context("en-de house"), &routes).await;
        let request = &search.requests[0];
        assert_eq!(
            (request.method.as_str(), request.url.as_str()),
            (method, url),
            "{name}"
        );
        assert!(translations(&search) > 0, "{name}");
    }
}

#[tokio::test]
async fn wordnik() {
    let search = search(
        "wordnik",
        "engine: wordnik",
        context("house"),
        &[("www.wordnik.com/words/", "wordnik.html")],
    )
    .await;
    assert_eq!(search.url(0), "https://www.wordnik.com/words/house");
    assert!(!search.response.answers.is_empty());
}
