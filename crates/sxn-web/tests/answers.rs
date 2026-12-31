//! The answers of a search like upstream: the answerers get the query with
//! its negative numbers, the plugin answers are `plugin: <id>` and are not
//! shown twice, the engines of their own syntax read the whole query, and
//! the results that a plugin rewrites to one URL are merged.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sxn_core::engine::{Engine, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Answer, SearchResult};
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
  oadoi.org: https://oadoi.org/
default_doi_resolver: oadoi.org
plugins:
  searx.plugins.hash_plugin.SXNGPlugin:
    active: true
  searx.plugins.unit_converter.SXNGPlugin:
    active: true
  searx.plugins.oa_doi_rewrite.SXNGPlugin:
    active: true
engines:
  - name: demo
    engine: demo_results
    categories: [general]
"#;

/// An engine of its own syntax (like a dictionary): it refuses any query
/// that does not start with `en-de `, and answers with the query it got.
struct Translator;

#[async_trait]
impl Engine for Translator {
    fn name(&self) -> &str {
        "translator"
    }
    fn categories(&self) -> &[String] {
        static GENERAL: once_cell::sync::Lazy<Vec<String>> =
            once_cell::sync::Lazy::new(|| vec!["general".into()]);
        &GENERAL
    }
    fn accepts_query(&self, query: &str) -> bool {
        query
            .strip_prefix("en-de ")
            .is_some_and(|text| !text.is_empty())
    }
    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut response = EngineResponse::default();
        response.answers.push(Answer {
            answer: format!("got {}", ctx.query),
            ..Default::default()
        });
        Ok(response)
    }
}

/// An engine that returns one result with its URL.
struct Linker(&'static str, &'static str);

#[async_trait]
impl Engine for Linker {
    fn name(&self) -> &str {
        self.0
    }
    fn categories(&self) -> &[String] {
        static GENERAL: once_cell::sync::Lazy<Vec<String>> =
            once_cell::sync::Lazy::new(|| vec!["general".into()]);
        &GENERAL
    }
    async fn search(&self, _ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let result = SearchResult::new(self.1, "a paper", "");
        Ok(EngineResponse::with_results(vec![result]))
    }
}

async fn json(uri: &str) -> serde_json::Value {
    let settings = Arc::new(Settings::from_yaml(SETTINGS).unwrap());
    let mut engines = EngineRegistry::from_settings(&settings);
    engines.register(Arc::new(Translator));
    engines.register(Arc::new(Linker("doi", "https://doi.org/10.1000/xyz")));
    engines.register(Arc::new(Linker(
        "publisher",
        "https://example.org/doi/10.1000/xyz.pdf",
    )));
    let engines = Arc::new(engines);
    let search = Arc::new(SearchService::new(settings.clone(), engines.clone()).unwrap());
    let state = AppState::new(
        settings,
        engines,
        search,
        build_templates().unwrap(),
        "t".into(),
    );
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = router(Arc::new(state)).oneshot(request).await.unwrap();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn answers(value: &serde_json::Value) -> Vec<String> {
    let answers = value["answers"].as_array().unwrap();
    answers
        .iter()
        .map(|answer| answer["answer"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn the_answerers_get_the_negative_numbers() {
    for (query, expected) in [
        ("sum+5+-3", "[en] sum(5, -3) = 2 "),
        ("range+3+10+-1", "[en] range(3, 10, -1) = 11 "),
        ("min+-1+-2", "[en] min(-1, -2) = -2 "),
    ] {
        let value = json(&format!("/search?q={query}&format=json")).await;
        assert_eq!(answers(&value), [expected], "{query}");
        // an answered query asks no engine
        assert_eq!(value["results"].as_array().unwrap().len(), 0);
    }
}

#[tokio::test]
async fn a_plugin_answers_as_plugin_its_id() {
    let value = json("/search?q=sha1+abc&format=json&engines=demo").await;
    assert_eq!(value["answers"][0]["engine"], "plugin: hash_plugin");
}

#[tokio::test]
async fn an_answer_is_shown_once() {
    // one conversion for each `in` of the query, both the same
    let value = json("/search?q=1+m+in+in&format=json&engines=demo").await;
    assert_eq!(answers(&value), ["39.3700787402 in"]);
}

#[tokio::test]
async fn an_engine_of_its_own_syntax_reads_the_whole_query() {
    let value = json("/search?q=en-de+%22good+morning%22&format=json&engines=translator").await;
    assert_eq!(answers(&value), [r#"got en-de "good morning""#]);
    let value = json("/search?q=en-de+hello+-world&format=json&engines=translator").await;
    assert_eq!(answers(&value), ["got en-de hello -world"]);
}

#[tokio::test]
async fn results_a_plugin_makes_equal_are_merged() {
    // oa_doi_rewrite turns both links into https://oadoi.org/10.1000/xyz
    let value = json("/search?q=x&format=json&engines=doi,publisher").await;
    let results = value["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0]["url"], "https://oadoi.org/10.1000/xyz");
    let mut engines: Vec<&str> = results[0]["engines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|engine| engine.as_str().unwrap())
        .collect();
    engines.sort();
    assert_eq!(engines, ["doi", "publisher"]);
}
