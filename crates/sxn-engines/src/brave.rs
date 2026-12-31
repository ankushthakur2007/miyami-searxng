//! Brave images, videos and news (upstream brave.py with `brave_category`
//! images, videos or news): the results are in the SvelteKit data of the page,
//! a JavaScript literal ([`page_data`]).

use std::collections::HashMap;

use async_trait::async_trait;
use serde_json::{Map, Number, Value};

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Image, ResultKind, SearchResult, Video};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;
use sxn_core::SafeSearch;

use crate::general::{brave_cookie, Base};

/// A Brave category other than the web search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BraveCategory {
    Images,
    Videos,
    News,
}

impl BraveCategory {
    fn path(self) -> &'static str {
        match self {
            Self::Images => "images",
            Self::Videos => "videos",
            Self::News => "news",
        }
    }
}

/// Brave images, videos or news.
pub struct BraveMedia {
    base: Base,
    category: BraveCategory,
}

impl BraveMedia {
    pub fn new(settings: EngineSettings, category: BraveCategory) -> Self {
        Self {
            base: Base::new(settings),
            category,
        }
    }

    /// The results of a page (upstream `_parse_results`).
    pub fn parse(&self, body: &str) -> EngineResult<Vec<SearchResult>> {
        let data = page_data(body).ok_or(EngineError::Parse("no brave data".into()))?;
        let data = &data[1]["data"];
        if data["noResults"].as_bool() == Some(true) {
            return Ok(Vec::new());
        }
        // news has no `body` level (upstream `_get_response_data`)
        let response = match self.category {
            BraveCategory::News => &data["response"]["news"],
            _ => &data["body"]["response"],
        };
        let items = response["results"]
            .as_array()
            .ok_or(EngineError::Parse("no brave results".into()))?;
        Ok(items.iter().filter_map(|item| self.result(item)).collect())
    }

    fn result(&self, item: &Value) -> Option<SearchResult> {
        let text = |value: &Value| match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        };
        let url = item["url"].as_str().filter(|url| url.starts_with("http"))?;
        let thumbnail = item["thumbnail"]["src"].as_str().map(str::to_string);
        let mut result = SearchResult::new(url, text(&item["title"]), "");
        result.thumbnail = thumbnail;
        match self.category {
            BraveCategory::Images => {
                let properties = &item["properties"];
                let (width, height) = (text(&properties["width"]), text(&properties["height"]));
                result.category = "images".into();
                result.img_src = properties["url"].as_str().map(str::to_string);
                let resolution = if width.is_empty() || height.is_empty() {
                    String::new()
                } else {
                    format!("{width} x {height}")
                };
                result.kind = ResultKind::Image(Image {
                    resolution,
                    source: text(&item["source"]),
                    ..Default::default()
                });
            }
            BraveCategory::Videos => {
                let video = &item["video"];
                result.category = "videos".into();
                result.content = text(&item["description"]);
                result.kind = ResultKind::Video(Video {
                    length: text(&video["duration"]),
                    views: text(&video["views"]),
                    author: text(&video["creator"]),
                });
            }
            BraveCategory::News => {
                result.category = "news".into();
                result.content = text(&item["description"]);
            }
        }
        // upstream reads `age` with dateutil: a relative age ("2 days ago")
        // is no date, an ISO page age is
        let dates = [&item["page_age"], &item["age"]];
        result.published_date = dates
            .into_iter()
            .filter_map(Value::as_str)
            .find(|date| {
                let day = date.get(..10).unwrap_or_default();
                jiff::civil::Date::strptime("%Y-%m-%d", day).is_ok()
            })
            .map(str::to_string);
        Some(result)
    }
}

#[async_trait]
impl Engine for BraveMedia {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        match self.category {
            BraveCategory::Images => "brave images",
            BraveCategory::Videos => "brave videos",
            BraveCategory::News => "brave news",
        }
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // upstream: no paging and no time range outside the web search
        let url = format!(
            "https://search.brave.com/{}?q={}&source=web",
            self.category.path(),
            encode_query(&ctx.query)
        );
        let cookie = format!(
            "safesearch={}; {}",
            brave_safesearch(ctx.safesearch),
            brave_cookie(&self.base.traits, ctx.searxng_locale())
        );
        let body = ctx
            .http
            .get_text_with_headers(&url, &[("Cookie", &cookie)])
            .await?;
        Ok(EngineResponse::with_results(self.parse(&body)?))
    }
}

/// The `safesearch` cookie of Brave.
pub fn brave_safesearch(level: SafeSearch) -> &'static str {
    match level {
        SafeSearch::Off => "off",
        SafeSearch::Moderate => "moderate",
        SafeSearch::Strict => "strict",
    }
}

