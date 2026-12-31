//! DuckDuckGo Instant Answers — the "answer box" at the top of the results.
//!
//! The API is free and needs no key: https://api.duckduckgo.com/?q=…&format=json

use async_trait::async_trait;
use serde::Deserialize;

use sxn_core::engine::{Engine, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Answer, SearchResult};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;

/// DuckDuckGo Instant Answers.
pub struct InstantAnswer {
    base: Base,
}

impl InstantAnswer {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct ApiAnswer {
    #[serde(default, rename = "Heading")]
    heading: String,
    #[serde(default, rename = "AbstractText")]
    abstext: String,
    #[serde(default, rename = "Answer")]
    answer: String,
    #[serde(default, rename = "AnswerType")]
    answer_type: String,
    #[serde(default, rename = "AbstractURL")]
    abstracturl: String,
    #[serde(default, rename = "RelatedTopics")]
    relatedtopics: Vec<RelatedTopic>,
    #[serde(default, rename = "Results")]
    results: Vec<ApiResult>,
    #[serde(default, rename = "Definition")]
    definition: String,
    #[serde(default, rename = "DefinitionURL")]
    definitionurl: String,
}

#[derive(Deserialize)]
struct RelatedTopic {
    #[serde(default, rename = "Text")]
    text: String,
    /// `<a href="...">Paris, Texas (film)</a>A 1984 drama ...`
    #[serde(default, rename = "Result")]
    result: String,
    /// `https://duckduckgo.com/c/...` for a Wikipedia category
    #[serde(default, rename = "FirstURL")]
    first_url: String,
}

/// `{"FirstURL": "https://news.ycombinator.com", "Text": "Official site"}`
#[derive(Deserialize)]
struct ApiResult {
    #[serde(default, rename = "FirstURL")]
    first_url: String,
    #[serde(default, rename = "Text")]
    text: String,
}

#[async_trait]
impl Engine for InstantAnswer {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "duckduckgo instant answer"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.duckduckgo.com/?q={}&format=json&no_html=1",
            encode_query(&ctx.query)
        );
        let api: ApiAnswer = match ctx.http.get_json(&url).await {
            Ok(api) => api,
            Err(error) => {
                tracing::debug!("the instant answer api failed: {error}");
                return Err(error);
            }
        };
        Ok(build_response(&api, &ctx.query, self.base.name()))
    }
}

/// The answer box, the abstract and the results of an api answer.
fn build_response(api: &ApiAnswer, query: &str, engine: &str) -> EngineResponse {
    let mut response = EngineResponse::default();

    // the answer box; upstream drops the `ip` (the address of the instance)
    // and `calc` answers
    let own_answer = !matches!(api.answer_type.as_str(), "ip" | "calc");
    let text = if !api.answer.is_empty() && own_answer {
        Some(api.answer.clone())
    } else if !api.abstext.is_empty() {
        Some(api.abstext.clone())
    } else if !api.definition.is_empty() {
        Some(api.definition.clone())
    } else {
        None
    };

    if let Some(text) = text {
        let text = shorten(&text, 280);
        let url = if !api.abstracturl.is_empty() {
            Some(api.abstracturl.clone())
        } else if !api.definitionurl.is_empty() {
            Some(api.definitionurl.clone())
        } else {
            None
        };
        // the article (AbstractURL) is no result: the answer links it, and a
        // vote of its own would put Wikipedia above the site
        response.answers.push(Answer {
            answer: text,
            url,
            engine: engine.to_string(),
            ..Default::default()
        });
    }

    // the related topics
    for topic in &api.relatedtopics {
        collect_topic(topic, &api.heading, &mut response.suggestions);
    }
    // the official website (upstream: `Results`, titled with the heading)
    for result in &api.results {
        if !result.first_url.starts_with("http") || result.text.is_empty() {
            continue;
        }
        // the api has no heading for some answers: the query names the topic
        let title = if api.heading.is_empty() {
            query
        } else {
            api.heading.as_str()
        };
        let mut item = SearchResult::new(result.first_url.clone(), title, result.text.clone());
        item.category = "general".into();
        item.engine = engine.to_string();
        response.results.push(item);
    }

    response
}

