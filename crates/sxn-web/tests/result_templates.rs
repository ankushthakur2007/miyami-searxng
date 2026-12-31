//! The typed results and answers: the JSON shape of every template (the keys
//! of upstream's JSON API) and the HTML partial of every template (rendered,
//! escaped, nothing loaded from a third party before the user asks).

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sxn_core::engine::{Engine, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::*;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, router, AppState, SearchService};
use tower::ServiceExt;

const SETTINGS: &str = r#"
use_default_settings: false
search:
  formats: [html, json]
server:
  port: 0
doi_resolvers:
  oadoi.org: "https://oadoi.org/"
default_doi_resolver: oadoi.org
engines:
  - name: demo
    engine: demo_offline
    categories: [general]
"#;

const EVIL: &str = "<script>alert(1)</script>";

/// One result of every template, every text field carries markup.
fn typed_results() -> Vec<SearchResult> {
    let result = |path: &str, kind: ResultKind| {
        let mut result = SearchResult::new(
            format!("https://example.org/{path}"),
            format!("{path} {EVIL}"),
            EVIL,
        );
        result.kind = kind;
        result
    };
    vec![
        {
            // a player and the metadata of the engine
            let mut default = result("default", ResultKind::Default);
            default.metadata = Some(vec![("codec".into(), EVIL.into())]);
            default.iframe_src = Some("https://example.org/player".into());
            default
        },
        result(
            "paper",
            ResultKind::Paper(Paper {
                authors: vec!["Ada Lovelace".into(), EVIL.into()],
                journal: "Nature".into(),
                volume: "7".into(),
                number: "3".into(),
                pages: "1-9".into(),
                doi: "10.1038/x".into(),
                pdf_url: "https://example.org/paper.pdf".into(),
                kind: "journal-article".into(),
                tags: vec![EVIL.into()],
                comments: "12 citations".into(),
                ..Default::default()
            }),
        ),
        result(
            "map",
            ResultKind::Map(Place {
                latitude: "52.5170365".into(),
                longitude: "13.3888599".into(),
                boundingbox: vec!["52.3".into(), "52.6".into(), "13.0".into(), "13.7".into()],
                address: Some(Address {
                    road: EVIL.into(),
                    locality: "Berlin".into(),
                    country: "Germany".into(),
                    ..Default::default()
                }),
                osm: Some(Osm {
                    kind: "relation".into(),
                    id: 62422,
                }),
                ..Default::default()
            }),
        ),
        result(
            "packages",
            ResultKind::Package(Package {
                package_name: "serde".into(),
                version: "1.0.0".into(),
                maintainer: EVIL.into(),
                license_name: "MIT".into(),
                license_url: "https://spdx.org/licenses/MIT.html".into(),
                source_code_url: "https://github.com/serde-rs/serde".into(),
                ..Default::default()
            }),
        ),
        result(
            "code",
            ResultKind::Code(Code {
                code_language: "rust".into(),
                codelines: vec![
                    (1, "fn main() {".into()),
                    (2, format!("    let s = \"{EVIL}\";")),
                    (9, "}".into()),
                ],
                hl_lines: vec![2],
                repository: "https://example.org/repo".into(),
                filename: "main.rs".into(),
            }),
        ),
        result(
            "torrent",
            ResultKind::Torrent(Torrent {
                seed: Some(12),
                leech: Some(0),
                filesize: "1.2 GB".into(),
                files: Some(3),
                magnetlink: "magnet:?xt=urn:btih:abc&dn=x".into(),
                ..Default::default()
            }),
        ),
        result(
            "file",
            ResultKind::File(File {
                author: EVIL.into(),
                size: "3.4 MB".into(),
                time: "2020-01-02T03:04:05Z".into(),
                mtype: "audio".into(),
                embedded: "https://example.org/file.mp3".into(),
                ..Default::default()
            }),
        ),
        result(
            "keyvalue",
            ResultKind::KeyValue(KeyValue {
                kvmap: vec![("b".into(), EVIL.into()), ("a".into(), "1".into())],
                caption: "a table".into(),
                ..Default::default()
            }),
        ),
        result(
            "products",
            ResultKind::Product(Product {
                price: "3,99 €".into(),
                merchant: EVIL.into(),
                ..Default::default()
            }),
        ),
    ]
}

