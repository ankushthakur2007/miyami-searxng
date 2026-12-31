//! Wikidata — knowledge panels for the search results.

use async_trait::async_trait;

use sxn_core::engine::{Engine, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Infobox, InfoboxLink};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;

/// A search hit of the Wikidata API.
#[derive(Debug, Clone)]
pub struct SearchItem {
    pub id: String,
    pub label: String,
    pub description: String,
}

/// Parse the answer of the `wbsearchentities` API (the hits in its order).
pub fn parse_search(response: &serde_json::Value) -> Vec<SearchItem> {
    let hits = response.get("search").and_then(|hits| hits.as_array());
    hits.into_iter()
        .flatten()
        .filter_map(|item| {
            Some(SearchItem {
                id: item.get("id")?.as_str()?.to_string(),
                label: item
                    .get("label")
                    .and_then(|label| label.as_str())
                    .unwrap_or_default()
                    .to_string(),
                description: item
                    .get("description")
                    .and_then(|description| description.as_str())
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

/// The hit the search means: the one with the most Wikipedia articles
/// (sitelinks), the first on a tie.  The first hit alone can be an obscure
/// namesake ("stack overflow": a 2025 video game before the website).
pub fn choose<'a>(hits: &'a [SearchItem], entities: &serde_json::Value) -> Option<&'a SearchItem> {
    let links = |item: &SearchItem| {
        entities
            .get(&item.id)
            .and_then(|entity| entity.get("sitelinks"))
            .and_then(|links| links.as_object())
            .map_or(0, |links| links.len())
    };
    let mut best: Option<&SearchItem> = None;
    for item in hits {
        if best.is_none_or(|best| links(item) > links(best)) {
            best = Some(item);
        }
    }
    best
}

/// The Wikipedia article of an entity in the language (its sitelink).
pub fn article_url(entity: &serde_json::Value, language: &str) -> Option<String> {
    let code = language.split('-').next().unwrap_or(language);
    let title = entity["sitelinks"][format!("{code}wiki")]["title"].as_str()?;
    let title = encode_query(&title.replace(' ', "_"));
    Some(format!("https://{code}.wikipedia.org/wiki/{title}"))
}

/// The properties of an entity.
#[derive(Debug, Clone, Default)]
pub struct EntityProperties {
    pub label: String,
    pub description: String,
    pub image: Option<String>,
    pub properties: Vec<(String, String)>,
    pub referenced: Vec<String>,
}

/// Parse the entity data (`Special:EntityData/<id>.json`).
pub fn parse_entity(entity: &serde_json::Value, language: &str) -> EntityProperties {
    let mut out = EntityProperties::default();

    let claims = entity
        .get("claims")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    // the image (P18) is the name of a file on Wikimedia Commons
    if let Some(image) = claims
        .get("P18")
        .and_then(|property| property.as_array())
        .and_then(|property| property.first())
        .and_then(|statement| statement.get("mainsnak"))
        .and_then(|snak| snak.get("datavalue"))
        .and_then(|value| value.get("value"))
        .and_then(|value| value.as_str())
    {
        out.image = Some(format!(
            "https://commons.wikimedia.org/wiki/Special:FilePath/{}?width=300",
            image.replace(' ', "_")
        ));
    }

    for (name, label) in [
        ("P571", "inception"),
        ("P856", "official website"),
        ("P17", "country"),
    ] {
        let Some(value) = claims
            .get(name)
            .and_then(|property| property.as_array())
            .and_then(|property| property.first())
            .and_then(|statement| statement.get("mainsnak"))
            .and_then(|snak| snak.get("datavalue"))
            .and_then(|value| value.get("value"))
        else {
            continue;
        };
        let text = match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Object(map) => map
                .get("time")
                .and_then(|time| time.as_str())
                .map(|time| {
                    // "+2006-07-23T00:00:00Z" -> "2006-07-23"
                    let time = time.trim_start_matches('+');
                    time.split('T').next().unwrap_or(time).to_string()
                })
                .or_else(|| {
                    map.get("id")
                        .and_then(|id| id.as_str())
                        .map(|id| id.to_string())
                })
                .unwrap_or_default(),
            serde_json::Value::Number(number) => number.to_string(),
            _ => String::new(),
        };
        if text.is_empty() {
            continue;
        }
        if text.starts_with('Q') && text[1..].chars().all(|c| c.is_ascii_digit()) {
            out.referenced.push(text.clone());
        }
        out.properties.push((label.to_string(), text));
    }

    out.label = entity
        .get("labels")
        .and_then(|labels| labels.get(language))
        .and_then(|label| label.get("value"))
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    out.description = entity
        .get("descriptions")
        .and_then(|descriptions| descriptions.get(language))
        .and_then(|description| description.get("value"))
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();

    out
}

/// Wikidata (knowledge panel).
pub struct Wikidata {
    base: Base,
}

impl Wikidata {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Wikidata {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "wikidata"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // upstream `get_wiki_params`: a region (zh-TW) wins over its language
        let (traits, locale) = (&self.base.traits, ctx.searxng_locale());
        let language = traits
            .get_language(locale, Some("en"))
            .unwrap_or_else(|| "en".into());
        let language = traits
            .get_region(locale, Some(&language))
            .unwrap_or(language);

        let url = format!(
            "https://www.wikidata.org/w/api.php?action=wbsearchentities&format=json&language={}&uselang={}&type=item&limit=3&search={}",
            language,
            language,
            encode_query(&ctx.query)
        );

        // Wikimedia answers 429 to a browser User-Agent from a server (its
        // User-Agent policy); upstream identifies itself too
        let user_agent = [("User-Agent", ctx.http.searxng_useragent())];
        let response: serde_json::Value = ctx.http.get_json_with_headers(&url, &user_agent).await?;
        let hits = parse_search(&response);
        if hits.is_empty() {
            return Ok(EngineResponse::default());
        }

        // the entities of the hits (claims and sitelinks) in one request
        let ids: Vec<&str> = hits.iter().map(|hit| hit.id.as_str()).collect();
        let entities_url = format!(
            "https://www.wikidata.org/w/api.php?action=wbgetentities&format=json&props=labels|descriptions|claims|sitelinks&languages={}&ids={}",
            language,
            ids.join("|")
        );
        let entities: serde_json::Value = ctx
            .http
            .get_json_with_headers(&entities_url, &user_agent)
            .await
            .unwrap_or(serde_json::Value::Null);
        let entities = entities
            .get("entities")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let Some(item) = choose(&hits, &entities) else {
            return Ok(EngineResponse::default());
        };
        let entity = entities
            .get(&item.id)
            .cloned()
            .unwrap_or(serde_json::Value::Null);

        let properties = parse_entity(&entity, &language);

        let label = if item.label.is_empty() {
            properties.label.clone()
        } else {
            item.label.clone()
        };
        let description = if item.description.is_empty() {
            properties.description.clone()
        } else {
            item.description.clone()
        };

        // resolve the labels of the referenced entities (one request)
        let mut resolved: Vec<(String, String)> = Vec::new();
        if !properties.referenced.is_empty() {
            let ids = properties.referenced.join("|");
            let url = format!(
                "https://www.wikidata.org/w/api.php?action=wbgetentities&format=json&props=labels&languages={}&ids={}",
                language, ids
            );
            if let Ok(response) = ctx
                .http
                .get_json_with_headers::<serde_json::Value>(&url, &user_agent)
                .await
            {
                if let Some(entities) = response.get("entities") {
                    for id in &properties.referenced {
                        let label = entities
                            .get(id)
                            .and_then(|entity| entity.get("labels"))
                            .and_then(|labels| labels.get(&language))
                            .and_then(|label| label.get("value"))
                            .and_then(|label| label.as_str())
                            .unwrap_or_default()
                            .to_string();
                        if !label.is_empty() {
                            resolved.push((id.clone(), label));
                        }
                    }
                }
            }
        }

        let property_values: Vec<serde_json::Value> = properties
            .properties
            .iter()
            .map(|(name, value)| {
                // the label, not its id ("France", not "France (Q142)")
                let value = resolved
                    .iter()
                    .find(|(id, _)| id == value)
                    .map(|(_, label)| label.clone())
                    .unwrap_or_else(|| value.clone());
                serde_json::json!({ "name": name, "value": value })
            })
            .collect();

        // upstream: the id is the Wikipedia article, the one of the
        // wikipedia engine's panel, so the two panels are merged
        let entity_url = format!("https://www.wikidata.org/wiki/{}", item.id);
        let article = article_url(&entity, &language);
        let mut response = EngineResponse::default();
        response.infoboxes.push(Infobox {
            id: article.clone().unwrap_or_else(|| item.id.clone()),
            engine: self.base.name().to_string(),
            content: serde_json::json!({
                "label": label,
                "description": description,
                "image": properties.image,
                "url": article.unwrap_or(entity_url),
                "properties": property_values,
            }),
            urls: vec![InfoboxLink {
                url: format!("https://www.wikidata.org/wiki/{}", item.id),
                title: Some("Wikidata".to_string()),
                description: Some(description.clone()),
                engine: Some(self.base.name().to_string()),
            }],
        });

        // the entity is no result of its own: the infobox links it (upstream
        // adds one only without an infobox)
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_search_answer() {
        let response = serde_json::json!({
            "search": [
                {
                    "id": "Q575650",
                    "label": "Rust",
                    "description": "memory-safe programming language",
                    "match": { "type": "label", "language": "en", "text": "Rust" }
                }
            ]
        });
        let hits = parse_search(&response);
        let item = &hits[0];
        assert_eq!(item.id, "Q575650");
        assert_eq!(item.label, "Rust");
        assert_eq!(item.description, "memory-safe programming language");
    }

    #[test]
    fn handles_an_empty_answer() {
        let response = serde_json::json!({ "search": [] });
        assert!(parse_search(&response).is_empty());
    }

    #[test]
    fn the_hit_with_the_most_articles_is_the_entity() {
        let response = serde_json::json!({ "search": [
            { "id": "Q135076457", "label": "STACK OVERFLOW" },
            { "id": "Q549037", "label": "Stack Overflow" },
            { "id": "Q13218767", "label": "stack overflow" }
        ]});
        let hits = parse_search(&response);
        let entities = serde_json::json!({
            "Q135076457": { "sitelinks": {} },
            "Q549037": { "sitelinks": { "enwiki": {}, "dewiki": {}, "frwiki": {} } },
            "Q13218767": { "sitelinks": { "enwiki": {}, "dewiki": {} } }
        });
        assert_eq!(choose(&hits, &entities).unwrap().id, "Q549037");
        // without the entities: the first hit
        assert_eq!(
            choose(&hits, &serde_json::Value::Null).unwrap().id,
            "Q135076457"
        );
    }

    #[test]
    fn parses_the_entity_data() {
        let entity = serde_json::json!({
            "labels": { "en": { "value": "Rust" } },
            "descriptions": { "en": { "value": "a programming language" } },
            "claims": {
                "P18": [{ "mainsnak": { "datavalue": { "value": "Rust logo.png" } } }],
                "P17": [{ "mainsnak": { "datavalue": { "value": { "id": "Q9143" } } } }],
                "P571": [{ "mainsnak": { "datavalue": { "value": { "time": "+2006-07-23T00:00:00Z" } } } }],
                "P856": [{ "mainsnak": { "datavalue": { "value": "https://rust-lang.org/" } } }]
            }
        });
        let parsed = parse_entity(&entity, "en");
        assert_eq!(parsed.label, "Rust");
        assert_eq!(parsed.description, "a programming language");
        assert_eq!(
            parsed.image.as_deref(),
            Some("https://commons.wikimedia.org/wiki/Special:FilePath/Rust_logo.png?width=300")
        );
        assert!(parsed.referenced.contains(&"Q9143".to_string()));
        let inception = parsed
            .properties
            .iter()
            .find(|(name, _)| name == "inception")
            .map(|(_, value)| value.clone());
        assert_eq!(inception.as_deref(), Some("2006-07-23"));
    }
}
