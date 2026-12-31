//! XPath 1.0 over HTML and the generic `xpath` engine (upstream
//! `searx/engines/xpath.py` with the helpers of `searx/utils.py`).
//!
//! The HTML is parsed by html5ever (through scraper) and copied into an
//! sxd-document tree that sxd-xpath evaluates.  sxd-xpath implements the
//! whole of XPath 1.0 — the function library (`concat()`,
//! `substring-after()`, `contains()`, `last()`, ...), every axis, positional
//! predicates and unions — and both crates are pure Rust, so they build in
//! the static musl image without a C library like libxml2.

use std::collections::HashMap;

use async_trait::async_trait;
use sxd_document::dom::Element;
use sxd_document::Package;
use sxd_xpath::nodeset::Node;
use sxd_xpath::{Context, Factory, Value, XPath};

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::SearchResult;
use sxn_core::settings::EngineSettings;

use crate::general::Base;
use crate::json_engine::{setting, Request};

/// Elements nested deeper are flattened: the evaluation recurses into the
/// tree, a hostile page must not exhaust the stack.
const MAX_DEPTH: usize = 256;

/// Compile an XPath expression.
pub fn compile(expression: &str) -> Result<XPath, String> {
    Factory::new()
        .build(expression)
        .map_err(|error| format!("{expression}: {error}"))?
        .ok_or_else(|| format!("{expression}: empty expression"))
}

/// Evaluate an expression with `node` as the context node.
pub fn evaluate<'d>(expression: &str, node: Node<'d>) -> Result<Value<'d>, String> {
    compile(expression)?
        .evaluate(&Context::new(), node)
        .map_err(|error| format!("{expression}: {error}"))
}

/// Evaluate an expression that must select nodes (upstream `eval_xpath_list`).
pub fn evaluate_list<'d>(expression: &str, node: Node<'d>) -> Result<Vec<Node<'d>>, String> {
    match evaluate(expression, node)? {
        Value::Nodeset(nodes) => Ok(nodes.document_order()),
        _ => Err(format!("{expression}: the result is not a list")),
    }
}

/// Parse an HTML page into a document for XPath.
pub fn parse_html(html: &str) -> Package {
    let parsed = scraper::Html::parse_document(html);
    let package = Package::new();
    {
        let document = package.as_document();
        // per parsed element: the element its child elements go into, the
        // one its text goes into (they differ beyond MAX_DEPTH) and the depth
        let mut elements: HashMap<_, (Element, Element, usize)> = HashMap::new();
        for node in parsed.tree.root().descendants() {
            let parent = node
                .parent()
                .and_then(|parent| elements.get(&parent.id()).copied());
            match node.value() {
                scraper::Node::Element(element) => {
                    let created = document.create_element(element.name());
                    for (name, value) in element.attrs() {
                        created.set_attribute_value(name, value);
                    }
                    let entry = match parent {
                        None => {
                            document.root().append_child(created);
                            (created, created, 1)
                        }
                        Some((container, _, depth)) => {
                            container.append_child(created);
                            if depth < MAX_DEPTH {
                                (created, created, depth + 1)
                            } else {
                                (container, created, depth)
                            }
                        }
                    };
                    elements.insert(node.id(), entry);
                }
                scraper::Node::Text(text) => {
                    if let Some((_, container, _)) = parent {
                        container.append_child(document.create_text(text));
                    }
                }
                _ => {}
            }
        }
    }
    package
}

