//! The generic `json_engine` (upstream `searx/engines/json_engine.py`): an
//! engine that is configured in the settings and reads a JSON API.
//!
//! The request part ([`Request`]) is shared with the `xpath` engine: both
//! upstream modules build their requests the same way.

use async_trait::async_trait;
use serde_yaml::Value;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::SearchResult;
use sxn_core::settings::EngineSettings;
use sxn_core::util::{encode_query, html_to_text};

use crate::general::Base;

/// A setting of the engine as a string (numbers too, like Python's `str()`).
pub(crate) fn setting(settings: &EngineSettings, key: &str) -> Option<String> {
    settings.extra.get(key).and_then(scalar)
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "True" } else { "False" }.to_string()),
        _ => None,
    }
}

fn flag(settings: &EngineSettings, key: &str, default: bool) -> bool {
    settings
        .extra
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

fn number(settings: &EngineSettings, key: &str, default: i64) -> i64 {
    settings
        .extra
        .get(key)
        .and_then(Value::as_i64)
        .unwrap_or(default)
}

/// A mapping of the settings as `(key, value)` strings.
fn pairs(settings: &EngineSettings, key: &str) -> Vec<(String, String)> {
    let Some(Value::Mapping(map)) = settings.extra.get(key) else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(key, value)| Some((scalar(key)?, scalar(value)?)))
        .collect()
}