/// The SvelteKit data of a Brave page (upstream `extract_json_data`): the
/// array after `data: ` in `kit.start(...)`, each entry an object literal or
/// an IIFE that returns one.
pub fn page_data(html: &str) -> Option<Value> {
    let start = html.find("data: [")? + "data: ".len();
    let mut parser = Js {
        src: html,
        pos: start,
        depth: 0,
        remaining_values: 100_000,
        remaining_expansion: 16 * 1024 * 1024,
        vars: HashMap::new(),
    };
    parser.value()
}

/// A parser of JavaScript literals: objects with bare keys, strings in any
/// quotes, `void 0`, and `(function(a,b){return {...}}(1,"x"))` whose
/// parameters are bound to the arguments.  An unknown name is `null`.
struct Js<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    remaining_values: usize,
    remaining_expansion: usize,
    vars: HashMap<String, (Value, usize)>,
}

impl Js<'_> {
    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn skip_ws(&mut self) {
        let rest = self.rest();
        self.pos += rest.len() - rest.trim_start().len();
    }

    /// Skip `token` (after white space); false when it is not next.
    fn eat(&mut self, token: &str) -> bool {
        self.skip_ws();
        let found = self.rest().starts_with(token);
        if found {
            self.pos += token.len();
        }
        found
    }

    fn name(&mut self) -> String {
        self.skip_ws();
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(rest.len());
        let name = rest[..end].to_string();
        self.pos += end;
        name
    }

    fn value(&mut self) -> Option<Value> {
        // The remote page is untrusted. Bound recursion and the number of
        // values visited (an IIFE's body is parsed twice).
        if self.depth >= 128 || self.remaining_values == 0 {
            return None;
        }
        self.depth += 1;
        self.remaining_values -= 1;
        let result = self.parse_value();
        self.depth -= 1;
        result
    }

    fn parse_value(&mut self) -> Option<Value> {
        self.skip_ws();
        match self.peek()? {
            '{' => self.object(),
            '[' => {
                self.pos += 1;
                let items = self.list(']')?;
                Some(Value::Array(items))
            }
            '"' | '\'' | '`' => self.string().map(Value::String),
            '(' => self.iife(),
            c if c.is_ascii_digit() || c == '-' || c == '.' => self.number(),
            _ => {
                let name = self.name();
                Some(match name.as_str() {
                    "" => return None,
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    "void" => {
                        self.value()?;
                        Value::Null
                    }
                    _ => match self.vars.get(&name) {
                        Some((value, size)) => {
                            // A page can reuse a large argument thousands of
                            // times. Limit the amount of cloned JSON.
                            self.remaining_expansion =
                                self.remaining_expansion.checked_sub(*size)?;
                            value.clone()
                        }
                        None => Value::Null,
                    },
                })
            }
        }
    }

    /// The values up to `close` (a trailing comma is allowed).
    fn list(&mut self, close: char) -> Option<Vec<Value>> {
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek()? == close {
                self.pos += 1;
                return Some(items);
            }
            items.push(self.value()?);
            if !self.eat(",") && self.peek() != Some(close) {
                return None;
            }
        }
    }

    fn object(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut map = Map::new();
        loop {
            self.skip_ws();
            let key = match self.peek()? {
                '}' => {
                    self.pos += 1;
                    return Some(Value::Object(map));
                }
                '"' | '\'' | '`' => self.string()?,
                _ => self.name(),
            };
            if key.is_empty() || !self.eat(":") {
                return None;
            }
            let value = self.value()?;
            map.insert(key, value);
            if !self.eat(",") && self.peek() != Some('}') {
                return None;
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        let mut chars = self.rest().char_indices().skip(1);
        let mut text = String::new();
        while let Some((at, c)) = chars.next() {
            if c == quote {
                self.pos += at + c.len_utf8();
                return Some(text);
            }
            if c != '\\' {
                text.push(c);
                continue;
            }
            let (_, escaped) = chars.next()?;
            let hex = |chars: &mut dyn Iterator<Item = (usize, char)>, digits| {
                let code: String = chars.take(digits).map(|(_, c)| c).collect();
                u32::from_str_radix(&code, 16).ok()
            };
            match escaped {
                'n' => text.push('\n'),
                't' => text.push('\t'),
                'r' => text.push('\r'),
                'b' => text.push('\u{8}'),
                'f' => text.push('\u{c}'),
                'v' => text.push('\u{b}'),
                '0' => text.push('\0'),
                'x' => text.push(char::from_u32(hex(&mut chars, 2)?)?),
                'u' => {
                    let mut code = hex(&mut chars, 4)?;
                    // a surrogate pair: `😀`
                    if (0xD800..0xDC00).contains(&code) {
                        chars.next();
                        chars.next();
                        let low = hex(&mut chars, 4)?;
                        code = 0x10000 + ((code - 0xD800) << 10) + (low.checked_sub(0xDC00)?);
                    }
                    text.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                }
                '\n' => {}
                other => text.push(other),
            }
        }
        None
    }

    fn number(&mut self) -> Option<Value> {
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(rest.len());
        let literal = rest[..end].to_string();
        self.pos += end;
        if let Ok(integer) = literal.parse::<i64>() {
            return Some(Value::Number(integer.into()));
        }
        let float = literal.parse::<f64>().ok()?;
        Some(Number::from_f64(float).map_or(Value::Null, Value::Number))
    }

    /// `(function(a,b){return VALUE}(x,y))` or `(function(a,b){return VALUE})(x,y)`.
    fn iife(&mut self) -> Option<Value> {
        self.pos += 1;
        if !self.eat("function") || !self.eat("(") {
            return None;
        }
        let mut params = Vec::new();
        while !self.eat(")") {
            params.push(self.name());
            if !self.eat(",") && self.peek() != Some(')') {
                return None;
            }
        }
        if !self.eat("{") || !self.eat("return") {
            return None;
        }
        // the body is read twice: to find the arguments, then with them
        let body = self.pos;
        self.value()?;
        self.eat(";");
        if !self.eat("}") {
            return None;
        }
        let outer = self.eat(")");
        if !self.eat("(") {
            return None;
        }
        let args = self.list(')')?;
        if !outer && !self.eat(")") {
            return None;
        }
        let end = self.pos;
        let vars = params
            .into_iter()
            .zip(args)
            .map(|(name, value)| {
                let size = expansion_size(&value, 0)?;
                Some((name, (value, size)))
            })
            .collect::<Option<HashMap<_, _>>>()?;
        let outer_vars = std::mem::replace(&mut self.vars, vars);
        self.pos = body;
        let value = self.value();
        self.vars = outer_vars;
        self.pos = end;
        value
    }
}

/// Estimate the memory cost of a value that will be cloned from an IIFE's
/// argument. The decoded tree must also have bounded nesting.
fn expansion_size(value: &Value, depth: usize) -> Option<usize> {
    if depth >= 128 {
        return None;
    }
    let children = match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().try_fold(0, |size, item| {
            Some(size + expansion_size(item, depth + 1)?)
        })?,
        Value::Object(map) => map.iter().try_fold(0, |size, (key, value)| {
            Some(size + key.len() + expansion_size(value, depth + 1)?)
        })?,
        _ => 0,
    };
    Some(children + std::mem::size_of::<Value>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_literals_become_json() {
        let page = r#"kit.start(app, element, {node_ids: [0, 2], data: [{type:"data",data:null},(function(a,b){return {type:"data",data:{n:-1.5e2,s:'it\'s é\x41',t:`x`,u:void 0,v:a,w:[b,b,],"q k":true}};}(5,"five")),(function(c){return {x:c}})({y:1})]})"#;
        let data = page_data(page).unwrap();
        assert_eq!(data[0], serde_json::json!({"type": "data", "data": null}));
        let second = &data[1]["data"];
        assert_eq!(second["n"], -150.0);
        assert_eq!(second["s"], "it's \u{e9}A");
        assert_eq!(second["t"], "x");
        assert_eq!(second["u"], Value::Null);
        assert_eq!(second["v"], 5);
        assert_eq!(second["w"], serde_json::json!(["five", "five"]));
        assert_eq!(second["q k"], true);
        assert_eq!(data[2]["x"]["y"], 1);
    }

    #[test]
    fn an_unbalanced_page_is_no_data() {
        assert_eq!(page_data("data: [{a:1}"), None);
        assert_eq!(page_data("no data"), None);
        assert_eq!(page_data("data: [1 2]"), None);
        assert_eq!(page_data("data: [{a:1 b:2}]"), None);
    }

    #[test]
    fn deeply_nested_data_is_rejected() {
        let page = format!("data: {}0{}", "[".repeat(1024), "]".repeat(1024));
        assert_eq!(page_data(&page), None);
    }

    #[test]
    fn repeated_arguments_cannot_expand_without_bound() {
        let page = format!(
            "data: [(function(a){{return [{}]}}(\"{}\"))]",
            "a,".repeat(8192),
            "x".repeat(4096)
        );
        assert_eq!(page_data(&page), None);
    }
}
