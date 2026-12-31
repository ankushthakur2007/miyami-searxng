//! Search operators: `site:`, `filetype:`, `intitle:`, `inurl:`, `before:`,
//! `after:`, `-term` and `"exact phrase"`.
//!
//! The engines that understand the operators get them (`web_query`), the
//! others only get the plain words (`split`); the operators are applied to the
//! results here as well, so they work the same for every engine.

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

/// The operators of a query.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operators {
    /// `site:example.com` — only results of that host.
    pub site: Option<String>,
    /// `filetype:pdf` — only results with that file ending.
    pub filetype: Option<String>,
    /// `intitle:rust` — the title must contain the word.
    pub intitle: Option<String>,
    /// `inurl:docs` — the URL must contain the word.
    pub inurl: Option<String>,
    /// `before:2024-01-01` — the result must be older.
    pub before: Option<String>,
    /// `after:2024-01-01` — the result must be newer.
    pub after: Option<String>,
    /// `-word` — the result must not contain the word.
    pub exclude: Vec<String>,
    /// `"exact phrase"` — the result must contain the phrase.
    pub phrases: Vec<String>,
}

impl Operators {
    /// Is any operator used?
    pub fn is_empty(&self) -> bool {
        self.site.is_none()
            && self.filetype.is_none()
            && self.intitle.is_none()
            && self.inurl.is_none()
            && self.before.is_none()
            && self.after.is_none()
            && self.exclude.is_empty()
            && self.phrases.is_empty()
    }

    /// The operators as a list of "name: value" strings (for the interface).
    pub fn as_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        let mut push = |name: &str, value: &Option<String>| {
            if let Some(value) = value {
                pairs.push((name.to_string(), value.clone()));
            }
        };
        push("site", &self.site);
        push("filetype", &self.filetype);
        push("intitle", &self.intitle);
        push("inurl", &self.inurl);
        push("before", &self.before);
        push("after", &self.after);
        for value in &self.exclude {
            pairs.push(("-".to_string(), value.clone()));
        }
        for value in &self.phrases {
            pairs.push(("\"".to_string(), value.clone()));
        }
        pairs
    }
}

/// Split a query into the plain text and the operators.
pub fn split(query: &str) -> (String, Operators) {
    static SITE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^-?site:(\S+)$").unwrap());
    static FILETYPE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^-?filetype:(\S+)$").unwrap());
    static INTITLE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"(?i)^-?intitle:"?([^"]+)"?$"#).unwrap());
    static INURL: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?i)^-?inurl:"?([^"]+)"?$"#).unwrap());
    static BEFORE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^before:(\S+)$").unwrap());
    static AFTER: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^after:(\S+)$").unwrap());
    static PHRASE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^"([^"]+)"$"#).unwrap());

    let mut operators = Operators::default();
    let mut words: Vec<String> = Vec::new();

    for word in tokenize(query) {
        if let Some(caps) = SITE.captures(&word) {
            let value = caps[1].to_string();
            if word.starts_with('-') {
                operators.exclude.push(value);
            } else {
                operators.site = Some(value);
            }
            continue;
        }
        if let Some(caps) = FILETYPE.captures(&word) {
            operators.filetype = Some(caps[1].to_string());
            continue;
        }
        if let Some(caps) = INTITLE.captures(&word) {
            operators.intitle = Some(caps[1].to_string());
            continue;
        }
        if let Some(caps) = INURL.captures(&word) {
            operators.inurl = Some(caps[1].to_string());
            continue;
        }
        if let Some(caps) = BEFORE.captures(&word) {
            operators.before = Some(caps[1].to_string());
            continue;
        }
        if let Some(caps) = AFTER.captures(&word) {
            operators.after = Some(caps[1].to_string());
            continue;
        }
        if let Some(caps) = PHRASE.captures(&word) {
            operators.phrases.push(caps[1].to_string());
            continue;
        }
        if let Some(word) = word.strip_prefix('-') {
            if !word.is_empty() {
                operators.exclude.push(word.to_string());
                continue;
            }
        }
        words.push(word.to_string());
    }

    (words.join(" "), operators)
}