fn typed_answers() -> Vec<Answer> {
    let item = |datetime: Option<&str>| WeatherItem {
        location: GeoLocation {
            name: "Berlin".into(),
            ..Default::default()
        },
        temperature: Measure {
            val: 12.5,
            unit: "°C".into(),
        },
        condition: EVIL.into(),
        datetime: datetime.map(str::to_string),
        summary: format!("Berlin: 12.5 °C {EVIL}"),
        humidity: Some(Measure {
            val: 60.0,
            unit: "%".into(),
        }),
        ..Default::default()
    };
    vec![
        Answer {
            answer: format!("42 {EVIL}"),
            url: Some("https://example.org/answer".into()),
            engine: "calculator".into(),
            ..Default::default()
        },
        Answer {
            engine: "lingva".into(),
            url: Some("https://lingva.example/en/de/hello".into()),
            kind: AnswerKind::Translations {
                translations: vec![Translation {
                    text: "Hallo".into(),
                    synonyms: vec![EVIL.into()],
                    ..Default::default()
                }],
            },
            ..Default::default()
        },
        Answer {
            engine: "wttr.in".into(),
            kind: AnswerKind::Weather(Box::new(Weather {
                current: item(None),
                forecasts: vec![item(Some("2026-12-06T12:00:00"))],
                service: "wttr.in".into(),
            })),
            ..Default::default()
        },
        // a plain answer without text has no `answer` key: the page renders
        Answer {
            engine: "empty".into(),
            ..Default::default()
        },
    ]
}

/// An engine that answers with one result of every template.
struct Typed {
    categories: Vec<String>,
}

#[async_trait]
impl Engine for Typed {
    fn name(&self) -> &str {
        "typed"
    }
    fn categories(&self) -> &[String] {
        &self.categories
    }
    async fn search(&self, _ctx: &SearchContext) -> EngineResult<EngineResponse> {
        Ok(EngineResponse {
            results: typed_results(),
            answers: typed_answers(),
            ..Default::default()
        })
    }
}

fn app() -> axum::Router {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).expect("settings"));
    let mut engines = EngineRegistry::from_settings(&settings);
    engines.register(Arc::new(Typed {
        categories: vec!["general".into()],
    }));
    let engines = Arc::new(engines);
    let service = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        service,
        build_templates().expect("templates"),
        "test".into(),
    );
    router(Arc::new(state))
}

async fn get(uri: &str) -> String {
    let response = app()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8_lossy(&body).to_string();
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    // tera escapes "/" too, the links are easier to check without it
    body.replace("&#x2F;", "/")
}

fn keys(value: &serde_json::Value) -> Vec<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

