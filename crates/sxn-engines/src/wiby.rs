//! Wiby — a small independent index (the kind of engine that does not track
//! and is not indexed by the big search engines).

use async_trait::async_trait;
use serde::Deserialize;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::SearchResult;
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;

/// Wiby (wiby.me).
pub struct Wiby {
    base: Base,
}

impl Wiby {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct ApiResult {
    #[serde(default, rename = "URL")]
    url: String,
    #[serde(default, rename = "Title")]
    title: String,
    #[serde(default, rename = "Snippet")]
    snippet: String,
}

#[async_trait]
impl Engine for Wiby {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "wiby"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // upstream's json_engine definition: `p` is the page
        let url = format!(
            "https://wiby.me/json/?q={}&p={}",
            encode_query(&ctx.query),
            ctx.pageno
        );
        let items: Vec<ApiResult> = ctx.http.get_json(&url).await?;

        let mut results = Vec::new();
        for item in items {
            if item.url.is_empty() {
                continue;
            }
            let mut result = SearchResult::new(item.url, item.title, item.snippet);
            result.category = "general".into();
            result.engine = self.base.name().to_string();
            results.push(result);
        }

        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}