/// The query for the engines that understand the web operators: unchanged
/// (like upstream), except `before:` / `after:` that most engines would search
/// as words; the results are filtered by them here anyway.
pub fn web_query(query: &str) -> String {
    let is_date = |word: &str| {
        let word = word.to_ascii_lowercase();
        ["before:", "after:"]
            .iter()
            .any(|prefix| word.len() > prefix.len() && word.starts_with(prefix))
    };
    tokenize(query)
        .into_iter()
        .filter(|word| !is_date(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Split a query into words, keeping the quoted parts together.
fn tokenize(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;

    for character in query.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                current.push(character);
            }
            ' ' if !quoted => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Does the result match the operators?
pub fn matches(
    operators: &Operators,
    url: &str,
    title: &str,
    content: &str,
    published: Option<&str>,
) -> bool {
    let haystack = format!("{title} {content}").to_lowercase();

    if let Some(site) = &operators.site {
        let site = site.to_lowercase();
        let host = url::Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(|host| host.to_lowercase()))
            .unwrap_or_default();
        let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
        if !host.contains(&site) {
            return false;
        }
    }

    if let Some(filetype) = &operators.filetype {
        let ending = url
            .rsplit('/')
            .next()
            .and_then(|name| name.rsplit('.').next())
            .unwrap_or("")
            .to_lowercase();
        if !ending.contains(&filetype.to_lowercase()) {
            return false;
        }
    }

    if let Some(intitle) = &operators.intitle {
        if !title.to_lowercase().contains(&intitle.to_lowercase()) {
            return false;
        }
    }

    if let Some(inurl) = &operators.inurl {
        if !url.to_lowercase().contains(&inurl.to_lowercase()) {
            return false;
        }
    }

    for word in &operators.exclude {
        if haystack.contains(&word.to_lowercase()) {
            return false;
        }
    }

    for phrase in &operators.phrases {
        if !haystack.contains(&phrase.to_lowercase()) {
            return false;
        }
    }

    if let Some(before) = &operators.before {
        if let Some(date) = published {
            if date >= before.as_str() {
                return false;
            }
        }
    }
    if let Some(after) = &operators.after {
        if let Some(date) = published {
            if date <= after.as_str() {
                return false;
            }
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_operators() {
        let (query, operators) =
            split("rust site:rust-lang.org filetype:pdf -game \"hello world\"");
        assert_eq!(query, "rust");
        assert_eq!(operators.site.as_deref(), Some("rust-lang.org"));
        assert_eq!(operators.filetype.as_deref(), Some("pdf"));
        assert_eq!(operators.exclude, vec!["game".to_string()]);
        assert_eq!(operators.phrases, vec!["hello world".to_string()]);
    }

    #[test]
    fn the_web_query_keeps_the_operators_but_the_dates() {
        assert_eq!(
            web_query("rust  site:github.com \"exact words\" -game before:2024-01-01 AFTER:2020"),
            "rust site:github.com \"exact words\" -game"
        );
        assert_eq!(web_query("before: the war"), "before: the war");
    }

    #[test]
    fn keeps_a_plain_query() {
        let (query, operators) = split("how to reverse a linked list");
        assert_eq!(query, "how to reverse a linked list");
        assert!(operators.is_empty());
    }

    #[test]
    fn filters_by_site() {
        let (_, operators) = split("rust site:rust-lang.org");
        assert!(matches(
            &operators,
            "https://rust-lang.org/",
            "Rust",
            "",
            None
        ));
        assert!(!matches(
            &operators,
            "https://example.com/",
            "Rust",
            "",
            None
        ));
    }

    #[test]
    fn filters_by_filetype_and_exclusions() {
        let (_, operators) = split("report filetype:pdf -secret");
        assert!(matches(
            &operators,
            "https://example.com/report.pdf",
            "Report",
            "",
            None
        ));
        assert!(!matches(
            &operators,
            "https://example.com/report.pdf",
            "Report",
            "a secret",
            None
        ));
    }
}