/// Python's `str.format(**args)`: `{name}` is replaced, `{{` / `}}` are
/// literal braces; an unknown name is an error (upstream: `KeyError`).
pub(crate) fn format(template: &str, args: &[(&str, &str)]) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(index) = rest.find(['{', '}']) {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
        } else if let Some(end) = tail.strip_prefix('{').and_then(|t| t.find('}')) {
            let name = &tail[1..=end];
            let value = args
                .iter()
                .find(|(key, _)| *key == name)
                .ok_or_else(|| format!("unknown placeholder {{{name}}} in {template:?}"))?;
            out.push_str(value.1);
            rest = &tail[end + 2..];
        } else {
            return Err(format!("single brace in {template:?}"));
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// The request of a generic engine (upstream `request()` of `json_engine`
/// and `xpath`).
pub(crate) struct Request {
    pub search_url: String,
    lang_all: String,
    method: reqwest::Method,
    request_body: String,
    cookies: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    page_size: i64,
    first_page_num: i64,
    send_page_num_on_first_page: bool,
    time_range_url: String,
    time_range_map: Vec<(String, String)>,
    safe_search_map: Vec<(String, String)>,
    /// `json_engine` maps only a safe search level above 0, `xpath` all.
    map_safe_search_off: bool,
    no_result_for_http_status: Vec<u16>,
    send_accept_language_header: bool,
    /// The fixed language of the engine (`language:` of the settings).
    language: Option<String>,
}

impl Request {
    pub fn new(settings: &EngineSettings, map_safe_search_off: bool) -> Result<Self, String> {
        let search_url = setting(settings, "search_url").ok_or("search_url is missing")?;
        let or_default = |key: &str, default: &[(&str, &str)]| {
            let configured = pairs(settings, key);
            if configured.is_empty() && !settings.extra.contains_key(key) {
                default
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect()
            } else {
                configured
            }
        };
        let method = setting(settings, "method").unwrap_or_else(|| "GET".into());
        Ok(Self {
            search_url,
            lang_all: setting(settings, "lang_all").unwrap_or_else(|| "en".into()),
            method: reqwest::Method::from_bytes(method.to_uppercase().as_bytes())
                .map_err(|_| format!("method {method:?} is not an HTTP method"))?,
            request_body: setting(settings, "request_body").unwrap_or_default(),
            cookies: pairs(settings, "cookies"),
            headers: pairs(settings, "headers"),
            page_size: number(settings, "page_size", 1),
            first_page_num: number(settings, "first_page_num", 1),
            send_page_num_on_first_page: flag(settings, "send_page_num_on_first_page", true),
            time_range_url: setting(settings, "time_range_url")
                .unwrap_or_else(|| "&hours={time_range_val}".into()),
            time_range_map: or_default(
                "time_range_map",
                &[
                    ("day", "24"),
                    ("week", "168"),
                    ("month", "720"),
                    ("year", "8760"),
                ],
            ),
            safe_search_map: or_default(
                "safe_search_map",
                &[
                    ("0", "&filter=none"),
                    ("1", "&filter=moderate"),
                    ("2", "&filter=strict"),
                ],
            ),
            map_safe_search_off,
            no_result_for_http_status: settings
                .extra
                .get("no_result_for_http_status")
                .and_then(Value::as_sequence)
                .map(|codes| {
                    codes
                        .iter()
                        .filter_map(|code| code.as_u64()?.try_into().ok())
                        .collect()
                })
                .unwrap_or_default(),
            send_accept_language_header: flag(settings, "send_accept_language_header", true),
            language: setting(settings, "language").filter(|language| !language.is_empty()),
        })
    }

    /// The URL and the body of the request.
    pub fn build(&self, ctx: &SearchContext) -> Result<(String, Option<String>), String> {
        // the engine's own language wins (upstream `get_params`)
        let language = self.language.as_deref().unwrap_or(ctx.searxng_locale());
        let lang = match language {
            "all" => self.lang_all.clone(),
            language => language.chars().take(2).collect(),
        };
        let time_range = match ctx.time_range_value() {
            Some(range) => {
                let value = lookup(&self.time_range_map, range).unwrap_or("None");
                format(&self.time_range_url, &[("time_range_val", value)])?
            }
            None => String::new(),
        };
        let level = ctx.safesearch.as_u8();
        let safe_search = if level > 0 || self.map_safe_search_off {
            lookup(&self.safe_search_map, &level.to_string()).unwrap_or_default()
        } else {
            ""
        };
        let pageno = if self.send_page_num_on_first_page || ctx.pageno != 1 {
            ((ctx.pageno as i64 - 1) * self.page_size + self.first_page_num).to_string()
        } else {
            String::new()
        };
        // Python's quote_plus
        let query = encode_query(&ctx.query).replace("%20", "+");
        let mut args = [
            ("query", query.as_str()),
            ("lang", lang.as_str()),
            ("pageno", pageno.as_str()),
            ("time_range", time_range.as_str()),
            ("safe_search", safe_search),
        ];
        let url = format(&self.search_url, &args)?;
        if self.request_body.is_empty() {
            return Ok((url, None));
        }
        // the query in the body is not URL encoded
        args[0].1 = ctx.query.as_str();
        Ok((url, Some(format(&self.request_body, &args)?)))
    }

    /// Send the request; `None`: a status of `no_result_for_http_status`.
    pub async fn fetch(&self, ctx: &SearchContext) -> EngineResult<Option<String>> {
        let (url, body) = self.build(ctx).map_err(EngineError::Other)?;
        let accept_language = ctx.accept_language();
        let cookies: Vec<String> = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let cookies = cookies.join("; ");
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if self.send_accept_language_header {
            headers.push(("Accept-Language", &accept_language));
        }
        headers.extend(self.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        if !cookies.is_empty() {
            headers.push(("Cookie", &cookies));
        }
        // the network raises like upstream `raise_for_httperror`
        let text = ctx
            .http
            .request(
                self.method.clone(),
                &url,
                &headers,
                body,
                &self.no_result_for_http_status,
            )
            .await?;
        // upstream returns no results for an empty body too
        Ok((!text.is_empty()).then_some(text))
    }
}

fn lookup<'a>(map: &'a [(String, String)], key: &str) -> Option<&'a str> {
    map.iter()
        .find(|(k, _)| k == key)
        .map(|(_, value)| value.as_str())
}

/// Upstream `to_string`: Python's `str()` of a JSON value.
fn to_string(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Mapping(_) | Value::Sequence(_) => serde_json::to_string(value).unwrap_or_default(),
        other => scalar(other).unwrap_or_default(),
    }
}

/// The `(key, value)` pairs of a JSON object or array (upstream `iterate`).
fn iterate(data: &Value) -> Vec<(String, &Value)> {
    match data {
        Value::Mapping(map) => map
            .iter()
            .filter_map(|(key, value)| Some((scalar(key)?, value)))
            .collect(),
        Value::Sequence(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        _ => Vec::new(),
    }
}

fn is_iterable(value: &Value) -> bool {
    matches!(value, Value::Mapping(_) | Value::Sequence(_))
}

fn do_query<'a>(data: &'a Value, path: &[&str], out: &mut Vec<&'a Value>) {
    let Some((key, rest)) = path.split_first() else {
        return;
    };
    for (name, value) in iterate(data) {
        if rest.is_empty() {
            if name == *key {
                out.push(value);
            } else if is_iterable(value) {
                do_query(value, path, out);
            }
        } else if is_iterable(value) {
            // a key that does not match is searched deeper
            do_query(value, if name == *key { rest } else { path }, out);
        }
    }
}