#[tokio::test]
async fn every_template_has_the_keys_of_upstream_in_the_json_api() {
    let body = get("/search?q=typed&engines=typed&format=json").await;
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    let results = json["results"].as_array().unwrap();
    let by_template = |template: &str| {
        results
            .iter()
            .find(|result| result["template"] == template)
            .unwrap_or_else(|| panic!("no {template} in {body}"))
    };

    let expected: &[(&str, &[&str])] = &[
        ("default.html", &[]),
        (
            "paper.html",
            &[
                "authors",
                "editor",
                "publisher",
                "journal",
                "volume",
                "number",
                "pages",
                "doi",
                "issn",
                "isbn",
                "pdf_url",
                "html_url",
                "type",
                "tags",
                "comments",
            ],
        ),
        (
            "map.html",
            &[
                "latitude",
                "longitude",
                "boundingbox",
                "geojson",
                "address",
                "osm",
            ],
        ),
        (
            "packages.html",
            &[
                "package_name",
                "version",
                "maintainer",
                "tags",
                "popularity",
                "license_name",
                "license_url",
                "homepage",
                "source_code_url",
            ],
        ),
        (
            "code.html",
            &[
                "code_language",
                "codelines",
                "hl_lines",
                "repository",
                "filename",
            ],
        ),
        (
            "torrent.html",
            &[
                "seed",
                "leech",
                "filesize",
                "files",
                "magnetlink",
                "torrentfile",
            ],
        ),
        (
            "file.html",
            &[
                "filename", "size", "time", "mimetype", "mtype", "author", "embedded",
            ],
        ),
        (
            "keyvalue.html",
            &["kvmap", "caption", "key_title", "value_title"],
        ),
        (
            "products.html",
            &["price", "shipping", "source_country", "merchant"],
        ),
    ];
    for (template, fields) in expected {
        let result = by_template(template);
        let keys = keys(result);
        // the keys every result has
        for key in [
            "url",
            "title",
            "content",
            "engine",
            "engines",
            "positions",
            "score",
            "category",
            "publishedDate",
            "img_src",
            "thumbnail",
            "template",
            "parsed_url",
        ]
        .iter()
        .chain(fields.iter())
        {
            assert!(keys.contains(key), "{template}: no {key} in {keys:?}");
        }
    }

    let paper = by_template("paper.html");
    assert_eq!(paper["doi"], "10.1038/x");
    assert_eq!(paper["type"], "journal-article");
    assert_eq!(paper["authors"][0], "Ada Lovelace");
    let place = by_template("map.html");
    assert_eq!(place["osm"]["type"], "relation");
    assert_eq!(place["osm"]["id"], 62422);
    assert_eq!(place["address"]["locality"], "Berlin");
    assert_eq!(place["boundingbox"][0], "52.3");
    let code = by_template("code.html");
    assert_eq!(code["codelines"][2], serde_json::json!([9, "}"]));
    let torrent = by_template("torrent.html");
    assert_eq!(torrent["seed"], 12);
    // upstream's kvmap is an object
    let table = by_template("keyvalue.html");
    assert_eq!(table["kvmap"]["a"], "1");

    // the answers: the template names the type, the typed fields are flat
    let answers = json["answers"].as_array().unwrap();
    let answer = |template: &str| {
        answers
            .iter()
            .find(|answer| answer["template"] == template)
            .unwrap_or_else(|| panic!("no {template} in {body}"))
    };
    assert_eq!(answer("answer/legacy.html")["answer"], format!("42 {EVIL}"));
    let translations = answer("answer/translations.html");
    assert_eq!(translations["translations"][0]["text"], "Hallo");
    assert!(translations.get("answer").is_none());
    let weather = answer("answer/weather.html");
    assert_eq!(weather["service"], "wttr.in");
    assert_eq!(weather["current"]["temperature"]["unit"], "°C");
    assert_eq!(weather["current"]["location"]["name"], "Berlin");
    assert_eq!(weather["forecasts"][0]["datetime"], "2026-12-06T12:00:00");
}

#[test]
fn an_image_has_the_preview_in_thumbnail_src_like_upstream() {
    let mut image = SearchResult::new("https://example.org/i", "i", "");
    image.img_src = Some("https://example.org/i.jpg".into());
    image.thumbnail = Some("https://example.org/i-small.jpg".into());
    image.kind = ResultKind::Image(Image {
        resolution: "640 x 480".into(),
        ..Default::default()
    });
    let mut response = SearchResponse::new("i");
    response.results.push(image);
    let json = sxn_web::format::json(&response);
    let result = &json["results"][0];
    assert_eq!(result["template"], "images.html");
    assert_eq!(result["thumbnail_src"], "https://example.org/i-small.jpg");
    assert_eq!(result["resolution"], "640 x 480");
}

