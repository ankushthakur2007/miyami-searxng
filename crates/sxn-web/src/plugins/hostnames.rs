//! The hostnames plugin (upstream `plugins/hostnames.py`): rewrite the host
//! of the URLs, remove results or change their priority by the host, with
//! the regular expressions of the `hostnames:` section of the settings.

use async_trait::async_trait;
use regex::{NoExpand, Regex};
use serde_yaml::Value;
use sxn_core::model::{SearchResponse, SearchResult};

use super::{Plugin, PluginInfo, PluginRequest};

/// Rewrite hostnames, remove results or prioritize them.
pub struct Hostnames {
    replace: Vec<(Regex, String)>,
    remove: Vec<Regex>,
    high: Vec<Regex>,
    low: Vec<Regex>,
}

impl Hostnames {
    /// The rules of the `hostnames:` section; none: no section, no plugin
    /// (upstream `init`).  An invalid expression is skipped with a warning.
    pub fn from_settings(section: &Value) -> Option<Self> {
        let empty = match section {
            Value::Null => true,
            Value::Mapping(map) => map.is_empty(),
            _ => false,
        };
        if empty {
            return None;
        }
        let compile = |pattern: &str| match Regex::new(pattern) {
            Ok(regex) => Some(regex),
            Err(error) => {
                tracing::warn!("hostnames: invalid expression {pattern:?}: {error}");
                None
            }
        };
        let list = |key: &str| -> Vec<Regex> {
            match section.get(key) {
                Some(Value::Sequence(items)) => items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter_map(compile)
                    .collect(),
                Some(Value::Mapping(map)) => map
                    .keys()
                    .filter_map(Value::as_str)
                    .filter_map(compile)
                    .collect(),
                other => external(key, other),
            }
        };
        let replace = match section.get("replace") {
            Some(Value::Mapping(map)) => map
                .iter()
                .filter_map(|(pattern, target)| {
                    Some((compile(pattern.as_str()?)?, target.as_str()?.to_string()))
                })
                .collect(),
            other => {
                external("replace", other);
                Vec::new()
            }
        };
        Some(Self {
            replace,
            remove: list("remove"),
            high: list("high_priority"),
            low: list("low_priority"),
        })
    }

    /// The URL after the rules: `None` drops it (upstream `filter_url_field`).
    fn filter(&self, url: &str) -> Option<String> {
        let (start, end) = netloc(url);
        let host = &url[start..end];
        if self.remove.iter().any(|pattern| pattern.is_match(host)) {
            return None;
        }
        for (pattern, replacement) in &self.replace {
            let Some(found) = pattern.captures(host) else {
                continue;
            };
            // `(?P<sub>.*)\.example\.com` -> `<sub>.example.org`
            let mut replacement = replacement.clone();
            for name in pattern.capture_names().flatten() {
                let value = found.name(name).map_or("", |m| m.as_str());
                replacement = replacement.replace(&format!("<{name}>"), value);
            }
            let host = pattern.replace_all(host, NoExpand(&replacement));
            return Some(format!("{}{host}{}", &url[..start], &url[end..]));
        }
        Some(url.to_string())
    }
}

/// `Settings::from_file` resolves external YAML relative to settings.yml.
/// Warn if a caller constructed settings directly from a string.
fn external(key: &str, value: Option<&Value>) -> Vec<Regex> {
    if let Some(Value::String(file)) = value {
        tracing::warn!(
            "hostnames: the {key} rules of the file {file} need a settings file location"
        );
    }
    Vec::new()
}

/// The byte range of the `netloc` (host and port) of an URL.
fn netloc(url: &str) -> (usize, usize) {
    let start = url.find("://").map_or(0, |index| index + 3);
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |index| start + index);
    (start, end)
}

#[async_trait]
impl Plugin for Hostnames {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "hostnames",
            name: "Hostnames plugin",
            description: "Rewrite hostnames and remove or prioritize results based on the hostname",
            preference_section: Some("general"),
            examples: &[],
            keywords: &[],
        }
    }

    fn on_result(&self, _request: &PluginRequest<'_>, result: &mut SearchResult) -> bool {
        let Some(url) = self.filter(&result.url) else {
            return false;
        };
        result.url = url;
        for field in [
            &mut result.img_src,
            &mut result.thumbnail,
            &mut result.iframe_src,
        ] {
            if let Some(url) = field.as_deref().filter(|url| !url.is_empty()) {
                *field = self.filter(url);
            }
        }
        let (start, end) = netloc(&result.url);
        let host = &result.url[start..end];
        if self.low.iter().any(|pattern| pattern.is_match(host)) {
            result.priority = Some("low".into());
        }
        if self.high.iter().any(|pattern| pattern.is_match(host)) {
            result.priority = Some("high".into());
        }
        true
    }

    fn on_response(&self, _request: &PluginRequest<'_>, response: &mut SearchResponse) {
        for infobox in &mut response.infoboxes {
            infobox
                .urls
                .retain_mut(|link| match self.filter(&link.url) {
                    Some(url) => {
                        link.url = url;
                        true
                    }
                    None => false,
                });
        }
        // shortcut: the plugins run on the scored list, so a priority moves
        // the result to the top or the bottom (stable) instead of changing
        // its score; move the plugins before the scoring if that is too coarse
        let rank = |result: &SearchResult| match result.priority.as_deref() {
            Some("high") => 0,
            Some("low") => 2,
            _ => 1,
        };
        response.results.sort_by_key(rank);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin() -> Hostnames {
        let section: Value = serde_yaml::from_str(
            r#"
replace:
  '(.*\.)?youtube\.com$': 'yt.example.com'
  '(?P<sub>.*)\.redd\.it$': '<sub>.teddit.example.com'
remove:
  - '(.*\.)?facebook.com$'
low_priority:
  - '(.*\.)?google(\..*)?$'
high_priority:
  - '(.*\.)?wikipedia.org$'
"#,
        )
        .unwrap();
        Hostnames::from_settings(&section).unwrap()
    }

    #[test]
    fn no_section_no_plugin() {
        assert!(Hostnames::from_settings(&Value::Null).is_none());
    }

    #[test]
    fn the_rules_rewrite_drop_and_rank() {
        let plugin = plugin();
        assert_eq!(
            plugin
                .filter("https://www.youtube.com/watch?v=1")
                .as_deref(),
            Some("https://yt.example.com/watch?v=1")
        );
        assert_eq!(
            plugin.filter("https://i.redd.it/x.png").as_deref(),
            Some("https://i.teddit.example.com/x.png")
        );
        assert_eq!(plugin.filter("https://m.facebook.com/page"), None);
        assert_eq!(
            plugin.filter("https://example.org/a").as_deref(),
            Some("https://example.org/a")
        );

        let mut response = SearchResponse::default();
        for url in [
            "https://www.google.com/a",
            "https://example.org/b",
            "https://en.wikipedia.org/c",
        ] {
            response.results.push(SearchResult::new(url, "", ""));
        }
        let http = sxn_core::http::HttpClient::new(&Default::default()).unwrap();
        let request = super::super::tests::request("x", &http);
        for result in &mut response.results {
            assert!(plugin.on_result(&request, result));
        }
        plugin.on_response(&request, &mut response);
        let urls: Vec<&str> = response.results.iter().map(|r| r.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://en.wikipedia.org/c",
                "https://example.org/b",
                "https://www.google.com/a"
            ]
        );
    }
}