/// Upstream `query`: the values at a `/` separated path of keys; a key is
/// found at any depth, an array index may be given or left out.
pub fn query<'a>(data: &'a Value, path: &str) -> Vec<&'a Value> {
    let path: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut out = Vec::new();
    do_query(data, &path, &mut out);
    out
}

/// The generic JSON engine.
pub struct JsonEngine {
    base: Base,
    request: Request,
    results_query: String,
    url_query: String,
    url_prefix: String,
    title_query: String,
    content_query: String,
    thumbnail_query: Option<String>,
    thumbnail_prefix: String,
    suggestion_query: String,
    title_html_to_text: bool,
    content_html_to_text: bool,
}

impl JsonEngine {
    /// Build the engine; a missing required setting is an error (upstream
    /// does not load an engine with a `None` attribute).
    pub fn new(settings: EngineSettings) -> Result<Self, String> {
        let required = |key: &str| setting(&settings, key).ok_or(format!("{key} is missing"));
        Ok(Self {
            request: Request::new(&settings, false)?,
            results_query: setting(&settings, "results_query").unwrap_or_default(),
            url_query: required("url_query")?,
            url_prefix: setting(&settings, "url_prefix").unwrap_or_default(),
            title_query: required("title_query")?,
            content_query: required("content_query")?,
            thumbnail_query: setting(&settings, "thumbnail_query").filter(|q| q != "False"),
            thumbnail_prefix: setting(&settings, "thumbnail_prefix").unwrap_or_default(),
            suggestion_query: setting(&settings, "suggestion_query").unwrap_or_default(),
            title_html_to_text: flag(&settings, "title_html_to_text", false),
            content_html_to_text: flag(&settings, "content_html_to_text", false),
            base: Base::new(settings),
        })
    }

    /// Read the results of a response (upstream `response`).
    pub fn parse(&self, body: &str) -> EngineResult<EngineResponse> {
        let mut response = EngineResponse::default();
        if body.is_empty() {
            return Ok(response);
        }
        // shortcut: serde_yaml's Value keeps the key order of the objects
        // (upstream iterates them in order), but refuses duplicate keys
        let json: Value =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let items = if self.results_query.is_empty() {
            Some(&json)
        } else {
            query(&json, &self.results_query).into_iter().next()
        };
        let category = self.base.categories().first().cloned().unwrap_or_default();
        for item in items.and_then(Value::as_sequence).into_iter().flatten() {
            let first = |path: &str| query(item, path).first().map(|value| to_string(value));
            let (Some(url), Some(title)) = (first(&self.url_query), first(&self.title_query))
            else {
                continue;
            };
            let filter = |text: String, html: bool| if html { html_to_text(&text) } else { text };
            let content = first(&self.content_query).unwrap_or_default();
            let mut result = SearchResult::new(
                format!("{}{url}", self.url_prefix),
                filter(title, self.title_html_to_text),
                filter(content, self.content_html_to_text),
            );
            result.thumbnail = self
                .thumbnail_query
                .as_deref()
                .and_then(first)
                .map(|thumbnail| format!("{}{thumbnail}", self.thumbnail_prefix));
            result.category = category.clone();
            response.results.push(result);
        }
        if !self.suggestion_query.is_empty() {
            // a list of suggestions is taken apart (upstream would show it as one)
            response.suggestions = query(&json, &self.suggestion_query)
                .into_iter()
                .flat_map(|value| match value {
                    Value::Sequence(items) => items.iter().map(to_string).collect(),
                    other => vec![to_string(other)],
                })
                .collect();
        }
        Ok(response)
    }
}

#[async_trait]
impl Engine for JsonEngine {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "json_engine"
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
    use std::sync::Arc;

    fn settings(yaml: &str) -> EngineSettings {
        serde_yaml::from_str(yaml).unwrap()
    }