#[tokio::test]
async fn every_template_is_rendered_and_escaped() {
    let html = get("/search?q=typed&engines=typed").await;

    // nothing of the results gets out unescaped
    assert!(!html.contains(EVIL), "unescaped markup in the page");
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));

    for template in [
        "default", "paper", "map", "packages", "code", "torrent", "file", "keyvalue", "products",
    ] {
        assert!(
            html.contains(&format!("result result--{template}")),
            "{template} is not rendered"
        );
    }
    // paper: authors · journal volume(number), pages · year, the DOI and the PDF
    assert!(html.contains("Ada Lovelace"));
    assert!(html.contains("<i>Nature</i> 7(3), 1-9"));
    assert!(
        html.contains(r#"href="https://oadoi.org/10.1038/x""#),
        "{}",
        html.lines()
            .filter(|line| line.contains("doi:"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(html.contains(r#"href="https://example.org/paper.pdf""#));
    // map: the coordinates and a link to OSM, but no tiles before a click
    assert!(html.contains("52.5170365, 13.3888599"));
    assert!(html.contains(r#"data-map-bbox="52.3,52.6,13.0,13.7""#));
    assert!(html.contains("https://www.openstreetmap.org/?mlat=52.5170365"));
    assert!(!html.contains("<iframe"));
    assert!(!html.contains("tile.openstreetmap.org"));
    // packages
    assert!(html.contains("<code>serde</code>"));
    assert!(html.contains(r#"href="https://spdx.org/licenses/MIT.html""#));
    // code: the line numbers, the highlighted line and the gap before line 9
    assert!(html.contains(r#"<td class="codelines__no">9</td>"#));
    assert!(html.contains("codelines__hl"));
    assert!(html.contains(r#"<tr class="codelines__gap ">"#));
    // torrent
    assert!(html.contains("12 seeders"));
    assert!(html.contains("0 leechers"));
    assert!(html.contains(r#"href="magnet:?xt=urn:btih:abc&amp;dn=x""#));
    // default: the metadata, the player only after a click
    // a short value is in the meta line, with its name for a screen reader
    assert!(html.contains(r#"<span class="sr-only">codec: </span>&lt;script&gt;"#));
    assert!(html.contains(r#"data-embed="https://example.org/player""#));
    // file
    assert!(html.contains("3.4 MB"));
    assert!(html.contains(r#"preload="none" src="https://example.org/file.mp3""#));
    // keyvalue: the rows in their order
    let b = html.find("<th scope=\"row\">b</th>").expect("row b");
    let a = html.find("<th scope=\"row\">a</th>").expect("row a");
    assert!(b < a);
    // products
    assert!(html.contains("3,99 €"));

    // the answers
    assert!(html.contains("42 &lt;script&gt;"));
    // the main translation first and large, its source after
    assert!(html.contains(r#"<summary><span class="answer__text">Hallo</span>"#));
    assert!(html.contains(r#">lingva.example</a></p>"#));
    assert!(html.contains("answer--weather"));
    assert!(html.contains("<time>6 Dec 2026 12:00</time>"));
}

#[tokio::test]
async fn an_image_without_a_thumbnail_shows_the_image_itself() {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).expect("settings"));
    let mut engines = EngineRegistry::from_settings(&settings);

    struct Images(Vec<String>);
    #[async_trait]
    impl Engine for Images {
        fn name(&self) -> &str {
            "pictures"
        }
        fn categories(&self) -> &[String] {
            &self.0
        }
        async fn search(&self, _ctx: &SearchContext) -> EngineResult<EngineResponse> {
            let mut only_original = SearchResult::new("https://example.org/a", "only original", "");
            only_original.img_src = Some("https://example.org/a.jpg".into());
            let mut both = SearchResult::new("https://example.org/b", "both", "");
            both.img_src = Some("https://example.org/b.jpg".into());
            both.thumbnail = Some("https://example.org/b-small.jpg".into());
            let nothing = SearchResult::new("https://example.org/c", "no image", "");
            Ok(EngineResponse::with_results(vec![
                only_original,
                both,
                nothing,
            ]))
        }
    }
    engines.register(Arc::new(Images(vec!["images".into()])));
    let engines = Arc::new(engines);
    let service = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        service,
        build_templates().unwrap(),
        "test".into(),
    );
    let response = router(Arc::new(state))
        .oneshot(
            Request::builder()
                .uri("/search?q=x&categories=images&engines=pictures")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8_lossy(&body).replace("&#x2F;", "/");

    // the bug: a missing thumbnail gave `<img src="">`, an empty grey tile
    assert!(!html.contains(r#"src="""#), "{html}");
    assert!(html.contains(r#"<img src="https://example.org/a.jpg""#));
    assert!(html.contains(r#"<img src="https://example.org/b-small.jpg""#));
    assert!(html.contains(r#"data-lightbox="https://example.org/b.jpg""#));
    // every tile has the title to show when its image cannot be loaded
    assert!(html.contains(r#"<span class="gallery__fallback" aria-hidden="true">no image</span>"#));
}