/// Shorten a text to the first sentence (or to `max` characters).
fn shorten(text: &str, max: usize) -> String {
    let text = text.trim();
    let mut short = text.split(". ").next().unwrap_or(text).trim().to_string();
    if let Some(position) = short.find(" - ") {
        if position < max {
            short = short[..position].trim().to_string();
        }
    }
    if short.chars().count() > max {
        short = short
            .chars()
            .take(max)
            .collect::<String>()
            .trim()
            .to_string();
        short.push('\u{2026}');
    }
    short
}

/// Collect the text of a top-level topic (upstream `result_to_text`: the
/// anchor text, not the description; the nested topic groups are upstream's
/// infobox, not suggestions).
fn collect_topic(topic: &RelatedTopic, heading: &str, suggestions: &mut Vec<String>) {
    // a Wikipedia category ("Systems programming languages") is no search
    if topic.first_url.contains("duckduckgo.com/c/") {
        return;
    }
    let text = anchor_text(&topic.result).unwrap_or_else(|| shorten(&topic.text, 64));
    if !text.is_empty() && text != heading && !suggestions.contains(&text) {
        suggestions.push(text);
    }
}

/// The text of the first link of an HTML snippet.
fn anchor_text(html: &str) -> Option<String> {
    let start = html.find("<a ")?;
    let open_end = start + html[start..].find('>')? + 1;
    let close = open_end + html[open_end..].find("</a>")?;
    let text = sxn_core::util::html_to_text(&html[open_end..close]);
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> EngineResponse {
        let api: ApiAnswer = serde_json::from_str(json).unwrap();
        build_response(&api, "rust", "instant answer")
    }

    #[test]
    fn the_official_site_is_the_result_not_the_article() {
        let response = parse(
            r#"{"Heading":"Hacker News","AbstractText":"Hacker News is a website.",
                "AbstractURL":"https://en.wikipedia.org/wiki/Hacker_News",
                "Results":[{"FirstURL":"https://news.ycombinator.com","Text":"Official site",
                            "Result":"<a href=\"https://news.ycombinator.com\"><b>Official site</b></a>"}]}"#,
        );
        // the answer links the article
        assert_eq!(response.answers.len(), 1);
        assert_eq!(
            response.answers[0].url.as_deref(),
            Some("https://en.wikipedia.org/wiki/Hacker_News")
        );
        assert_eq!(response.results.len(), 1);
        assert_eq!(response.results[0].url, "https://news.ycombinator.com");
        assert_eq!(response.results[0].title, "Hacker News");
    }

    #[test]
    fn an_official_site_without_a_heading_is_titled_with_the_query() {
        let response = parse(
            r#"{"Heading":"","Results":[{"FirstURL":"https://www.rust-lang.org/","Text":"Official site"}]}"#,
        );
        assert_eq!(response.results[0].title, "rust");
    }

    #[test]
    fn a_related_topic_is_its_anchor_text() {
        let response = parse(
            r#"{"Heading":"Paris","RelatedTopics":[
                {"Text":"Paris, Texas (film) A 1984 drama road film","Result":"<a href=\"https://duckduckgo.com/Paris%2C_Texas\">Paris, Texas (film)</a>A 1984 drama road film"},
                {"Text":"Paris The capital","Result":"<a href=\"https://duckduckgo.com/Paris\">Paris</a>The capital"},
                {"FirstURL":"https://duckduckgo.com/c/Capitals_in_Europe","Text":"Capitals in Europe","Result":"<a href=\"https://duckduckgo.com/c/Capitals_in_Europe\">Capitals in Europe</a>"},
                {"Name":"Places","Topics":[{"Text":"Paris, Ontario","Result":"<a href=\"x\">Paris, Ontario</a>"}]}]}"#,
        );
        // not the description, the heading, a category or the nested groups
        assert_eq!(response.suggestions, ["Paris, Texas (film)"]);
    }

    #[test]
    fn the_address_of_the_instance_is_not_shown() {
        let response = parse(
            r#"{"Answer":"Your IP address is 192.0.2.1","AnswerType":"ip",
                "AbstractURL":"https://en.wikipedia.org/wiki/IP"}"#,
        );
        assert!(response.answers.is_empty());
    }
}
