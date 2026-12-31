//! Autocomplete backends (upstream `searx/autocomplete.py`).
//!
//! Every backend is a request (built from the query and the SearXNG locale
//! of the user) and a parser of the answer.  An unknown backend or a failed
//! request gives no suggestions.

use std::hash::{BuildHasher, Hasher};

use serde_json::Value;
use sxn_core::settings::EngineSettings;
use sxn_engines::traits::EngineTraits;

use crate::state::SharedState;

/// The names of the backends (upstream `autocomplete.backends`).
pub const BACKENDS: &[&str] = &[
    "360search",
    "baidu",
    "bing",
    "brave",
    "dbpedia",
    "duckduckgo",
    "google",
    "kagi",
    "mwmbl",
    "naver",
    "privacywall",
    "quark",
    "qwant",
    "seznam",
    "sogou",
    "startpage",
    "swisscows",
    "wikipedia",
    "yandex",
];

/// Ask the backend for suggestions (upstream `search_autocomplete`).
pub async fn suggestions(
    state: &SharedState,
    backend: &str,
    query: &str,
    locale: &str,
) -> Vec<String> {
    let traits = engine_traits(state, backend);
    let Some((url, headers)) = request(backend, query, locale, &traits) else {
        return Vec::new();
    };
    let headers: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    match state
        .search
        .http
        .get_text_with_headers(&url, &headers)
        .await
    {
        Ok(body) => parse(backend, &body),
        Err(error) => {
            tracing::debug!("autocomplete {backend}: {error}");
            Vec::new()
        }
    }
}

/// The traits of the engine whose languages a backend uses (upstream
/// `engines[name].traits`), else the ones of upstream's data.
fn engine_traits(state: &SharedState, backend: &str) -> EngineTraits {
    if !matches!(backend, "duckduckgo" | "google" | "qwant" | "wikipedia") {
        return EngineTraits::default();
    }
    state.engines.traits(backend).cloned().unwrap_or_else(|| {
        EngineTraits::of(&EngineSettings {
            name: backend.to_string(),
            engine: backend.to_string(),
            ..Default::default()
        })
        .unwrap_or_default()
    })
}

