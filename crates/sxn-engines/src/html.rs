//! Small helpers around the `scraper` crate used by the HTML based engines.

use std::collections::HashMap;
use std::sync::Mutex;

use once_cell::sync::Lazy;
use scraper::{ElementRef, Html, Selector};

static SELECTORS: Lazy<Mutex<HashMap<String, &'static Selector>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Get (and cache) a compiled CSS selector.
pub fn selector(pattern: &str) -> &'static Selector {
    let mut cache = SELECTORS.lock().expect("selector cache poisoned");
    if let Some(selector) = cache.get(pattern) {
        return selector;
    }
    let selector: &'static Selector = Box::leak(Box::new(
        Selector::parse(pattern).expect("invalid CSS selector"),
    ));
    cache.insert(pattern.to_string(), selector);
    selector
}

/// Parse an HTML document.
pub fn parse(body: &str) -> Html {
    Html::parse_document(body)
}

/// Select all elements of a document matching `pattern`.
pub fn select_all<'a>(document: &'a Html, pattern: &str) -> Vec<ElementRef<'a>> {
    document.select(selector(pattern)).collect()
}

/// Select the first element of a document matching `pattern`.
pub fn select_first<'a>(document: &'a Html, pattern: &str) -> Option<ElementRef<'a>> {
    document.select(selector(pattern)).next()
}

/// Select all descendants of `element` matching `pattern`.
pub fn select_all_in<'a>(element: &ElementRef<'a>, pattern: &str) -> Vec<ElementRef<'a>> {
    element.select(selector(pattern)).collect()
}

/// Select the first descendant of `element` matching `pattern`.
pub fn select_first_in<'a>(element: &ElementRef<'a>, pattern: &str) -> Option<ElementRef<'a>> {
    element.select(selector(pattern)).next()
}

/// The (trimmed) text of an element.
pub fn text(element: &ElementRef<'_>) -> String {
    sxn_core::util::html_to_text(&element.text().collect::<Vec<_>>().join(" "))
}

/// An attribute of an element.
pub fn attr(element: &ElementRef<'_>, name: &str) -> Option<String> {
    element.value().attr(name).map(|v| v.to_string())
}

/// Resolve a possibly relative URL against a base URL.
pub fn absolute(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    if let Ok(base) = url::Url::parse(base) {
        if let Ok(joined) = base.join(href) {
            return joined.to_string();
        }
    }
    href.to_string()
}

/// Extract the `uddg` parameter of a DuckDuckGo redirect URL.
pub fn ddg_redirect_url(href: &str) -> Option<String> {
    let href = href.trim_start_matches("//");
    let full = if href.starts_with("http") {
        href.to_string()
    } else {
        format!("https://{href}")
    };
    let parsed = url::Url::parse(&full).ok()?;
    let value = parsed
        .query_pairs()
        .find(|(k, _)| k == "uddg")
        .map(|(_, v)| v.to_string())?;
    Some(value)
}

/// Text of the first element of a document matching `pattern`.
pub fn first_text(document: &Html, pattern: &str) -> Option<String> {
    select_first(document, pattern).map(|e| text(&e))
}

/// Text of the first descendant of `element` matching `pattern`.
pub fn first_text_in(element: &ElementRef<'_>, pattern: &str) -> Option<String> {
    select_first_in(element, pattern).map(|e| text(&e))
}

/// Collect the text of all elements of a document matching `pattern`.
pub fn all_text(document: &Html, pattern: &str) -> Vec<String> {
    select_all(document, pattern)
        .iter()
        .map(|e| text(e))
        .filter(|t| !t.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_html() {
        let doc = parse("<div><a href='/x'>hello</a></div>");
        let link = select_first(&doc, "div a").unwrap();
        assert_eq!(text(&link), "hello");
        assert_eq!(attr(&link, "href").as_deref(), Some("/x"));
    }

    #[test]
    fn selects_relative_to_element() {
        let doc = parse("<div class='a'><span>x</span></div><div class='b'><span>y</span></div>");
        let first = select_first(&doc, "div.a").unwrap();
        let spans = select_all_in(&first, "span");
        assert_eq!(spans.len(), 1);
        assert_eq!(text(&spans[0]), "x");
    }

    #[test]
    fn resolves_absolute_urls() {
        assert_eq!(
            absolute("https://example.com/a/b", "/c"),
            "https://example.com/c".to_string()
        );
    }

    #[test]
    fn extracts_ddg_redirect() {
        let url = "//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fx&rut=abc";
        assert_eq!(
            ddg_redirect_url(url).as_deref(),
            Some("https://example.com/x")
        );
    }
}
