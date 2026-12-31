//! Small helpers shared by core and engine crates.

use base64::Engine as _;
use once_cell::sync::Lazy;
use regex::Regex;
use url::Url;

/// Decode an HTTP Basic authorization header and extract its password.
pub fn basic_auth_password(header: &str) -> Option<String> {
    let (scheme, value) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .ok()?;
    let credentials = String::from_utf8(decoded).ok()?;
    credentials
        .split_once(':')
        .map(|(_, password)| password.to_string())
}

/// Remove HTML tags and collapse whitespace, decoding the common entities.
pub fn html_to_text(input: &str) -> String {
    static TAG: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
    static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"[ \t\r\n\u{00a0}]+").unwrap());
    static SCRIPT: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"(?is)<script[^>]*>.*?</script>").unwrap());
    static STYLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<style[^>]*>.*?</style>").unwrap());

    let cleaned = SCRIPT.replace_all(input, " ");
    let cleaned = STYLE.replace_all(&cleaned, " ");
    let cleaned = TAG.replace_all(&cleaned, " ");
    let cleaned = html_unescape(&cleaned);
    let cleaned = WS.replace_all(&cleaned, " ");
    cleaned.trim().to_string()
}

/// Decode the HTML entities that occur in search engine snippets.
pub fn html_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '&' {
            if let Some(end) = bytes[i..].iter().position(|c| *c == ';') {
                if end <= 10 {
                    let entity: String = bytes[i + 1..i + end].iter().collect();
                    if let Some(decoded) = decode_entity(&entity) {
                        out.push_str(&decoded);
                        i += end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".into()),
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        "nbsp" => Some("\u{00a0}".into()),
        "hellip" => Some("\u{2026}".into()),
        "mdash" => Some("\u{2014}".into()),
        "ndash" => Some("\u{2013}".into()),
        "laquo" => Some("\u{00ab}".into()),
        "raquo" => Some("\u{00bb}".into()),
        "lsquo" => Some("\u{2018}".into()),
        "rsquo" => Some("\u{2019}".into()),
        "ldquo" => Some("\u{201c}".into()),
        "rdquo" => Some("\u{201d}".into()),
        "copy" => Some("\u{00a9}".into()),
        "reg" => Some("\u{00ae}".into()),
        "trade" => Some("\u{2122}".into()),
        "deg" => Some("\u{00b0}".into()),
        "euro" => Some("\u{20ac}".into()),
        "pound" => Some("\u{00a3}".into()),
        "yen" => Some("\u{00a5}".into()),
        "middot" => Some("\u{00b7}".into()),
        "bull" => Some("\u{2022}".into()),
        "times" => Some("\u{00d7}".into()),
        "divide" => Some("\u{00f7}".into()),
        other => {
            if let Some(num) = other
                .strip_prefix("#x")
                .or_else(|| other.strip_prefix("#X"))
            {
                u32::from_str_radix(num, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            } else if let Some(num) = other.strip_prefix('#') {
                num.parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            } else {
                None
            }
        }
    }
}

/// Normalize a URL so that results pointing at the same page are merged.
pub fn normalize_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(mut parsed) = Url::parse(trimmed) else {
        return trimmed.to_ascii_lowercase();
    };

    // Drop the fragment, it never identifies a distinct document.
    parsed.set_fragment(None);

    // Lowercase the scheme + host (already done by the url crate) and strip
    // a trailing "www." from the host.
    if let Some(host) = parsed.host_str().map(|h| h.to_string()) {
        let stripped = host.strip_prefix("www.").unwrap_or(&host).to_string();
        let _ = parsed.set_host(Some(&stripped));
    }

    // Remove common tracking parameters.
    let mut kept: Vec<(String, String)> = Vec::new();
    for (key, value) in parsed.query_pairs() {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("utm_")
            || matches!(
                lower.as_str(),
                "fbclid" | "gclid" | "msclkid" | "mc_cid" | "mc_eid" | "ref" | "ref_src" | "igshid"
            )
        {
            continue;
        }
        kept.push((key.to_string(), value.to_string()));
    }
    if kept.is_empty() {
        parsed.set_query(None);
    } else {
        let mut serializer = parsed.query_pairs_mut();
        serializer.clear();
        for (k, v) in kept {
            serializer.append_pair(&k, &v);
        }
        drop(serializer);
    }

    // Trailing slash normalization (except for the root path).
    let path = parsed.path().to_string();
    if path.len() > 1 && path.ends_with('/') {
        let trimmed_path = path.trim_end_matches('/').to_string();
        parsed.set_path(if trimmed_path.is_empty() {
            "/"
        } else {
            &trimmed_path
        });
    }

    parsed.to_string()
}

/// A ClearURLs provider: the URLs it applies to, its exceptions and the
/// tracker arguments it removes.
struct TrackerRule {
    url: Regex,
    exceptions: Option<Regex>,
    args: Regex,
}

/// The ClearURLs rules, the list upstream downloads at start-up
/// (https://rules2.clearurls.xyz/data.minify.json).
static TRACKER_RULES: Lazy<Vec<TrackerRule>> = Lazy::new(|| {
    #[derive(serde::Deserialize)]
    struct Provider {
        #[serde(rename = "urlPattern")]
        url_pattern: String,
        #[serde(default)]
        exceptions: Option<Vec<String>>,
        #[serde(default)]
        rules: Option<Vec<String>>,
    }
    #[derive(serde::Deserialize)]
    struct Rules {
        providers: std::collections::BTreeMap<String, Provider>,
    }

    // the patterns are javascript regular expressions: a pattern the regex
    // crate cannot compile is skipped
    fn any_of(patterns: &[String], whole: bool) -> Option<Regex> {
        let valid: Vec<String> = patterns
            .iter()
            .filter(|pattern| Regex::new(pattern).is_ok())
            .map(|pattern| format!("(?:{pattern})"))
            .collect();
        if valid.is_empty() {
            return None;
        }
        let end = if whole { "$" } else { "" };
        regex::RegexBuilder::new(&format!("^(?:{}){end}", valid.join("|")))
            .case_insensitive(true)
            .build()
            .ok()
    }

    let rules: Rules = serde_json::from_str(include_str!("../clearurls.json"))
        .expect("the embedded ClearURLs rules are valid json");
    rules
        .providers
        .into_values()
        .filter_map(|provider| {
            Some(TrackerRule {
                url: any_of(&[provider.url_pattern], false)?,
                exceptions: any_of(&provider.exceptions.unwrap_or_default(), false),
                args: any_of(&provider.rules.unwrap_or_default(), true)?,
            })
        })
        .collect()
});

/// Compile the ClearURLs rules now: the first search would wait for them
/// so the first request does not wait for rule initialization.
pub fn warm_up() {
    Lazy::force(&TRACKER_RULES);
}

/// Remove the tracker arguments from the query of a URL (upstream
/// `TrackerPatternsDB.clean_url`).
///
/// Unlike upstream the rest of the URL stays byte-identical, and a rule has to
/// match the whole argument name like in ClearURLs (upstream's prefix match
/// also removes `mcode` for the rule `[a-z]?mc`).
pub fn remove_tracker_args(url: &str) -> String {
    let (head, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
    let Some((base, query)) = head.split_once('?') else {
        return url.to_string();
    };
    let mut args: Vec<&str> = query.split('&').collect();
    let mut current = url.to_string();
    for rule in TRACKER_RULES.iter() {
        if args.is_empty() {
            break;
        }
        // the url (and the exceptions) are matched against the cleaned url
        if !rule.url.is_match(&current)
            || rule
                .exceptions
                .as_ref()
                .is_some_and(|exceptions| exceptions.is_match(&current))
        {
            continue;
        }
        let before = args.len();
        args.retain(|arg| !rule.args.is_match(arg.split('=').next().unwrap_or(arg)));
        if args.len() != before {
            current = if args.is_empty() {
                format!("{base}{fragment}")
            } else {
                format!("{base}?{}{fragment}", args.join("&"))
            };
        }
    }
    current
}

/// Build a key that identifies the document a URL points to.
///
/// Used to merge results of different engines that point at the same page:
/// the scheme, `www.`, a mobile host (`m.`, `en.m.wikipedia.org`), an AMP
/// version, a trailing slash or `index.html`, the order of the parameters
/// and the tracking parameters do not make another page.
pub fn dedup_key(url: &str) -> String {
    let Ok(parsed) = Url::parse(url.trim()) else {
        return url.trim().to_lowercase();
    };
    let host = parsed.host_str().unwrap_or_default().to_lowercase();
    let mut labels: Vec<&str> = host.split('.').collect();
    // `www.`, `amp.` and a mobile label, never the domain itself
    while labels.len() > 2 && ["www", "amp"].contains(&labels[0]) {
        labels.remove(0);
    }
    let last_two = labels.len().saturating_sub(2);
    let mut index = 0;
    labels.retain(|label| {
        index += 1;
        index > last_two || !["m", "mobile"].contains(label)
    });
    let host = labels.join(".");

    let mut path = percent_encoding::percent_decode_str(parsed.path())
        .decode_utf8_lossy()
        .to_string();
    for suffix in ["/index.html", "/index.htm", "/index.php", "/amp", "/amp/"] {
        if let Some(stripped) = path.strip_suffix(suffix) {
            path = stripped.to_string();
        }
    }
    while path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    if path.is_empty() {
        path.push('/');
    }

    let mut query: Vec<String> = parsed
        .query_pairs()
        .filter(|(key, _)| !is_tracking_parameter(key))
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    query.sort();

    if query.is_empty() {
        format!("{host}{path}")
    } else {
        format!("{host}{path}?{}", query.join("&"))
    }
}

/// The parameters that only tell a site where the click came from.
fn is_tracking_parameter(key: &str) -> bool {
    const TRACKING: &[&str] = &[
        "fbclid", "gclid", "dclid", "msclkid", "yclid", "mc_cid", "mc_eid", "igshid", "ref_src",
        "amp",
    ];
    let key = key.to_lowercase();
    key.starts_with("utm_") || TRACKING.contains(&key.as_str())
}

/// Extract the registrable domain (best effort) of a URL.
pub fn domain_of(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    Some(
        host.strip_prefix("www.")
            .unwrap_or(host)
            .to_ascii_lowercase(),
    )
}

/// Shorten a text to `max` characters (the last word is kept whole).
pub fn truncate(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map(|(head, _)| head).unwrap_or(&cut);
    let mut out = cut.to_string();
    out.push('\u{2026}');
    out
}

/// Collapse all whitespace sequences into a single space.
pub fn collapse_whitespace(text: &str) -> String {
    static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
    WS.replace_all(text, " ").trim().to_string()
}

/// Percent-encode a string for use in a query string.
pub fn encode_query(value: &str) -> String {
    const QUERY: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(value, QUERY).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags_and_entities() {
        let html = "<div class=\"x\">Hello &amp; <b>world</b></div>";
        assert_eq!(html_to_text(html), "Hello & world");
    }

    #[test]
    fn normalizes_urls() {
        assert_eq!(
            normalize_url("https://www.example.com/path/?utm_source=x&b=2#frag"),
            "https://example.com/path?b=2"
        );
    }

    #[test]
    fn the_same_page_has_the_same_key() {
        let key = dedup_key("https://en.wikipedia.org/wiki/Marie_Curie");
        for url in [
            "http://en.m.wikipedia.org/wiki/Marie_Curie/",
            "https://www.en.wikipedia.org/wiki/Marie_Curie?utm_source=x&fbclid=1",
            "https://en.wikipedia.org/wiki/Marie_Curie/amp",
        ] {
            assert_eq!(dedup_key(url), key, "{url}");
        }
        assert_eq!(
            dedup_key("https://m.youtube.com/"),
            dedup_key("https://www.youtube.com")
        );
        assert_eq!(dedup_key("https://example.org/index.html"), "example.org/");
        assert_eq!(dedup_key("https://example.org"), "example.org/");
        assert_eq!(
            dedup_key("https://a.org/p?b=2&a=1"),
            dedup_key("https://a.org/p?a=1&b=2")
        );
        // a parameter that names the page, a short domain and another path stay
        assert_ne!(
            dedup_key("https://a.org/p?id=1"),
            dedup_key("https://a.org/p?id=2")
        );
        assert_eq!(dedup_key("https://m.co/x"), "m.co/x");
        assert_ne!(dedup_key("https://a.org/x"), dedup_key("https://a.org/y"));
    }

    #[test]
    fn the_embedded_tracker_rules_compile() {
        // the global rules, google, youtube, amazon, facebook, ...
        assert!(TRACKER_RULES.len() > 100, "{}", TRACKER_RULES.len());
    }

    #[test]
    fn removes_only_the_tracker_args() {
        for (url, expected) in [
            // www., the trailing slash and the fragment stay
            (
                "https://www.example.com/path/?utm_source=x&b=2#frag",
                "https://www.example.com/path/?b=2#frag",
            ),
            // no argument left: no "?" either
            (
                "https://example.com/a?utm_medium=x&fbclid=y#top",
                "https://example.com/a#top",
            ),
            // the rules of a site
            (
                "https://www.youtube.com/watch?v=abc&si=xyz",
                "https://www.youtube.com/watch?v=abc",
            ),
            (
                "https://www.google.com/search?q=rust&ved=1&ei=2",
                "https://www.google.com/search?q=rust",
            ),
            // a rule matches the whole name ("[a-z]?mc" is not "mcode")
            (
                "https://example.com/?mcode=1&mc=2",
                "https://example.com/?mcode=1",
            ),
            // an exception of the global rules
            (
                "https://github.com/a/b?utm_source=x",
                "https://github.com/a/b?utm_source=x",
            ),
            // nothing to remove: byte-identical, encoding included
            (
                "https://www.example.com/x/?q=a+b%20c&y=%7e#f",
                "https://www.example.com/x/?q=a+b%20c&y=%7e#f",
            ),
            // a "?" inside the fragment is not a query
            (
                "https://example.com/#a?utm_source=x",
                "https://example.com/#a?utm_source=x",
            ),
            ("not a url", "not a url"),
        ] {
            assert_eq!(remove_tracker_args(url), expected, "{url}");
        }
    }

    #[test]
    fn encodes_query() {
        assert_eq!(encode_query("a b&c"), "a%20b%26c");
    }
}