    fn context(query: &str, pageno: usize) -> SearchContext {
        SearchContext {
            query: query.into(),
            pageno,
            safesearch: sxn_core::SafeSearch::Off,
            time_range: None,
            language: "de-DE".into(),
            locale: None,
            http: Arc::new(sxn_core::http::HttpClient::new(&Default::default()).unwrap()),
            deadline: None,
            params: Default::default(),
            settings: Arc::new(EngineSettings::default()),
        }
    }

    #[test]
    fn the_format_strings_follow_python() {
        let args = [("query", "a+b"), ("pageno", "2")];
        assert_eq!(
            format("x?q={query}&p={pageno}", &args).unwrap(),
            "x?q=a+b&p=2"
        );
        assert_eq!(
            format("{{\"q\": \"{query}\"}}", &args).unwrap(),
            "{\"q\": \"a+b\"}"
        );
        assert!(format("{nope}", &args).is_err());
    }

    #[test]
    fn the_request_follows_upstream() {
        let request = Request::new(
            &settings(
                "name: t
search_url: https://example.org/?q={query}&p={pageno}&l={lang}{time_range}{safe_search}
paging: true
page_size: 20
first_page_num: 0
time_range_url: '&days={time_range_val}'
time_range_map: {day: 1, week: 7}
safe_search_map: {0: '&safe=off', 2: '&safe=on'}
method: post
request_body: 'q={query}'
",
            ),
            true,
        )
        .unwrap();
        let mut ctx = context("a b&c", 3);
        ctx.time_range = Some(sxn_core::TimeRange::Week);
        let (url, body) = request.build(&ctx).unwrap();
        assert_eq!(
            url,
            "https://example.org/?q=a+b%26c&p=40&l=de&days=7&safe=off"
        );
        assert_eq!(body.as_deref(), Some("q=a b&c"));
        assert_eq!(request.method, reqwest::Method::POST);

        // json_engine maps only a safe search level above 0; all -> lang_all
        let request = Request::new(
            &settings("name: t\nsearch_url: 'x{safe_search}{lang}{pageno}'\nsend_page_num_on_first_page: false"),
            false,
        )
        .unwrap();
        let mut ctx = context("q", 1);
        ctx.language = "all".into();
        assert_eq!(request.build(&ctx).unwrap().0, "xen");
        ctx.safesearch = sxn_core::SafeSearch::Strict;
        assert_eq!(request.build(&ctx).unwrap().0, "x&filter=stricten");
    }

    #[test]
    fn the_query_finds_keys_at_any_depth() {
        let json: Value = serde_json::from_str(
            r#"{"meta": {"url": "first"}, "items": [{"url": "a", "t": {"$": "x"}}, {"url": "b"}]}"#,
        )
        .unwrap();
        let urls: Vec<String> = query(&json, "url").into_iter().map(to_string).collect();
        assert_eq!(urls, ["first", "a", "b"]);
        assert_eq!(to_string(query(&json, "items/1/url")[0]), "b");
        assert_eq!(to_string(query(&json, "t/$")[0]), "x");
        assert!(query(&json, "nothing").is_empty());
    }

    #[test]
    fn a_response_becomes_results() {
        let engine = JsonEngine::new(settings(
            "name: t
categories: [it]
search_url: https://example.org/?q={query}
results_query: data/list
url_query: link
url_prefix: https://example.org
title_query: title
content_query: intro
thumbnail_query: img
title_html_to_text: true
suggestion_query: related
",
        ))
        .unwrap();
        let response = engine
            .parse(
                r#"{"data": {"list": [
                    {"link": "/a", "title": "<b>A</b> &amp; B", "intro": "text", "img": "//i/1.png"},
                    {"title": "no url"},
                    {"link": "/c", "title": 3}
                ]}, "related": ["x", "y"]}"#,
            )
            .unwrap();
        assert_eq!(response.results.len(), 2);
        let first = &response.results[0];
        assert_eq!(first.url, "https://example.org/a");
        assert_eq!(first.title, "A & B");
        assert_eq!(first.content, "text");
        assert_eq!(first.thumbnail.as_deref(), Some("//i/1.png"));
        assert_eq!(first.category, "it");
        assert_eq!(response.results[1].title, "3");
        assert_eq!(response.results[1].content, "");
        assert_eq!(response.suggestions, ["x", "y"]);
        assert!(JsonEngine::new(settings("name: t\nsearch_url: x\nurl_query: u")).is_err());
    }
}