/// A query string (`urlencode` of python).
fn query_string(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// The URL and the headers of the request of a backend; `traits` are the
/// ones of the engine of the backend (duckduckgo, google, qwant, wikipedia).
pub fn request(
    backend: &str,
    query: &str,
    locale: &str,
    traits: &EngineTraits,
) -> Option<(String, Vec<(&'static str, String)>)> {
    let q = |pairs: &[(&str, &str)]| query_string(pairs);
    let region = locale.split_once('-').map(|(_, region)| region);
    let url = match backend {
        "360search" => format!(
            "https://sug.so.360.cn/suggest?{}",
            q(&[("format", "json"), ("word", query)])
        ),
        "baidu" => format!(
            "https://www.baidu.com/sugrec?{}",
            q(&[
                ("ie", "utf-8"),
                ("json", "1"),
                ("prod", "pc"),
                ("wd", query)
            ])
        ),
        "bing" => format!(
            "https://www.bing.com/AS/Suggestions?{}",
            q(&[("qry", query), ("csr", "1"), ("cvid", &cvid())])
        ),
        "brave" => {
            let url = format!(
                "https://search.brave.com/api/suggest?{}",
                q(&[("q", query)])
            );
            return Some((url, vec![("Cookie", "country=all".to_string())]));
        }
        "dbpedia" => format!(
            "https://lookup.dbpedia.org/api/search.asmx/KeywordSearch?{}",
            q(&[("QueryString", query)])
        ),
        "duckduckgo" => {
            let region = sxn_engines::general::duckduckgo_region(traits, locale);
            format!(
                "https://duckduckgo.com/ac/?type=list&{}",
                q(&[("q", query), ("kl", &region)])
            )
        }
        "google" => {
            let hl = sxn_engines::general::google_args(traits, locale)
                .into_iter()
                .find(|(name, _)| *name == "hl")
                .map(|(_, value)| value)
                .unwrap_or_else(|| "en".into());
            format!(
                "https://www.google.com/complete/search?{}",
                q(&[("q", query), ("client", "gws-wiz"), ("hl", &hl)])
            )
        }
        "kagi" => {
            let region = region.map(str::to_lowercase);
            let mut args = vec![("q", query)];
            args.extend(region.as_deref().map(|region| ("r", region)));
            format!("https://kagisuggest.com/api/autosuggest?{}", q(&args))
        }
        "mwmbl" => format!(
            "https://api.mwmbl.org/search/complete?{}",
            q(&[("q", query)])
        ),
        "naver" => format!(
            "https://ac.search.naver.com/nx/ac?{}",
            q(&[("q", query), ("r_format", "json"), ("st", "0")])
        ),
        "privacywall" => {
            // upstream sends `cc=None` without a region
            let mut args = vec![("q", query)];
            args.extend(region.map(|region| ("cc", region)));
            format!(
                "https://www.privacywall.org/search/secure/suggestions.php?{}",
                q(&args)
            )
        }
        "quark" => format!("https://sugs.m.sm.cn/web?{}", q(&[("q", query)])),
        "qwant" => {
            let region = traits
                .get_region(locale, Some("en_US"))
                .unwrap_or_else(|| "en_US".into());
            format!(
                "https://api.qwant.com/v3/suggest?{}",
                q(&[("q", query), ("locale", &region), ("version", "2")])
            )
        }
        "seznam" => format!(
            "https://suggest.seznam.cz/fulltext/cs?{}",
            q(&[
                ("phrase", query),
                ("cursorPosition", &query.chars().count().to_string()),
                ("format", "json-2"),
                ("highlight", "1"),
                ("count", "6"),
            ])
        ),
        "sogou" => format!(
            "https://sor.html5.qq.com/api/getsug?{}",
            q(&[("m", "searxng"), ("key", query)])
        ),
        "startpage" => {
            let lui = match locale.split('-').next().unwrap_or_default() {
                "da" => "dansk",
                "de" => "deutsch",
                "es" => "espanol",
                "fr" => "francais",
                "nb" => "norsk",
                "nl" => "nederlands",
                "pl" => "polski",
                "pt" => "portugues",
                "sv" => "svenska",
                _ => "english",
            };
            let url = format!(
                "https://www.startpage.com/suggestions?{}",
                q(&[
                    ("q", query),
                    ("format", "opensearch"),
                    ("segment", "startpage.defaultffx"),
                    ("lui", lui),
                ])
            );
            // startpage answers 204 without a user agent
            let agent = sxn_core::http::random_user_agent().to_string();
            return Some((url, vec![("User-Agent", agent)]));
        }
        "swisscows" => format!(
            "https://swisscows.ch/api/suggest?{}&itemsCount=5",
            q(&[("query", query)])
        ),
        "wikipedia" => {
            let language = traits
                .get_language(locale, Some("en"))
                .unwrap_or_else(|| "en".into());
            let netloc = traits
                .custom_map("wiki_netloc")
                .remove(&language)
                .unwrap_or_else(|| "en.wikipedia.org".into());
            format!(
                "https://{netloc}/w/api.php?{}",
                q(&[
                    ("action", "opensearch"),
                    ("format", "json"),
                    ("formatversion", "2"),
                    ("search", query),
                    ("namespace", "0"),
                    ("limit", "10"),
                ])
            )
        }
        "yandex" => format!(
            "https://suggest.yandex.com/suggest-ff.cgi?{}",
            q(&[("part", query)])
        ),
        _ => return None,
    };
    Some((url, Vec::new()))
}

/// The `cvid` of bing: 32 upper case letters and digits.
fn cvid() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let state = std::collections::hash_map::RandomState::new();
    (0..32)
        .map(|index| {
            let mut hasher = state.build_hasher();
            hasher.write_usize(index);
            ALPHABET[(hasher.finish() % ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

/// Parse the answer of a backend.
pub fn parse(backend: &str, body: &str) -> Vec<String> {
    let json = || serde_json::from_str::<Value>(body.trim()).unwrap_or(Value::Null);
    match backend {
        "360search" => field_of_items(&json()["result"], "word"),
        "baidu" => field_of_items(&json()["g"], "q"),
        // bing marks the query with private use characters
        "bing" => field_of_items(&json()["s"], "q")
            .into_iter()
            .map(|item| item.replace(['\u{e000}', '\u{e001}'], ""))
            .collect(),
        "brave" | "duckduckgo" | "kagi" | "privacywall" | "startpage" | "wikipedia" | "yandex" => {
            strings(&json()[1])
        }
        // `go:` and `search:` are links, not queries
        "mwmbl" => strings(&json()[1])
            .into_iter()
            .filter(|item| !item.starts_with("go: ") && !item.starts_with("search: "))
            .collect(),
        "naver" => json()["items"][0]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item[0].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        "quark" => field_of_items(&json()["r"], "w"),
        "qwant" => {
            let json = json();
            if json["status"] == "success" {
                field_of_items(&json["data"]["items"], "value")
            } else {
                Vec::new()
            }
        }
        "seznam" => json()["result"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|item| item["itemType"] == "ItemType.TEXT")
                    .map(|item| {
                        item["text"]
                            .as_array()
                            .map(|parts| {
                                parts
                                    .iter()
                                    .filter_map(|part| part["text"].as_str())
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        "sogou" => parse_sogou(body),
        "swisscows" => strings(&json()),
        "google" => parse_google(body),
        "dbpedia" => parse_dbpedia(body),
        _ => Vec::new(),
    }
}

/// The strings of a JSON array.
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `item[field]` of every item of a JSON array.
fn field_of_items(value: &Value, field: &str) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item[field].as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `window.google.ac.h([[["rust<b> lang</b>",0,[512]],...],{...}])`: the
/// first item of every suggestion, as text.
fn parse_google(body: &str) -> Vec<String> {
    let (Some(start), Some(end)) = (body.find('['), body.rfind(']')) else {
        return Vec::new();
    };
    if end < start {
        return Vec::new();
    }
    let value: Value = serde_json::from_str(&body[start..=end]).unwrap_or(Value::Null);
    value[0]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item[0].as_str())
                .map(text_content)
                .collect()
        })
        .unwrap_or_default()
}

/// The text of an HTML fragment (lxml `text_content`).
fn text_content(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    sxn_core::util::html_unescape(&text)
}

/// `sogou.sug(["rust",["a","b"]],-1)`: upstream takes the text between the
/// first `[` and the next `]`.
fn parse_sogou(body: &str) -> Vec<String> {
    let Some(start) = body.find('[').map(|index| index + 1) else {
        return Vec::new();
    };
    let Some(length) = body[start..].find(']') else {
        return Vec::new();
    };
    let json = format!("[{}]]", &body[start..start + length]);
    serde_json::from_str::<Value>(&json)
        .map(|value| strings(&value[1]))
        .unwrap_or_default()
}

/// The text of every `Result/Label` of the dbpedia lookup.
fn parse_dbpedia(body: &str) -> Vec<String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(body);
    let mut labels = Vec::new();
    let mut label: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) if element.local_name().as_ref() == b"Label" => {
                label = Some(String::new());
            }
            Ok(event @ (Event::Text(_) | Event::CData(_) | Event::GeneralRef(_))) => {
                sxn_engines::xml::append_text(&mut label, event);
            }
            Ok(Event::End(element)) if element.local_name().as_ref() == b"Label" => {
                labels.extend(label.take().map(|label| label.trim().to_string()));
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_backends_have_no_request() {
        assert!(request("nope", "rust", "en", &EngineTraits::default()).is_none());
        assert!(parse("nope", "[\"rust\",[\"a\"]]").is_empty());
    }

    #[test]
    fn bing_cvid_is_32_upper_case_characters() {
        let cvid = cvid();
        assert_eq!(cvid.len(), 32);
        assert!(cvid
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()));
    }

    #[test]
    fn dbpedia_decodes_references_and_skips_invalid_labels() {
        let xml = r#"<!DOCTYPE ArrayOfResult [<!ENTITY local "expanded">]>
        <ArrayOfResult>
            <Result><Label>A &amp; B &#x2603;</Label></Result>
            <Result><Label>before &local; after</Label></Result>
            <Result><Label> <![CDATA[<sample>]]> </Label></Result>
        </ArrayOfResult>"#;
        assert_eq!(parse("dbpedia", xml), ["A & B ☃", "<sample>"]);
    }

    #[test]
    fn google_suggestions_are_text() {
        assert_eq!(text_content("rust<b>ic &amp; paint</b>"), "rustic & paint");
    }
}
