//! Output formats: JSON, CSV and RSS.

use sxn_core::model::{ResultKind, SearchResponse, SearchResult};

/// The JSON document returned by `format=json`.
///
/// The structure is compatible with the upstream SearXNG JSON API.
#[derive(Debug, serde::Serialize)]
pub struct JsonResponse<'a> {
    /// The query.
    pub query: &'a str,
    /// The number of results.
    pub number_of_results: usize,
    /// The results.
    pub results: Vec<serde_json::Value>,
    /// The answers.
    pub answers: &'a [sxn_core::model::Answer],
    /// The spelling corrections.
    pub corrections: &'a [String],
    /// The knowledge panels.
    pub infoboxes: &'a [sxn_core::model::Infobox],
    /// The query suggestions.
    pub suggestions: &'a [String],
    /// The engines that failed (`[engine, message]` pairs, like upstream).
    pub unresponsive_engines: Vec<(String, String)>,
}

/// Build the JSON response of a search.
pub fn json(response: &SearchResponse) -> serde_json::Value {
    let results: Vec<serde_json::Value> = response.results.iter().map(result_json).collect();

    let mut unresponsive: Vec<(String, String)> = response
        .unresponsive_engines
        .iter()
        .map(|status| {
            (
                status.name.clone(),
                status.error.clone().unwrap_or_else(|| "error".to_string()),
            )
        })
        .collect();
    unresponsive.sort_by(|a, b| a.0.cmp(&b.0));

    serde_json::to_value(JsonResponse {
        query: &response.query,
        number_of_results: results.len(),
        results,
        answers: &response.answers,
        corrections: &response.corrections,
        infoboxes: &response.infoboxes,
        suggestions: &response.suggestions,
        unresponsive_engines: unresponsive,
    })
    .unwrap_or(serde_json::Value::Null)
}

/// Serialize a single result (upstream compatible key set).
fn result_json(result: &SearchResult) -> serde_json::Value {
    let mut value = serde_json::json!({
        "url": result.url,
        "title": result.title,
        "content": result.content,
        "engine": result.engine,
        "engines": result.engines,
        "positions": result.positions,
        "score": result.score,
        "category": result.category,
        "publishedDate": result.published_date,
        "img_src": result.img_src.clone().unwrap_or_default(),
        "thumbnail": result.thumbnail.clone().unwrap_or_default(),
        "priority": result.priority.clone().unwrap_or_default(),
        "parsed_url": parsed_url(&result.url),
    });
    if let Some(map) = value.as_object_mut() {
        // the template and its typed fields, flat like upstream's results
        if let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(&result.kind) {
            map.extend(fields);
        }
        match &result.kind {
            // upstream's images carry the preview in `thumbnail_src`
            ResultKind::Image(_) => {
                map.insert(
                    "thumbnail_src".into(),
                    serde_json::Value::String(result.thumbnail.clone().unwrap_or_default()),
                );
            }
            // upstream's kvmap is a dict
            ResultKind::KeyValue(table) => {
                let kvmap: serde_json::Map<String, serde_json::Value> = table
                    .kvmap
                    .iter()
                    .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
                    .collect();
                map.insert("kvmap".into(), serde_json::Value::Object(kvmap));
            }
            _ => {}
        }
        if let Some(iframe) = &result.iframe_src {
            map.insert(
                "iframe_src".into(),
                serde_json::Value::String(iframe.clone()),
            );
        }
        if let Some(metadata) = &result.metadata {
            let entries: serde_json::Map<String, serde_json::Value> = metadata
                .iter()
                .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
                .collect();
            map.insert("metadata".into(), serde_json::Value::Object(entries));
        }
    }
    value
}

/// The parsed URL, like Python's `urllib.parse.urlparse` (6 elements).
fn parsed_url(url: &str) -> Vec<String> {
    let Ok(parsed) = url::Url::parse(url) else {
        return vec![
            String::new(),
            String::new(),
            url.to_string(),
            String::new(),
            String::new(),
            String::new(),
        ];
    };
    vec![
        parsed.scheme().to_string(),
        parsed.host_str().unwrap_or_default().to_string(),
        parsed.path().to_string(),
        String::new(),
        parsed.query().unwrap_or_default().to_string(),
        parsed.fragment().unwrap_or_default().to_string(),
    ]
}

/// Render the results as CSV (upstream compatible column set).
pub fn csv(response: &SearchResponse) -> String {
    let mut out = String::new();
    out.push_str("title,url,content,host,engine,score,type\n");

    for result in &response.results {
        let row = [
            result.title.clone(),
            result.url.clone(),
            result.content.clone(),
            host_of(&result.url),
            result.engine.clone(),
            format!("{:.6}", result.score),
            "result".to_string(),
        ];
        out.push_str(&csv_row(&row));
    }

    for answer in &response.answers {
        let row = [
            answer.answer.clone(),
            answer.url.clone().unwrap_or_default(),
            String::new(),
            answer.url.as_deref().map(host_of).unwrap_or_default(),
            answer.engine.clone(),
            String::new(),
            "answer".to_string(),
        ];
        out.push_str(&csv_row(&row));
    }

    for suggestion in &response.suggestions {
        let row = [
            suggestion.clone(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            "suggestion".to_string(),
        ];
        out.push_str(&csv_row(&row));
    }

    for correction in &response.corrections {
        let row = [
            correction.clone(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            "correction".to_string(),
        ];
        out.push_str(&csv_row(&row));
    }

    out
}

fn csv_row(values: &[String]) -> String {
    let mut out = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        if value.contains(',') || value.contains('"') || value.contains('\n') {
            out.push('"');
            out.push_str(&value.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(value);
        }
    }
    out.push('\n');
    out
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|host| host.to_string()))
        .unwrap_or_default()
}

/// Render the results as RSS 2.0.
pub fn rss(response: &SearchResponse, instance_name: &str, base_url: &str) -> String {
    let link = format!("{}/search?q={}", base_url, urlencode(&response.query));
    let feed = sxn_engines::rss::render(&response.query, &response.results, instance_name, &link);
    // upstream: a browser shows the feed with /rss.xsl
    feed.replacen(
        "?>\n",
        "?>\n<?xml-stylesheet href=\"/rss.xsl\" type=\"text/xsl\"?>\n",
        1,
    )
}

fn urlencode(value: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(value, SET).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_has_header() {
        let response = SearchResponse::new("test");
        let csv = csv(&response);
        assert!(csv.starts_with("title,url,content,host,engine,score,type\n"));
    }

    #[test]
    fn json_has_searxng_fields() {
        let response = SearchResponse::new("test");
        let value = json(&response);
        let object = value.as_object().unwrap();
        for key in [
            "query",
            "results",
            "answers",
            "corrections",
            "infoboxes",
            "suggestions",
            "unresponsive_engines",
        ] {
            assert!(object.contains_key(key), "missing key {key}");
        }
    }
}