/// The `<html>` element: the context of the expressions of a page (upstream
/// evaluates them on `lxml.html.fromstring()`).
pub fn html_element(document: sxd_document::dom::Document<'_>) -> Node<'_> {
    document
        .root()
        .children()
        .into_iter()
        .find_map(|child| child.element())
        .map(Node::Element)
        .unwrap_or(Node::Root(document.root()))
}

/// The text of a node (upstream `extract_text` of one item): an element is
/// its whitespace-normalized text, an attribute or a text node is kept.
pub fn node_text(node: &Node<'_>) -> String {
    match node {
        Node::Element(_) | Node::Root(_) => node
            .string_value()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        other => other.string_value(),
    }
}

/// Upstream `extract_text`: nodes are concatenated, strings are kept.
pub fn extract_text(value: &Value<'_>) -> String {
    match value {
        Value::Nodeset(nodes) => nodes_text(&nodes.document_order()),
        Value::String(text) => text.clone(),
        Value::Number(number) => format!("{number:?}"),
        Value::Boolean(true) => "True".into(),
        Value::Boolean(false) => "False".into(),
    }
}

fn nodes_text(nodes: &[Node<'_>]) -> String {
    nodes
        .iter()
        .map(node_text)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Upstream `extract_url` / `normalize_url`: a relative URL is joined with
/// the URL of the engine, a URL without a path gets `/`.
pub fn extract_url(text: &str, base_url: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err("URL not found".into());
    }
    let base = url::Url::parse(base_url).map_err(|error| format!("{base_url}: {error}"))?;
    let mut url = if let Some(rest) = text.strip_prefix("//") {
        format!("{}://{rest}", base.scheme())
    } else if !text.contains("://") {
        base.join(text)
            .map_err(|error| format!("{text}: {error}"))?
            .to_string()
    } else {
        text.to_string()
    };
    let parsed = url::Url::parse(&url).map_err(|error| format!("{url}: {error}"))?;
    if parsed.host_str().unwrap_or_default().is_empty() {
        return Err(format!("cannot parse url {url}"));
    }
    // the "/" goes before the query (upstream appends it after the query)
    let netloc_start = url.find("://").map_or(0, |index| index + 3);
    let path_start = url[netloc_start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |index| netloc_start + index);
    if !url[path_start..].starts_with('/') {
        url.insert(path_start, '/');
    }
    Ok(url)
}

/// The generic XPath engine.
pub struct XPathEngine {
    base: Base,
    request: Request,
    results_xpath: String,
    url_xpath: String,
    title_xpath: String,
    content_xpath: String,
    thumbnail_xpath: Option<String>,
    suggestion_xpath: String,
}

impl XPathEngine {
    /// Build the engine; a missing setting or an expression that does not
    /// compile is an error.
    pub fn new(settings: EngineSettings) -> Result<Self, String> {
        let optional = |key: &str| {
            setting(&settings, key)
                .filter(|expression| !expression.is_empty() && expression != "False")
        };
        let required = |key: &str| optional(key).ok_or(format!("{key} is missing"));
        let engine = Self {
            request: Request::new(&settings, true)?,
            results_xpath: optional("results_xpath").unwrap_or_default(),
            url_xpath: required("url_xpath")?,
            title_xpath: required("title_xpath")?,
            content_xpath: required("content_xpath")?,
            thumbnail_xpath: optional("thumbnail_xpath"),
            suggestion_xpath: optional("suggestion_xpath").unwrap_or_default(),
            base: Base::new(settings),
        };
        for expression in [
            &engine.results_xpath,
            &engine.url_xpath,
            &engine.title_xpath,
            &engine.content_xpath,
            &engine.suggestion_xpath,
        ]
        .into_iter()
        .chain(&engine.thumbnail_xpath)
        .filter(|expression| !expression.is_empty())
        {
            compile(expression)?;
        }
        Ok(engine)
    }

    /// Read the results of a page (upstream `response`).
    pub fn parse(&self, body: &str) -> EngineResult<EngineResponse> {
        let mut response = EngineResponse::default();
        if body.is_empty() {
            return Ok(response);
        }
        let package = parse_html(body);
        let root = html_element(package.as_document());
        let base_url = &self.request.search_url;
        let category = self.base.categories().first().cloned().unwrap_or_default();
        let mut push = |url: String, title: String, content: String, thumbnail| {
            let mut result = SearchResult::new(url, title, content);
            result.thumbnail = thumbnail;
            result.category = category.clone();
            response.results.push(result);
        };

        if !self.results_xpath.is_empty() {
            for item in evaluate_list(&self.results_xpath, root).map_err(EngineError::Parse)? {
                // an item without url or title is left out (upstream: the
                // engine fails)
                let url = evaluate(&self.url_xpath, item)
                    .and_then(|value| extract_url(&extract_text(&value), base_url));
                let title = evaluate_list(&self.title_xpath, item);
                let (Ok(url), Ok(title)) = (url, title) else {
                    continue;
                };
                if title.is_empty() {
                    continue;
                }
                let content = evaluate_list(&self.content_xpath, item)
                    .map(|nodes| nodes_text(&nodes))
                    .unwrap_or_default();
                let thumbnail = self.thumbnail_xpath.as_deref().and_then(|expression| {
                    let nodes = evaluate_list(expression, item).ok()?;
                    extract_url(&nodes_text(&nodes), base_url).ok()
                });
                push(url, nodes_text(&title), content, thumbnail);
            }
        } else {
            let list =
                |expression: &str| evaluate_list(expression, root).map_err(EngineError::Parse);
            let titles = list(&self.title_xpath)?;
            let contents = list(&self.content_xpath)?;
            for ((url, title), content) in list(&self.url_xpath)?.iter().zip(&titles).zip(&contents)
            {
                // a broken URL leaves its item out, the lists stay aligned
                if let Ok(url) = extract_url(&node_text(url), base_url) {
                    push(url, node_text(title), node_text(content), None);
                }
            }
        }

        if !self.suggestion_xpath.is_empty() {
            response.suggestions = evaluate_list(&self.suggestion_xpath, root)
                .unwrap_or_default()
                .iter()
                .map(node_text)
                .collect();
        }
        Ok(response)
    }
}

#[async_trait]
impl Engine for XPathEngine {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "xpath"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        match self.request.fetch(ctx).await? {
            Some(body) => self.parse(&body),
            None => Ok(EngineResponse::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!DOCTYPE html><html><body>
        <ul class="results list">
          <li class="result"><a href="/one?x=1"> First
             result </a><p>one</p><a href="https://example.com">last</a></li>
          <li class="result ad"><a href="https://ads.example/x">Ad</a></li>
          <li class="result"><p>no link</p></li>
        </ul>
        <table><tr><td>cell</td></tr></table>
    </body></html>"#;

    fn values(expression: &str) -> Vec<String> {
        let package = parse_html(PAGE);
        let root = html_element(package.as_document());
        match evaluate(expression, root).unwrap() {
            Value::Nodeset(nodes) => nodes.document_order().iter().map(node_text).collect(),
            other => vec![extract_text(&other)],
        }
    }

    #[test]
    fn xpath_1_0_works_on_html() {
        assert_eq!(
            values("//li[contains(@class, 'result')]/a[1]/@href"),
            ["/one?x=1", "https://ads.example/x"]
        );
        assert_eq!(values("//li[1]/a[1]"), ["First result"]);
        assert_eq!(values("(//li[1]/a/@href)[last()]"), ["https://example.com"]);
        assert_eq!(values("//li[1]/a[last()]/text()"), ["last"]);
        assert_eq!(
            values("concat('https://', substring-after(//li[2]/a/@href, '://'))"),
            ["https://ads.example/x"]
        );
        assert_eq!(values("//p | //td"), ["one", "no link", "cell"]);
        assert_eq!(values("count(//li)"), ["3.0"]);
        // relative to the <html> element, like lxml
        assert_eq!(values("./body/ul/li[3]/p"), ["no link"]);
        assert_eq!(values("/html/body/table//td"), ["cell"]);
    }

    #[test]
    fn the_upstream_expressions_outside_the_default_settings_compile() {
        // rubygems (miyami has its own engine) and the commented-out ones of
        // upstream's settings.yml; tests/generic_engines.rs compiles the rest
        for expression in [
            r#"/html/body/main/div/a[@class="gems__gem"]"#,
            "./@href",
            "./span/h2",
            "./span/p",
            r#"/html/body/main/div/div[@class="search__suggestions"]/p/a"#,
            r#"//*[@class="meaning"]"#,
            r#"//*[@class="def-header"]"#,
            r#"//*[@class="word"]/@href"#,
        ] {
            compile(expression).unwrap();
        }
    }

    #[test]
    fn deep_pages_are_flattened() {
        let page = format!("{}<b>deep</b>", "<div>".repeat(5000));
        let package = parse_html(&page);
        let root = html_element(package.as_document());
        assert_eq!(extract_text(&evaluate("//b", root).unwrap()), "deep");
        assert_eq!(
            extract_text(&evaluate("count(//div)", root).unwrap()),
            "5000.0"
        );
    }

    #[test]
    fn urls_are_normalized_like_upstream() {
        let base = "https://example.org/search?q={query}";
        assert_eq!(
            extract_url("/a?b=1", base).unwrap(),
            "https://example.org/a?b=1"
        );
        assert_eq!(
            extract_url("//cdn.example.org", base).unwrap(),
            "https://cdn.example.org/"
        );
        assert_eq!(
            extract_url("https://x.org", base).unwrap(),
            "https://x.org/"
        );
        assert_eq!(
            extract_url("https://x.org?a=1", base).unwrap(),
            "https://x.org/?a=1"
        );
        assert_eq!(
            extract_url("page.html", base).unwrap(),
            "https://example.org/page.html"
        );
        assert!(extract_url("", base).is_err());
        assert!(extract_url("javascript:void(0)", base).is_err());
    }

    fn engine(yaml: &str) -> XPathEngine {
        XPathEngine::new(serde_yaml::from_str(yaml).unwrap()).unwrap()
    }

    #[test]
    fn a_page_becomes_results() {
        let with_results = engine(
            "name: t
search_url: https://example.com/?q={query}
results_xpath: //li[contains(@class, 'result')]
url_xpath: ./a[1]/@href
title_xpath: ./a[1]
content_xpath: ./p
suggestion_xpath: //td
",
        );
        let response = with_results.parse(PAGE).unwrap();
        let urls: Vec<&str> = response.results.iter().map(|r| r.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://example.com/one?x=1", "https://ads.example/x"]
        );
        assert_eq!(response.results[0].title, "First result");
        assert_eq!(response.results[0].content, "one");
        assert_eq!(response.suggestions, ["cell"]);

        // without results_xpath the three lists are zipped
        let zipped = engine(
            "name: t
search_url: https://example.com/?q={query}
url_xpath: //li/a[1]/@href
title_xpath: //li/a[1]
content_xpath: //li/p
",
        );
        let response = zipped.parse(PAGE).unwrap();
        assert_eq!(response.results.len(), 2);
        assert_eq!(response.results[1].content, "no link");

        let broken =
            "name: t\nsearch_url: x\nurl_xpath: '//a[@'\ntitle_xpath: //a\ncontent_xpath: //p";
        assert!(XPathEngine::new(serde_yaml::from_str(broken).unwrap()).is_err());
    }
}
