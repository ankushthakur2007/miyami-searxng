//! The public SearXNG instances.
//!
//! The catalogue comes from https://searx.space/data/instances.json (it lists
//! every public instance with its version and its response time).  The engine
//! asks those instances for results, the fastest first, and takes the first
//! one that answers.
//!
//! Most public instances protect themselves with a bot check, so the engine
//! only works from an address the operators accept (a home connection).  From
//! a datacentre the engine reports the error and the other engines answer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use once_cell::sync::Lazy;
use serde::Deserialize;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::SearchResult;
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;

/// Where the catalogue comes from.
const CATALOGUE: &str = "https://searx.space/data/instances.json";
/// How long the catalogue stays valid.
const CATALOGUE_TTL: Duration = Duration::from_secs(3600);
/// How many instances are asked before the engine gives up.
const MAX_INSTANCES: usize = 5;

/// One public instance.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PublicInstance {
    /// The url of the instance.
    pub url: String,
    /// The version of SearXNG it runs.
    pub version: String,
    /// The median time of a search in seconds.
    pub median: f64,
    /// How often the instance answers in percent.
    pub on_time: f64,
    /// The response time, ready to show.
    pub median_text: String,
    /// The availability, ready to show.
    pub on_time_text: String,
}

/// The catalogue of the public instances.
#[derive(Debug, Default, Deserialize)]
struct Catalogue {
    #[serde(default)]
    instances: std::collections::HashMap<String, CatalogueInstance>,
}

#[derive(Debug, Default, Deserialize)]
struct CatalogueInstance {
    #[serde(default)]
    network_type: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    http: Option<CatalogueHttp>,
    #[serde(default)]
    timing: CatalogueTiming,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct CatalogueHttp {
    #[serde(default)]
    status_code: Option<u16>,
}

#[derive(Debug, Default, Deserialize)]
struct CatalogueTiming {
    #[serde(default)]
    search: Option<CatalogueSearch>,
}

#[derive(Debug, Default, Deserialize)]
struct CatalogueSearch {
    // the values are null when the instance has no measurement
    #[serde(default)]
    success_percentage: Option<f64>,
    #[serde(default)]
    all: Option<CatalogueAll>,
}

#[derive(Debug, Default, Deserialize)]
struct CatalogueAll {
    #[serde(default)]
    median: Option<f64>,
}

/// The catalogue and the time it was fetched.
type Catalogued = Option<(Instant, Vec<PublicInstance>)>;

/// The cached catalogue.
static CACHE: Lazy<std::sync::Mutex<Catalogued>> = Lazy::new(|| std::sync::Mutex::new(None));

/// The public instances (the fastest first).
pub async fn list(http: &sxn_core::http::HttpClient) -> Result<Vec<PublicInstance>, EngineError> {
    if let Ok(cache) = CACHE.lock() {
        if let Some((time, instances)) = cache.as_ref() {
            if time.elapsed() < CATALOGUE_TTL {
                return Ok(instances.clone());
            }
        }
    }

    let catalogue: Catalogue = http.get_json(CATALOGUE).await?;

    let mut instances: Vec<PublicInstance> = catalogue
        .instances
        .into_iter()
        .filter(|(_, instance)| {
            instance.network_type.as_deref() == Some("normal")
                && instance.http.as_ref().and_then(|http| http.status_code) == Some(200)
                && instance.error.is_none()
                && instance.version.is_some()
        })
        .map(|(url, instance)| {
            let median = instance
                .timing
                .search
                .as_ref()
                .and_then(|search| search.all.as_ref())
                .and_then(|all| all.median)
                .unwrap_or(99.0);
            let on_time = instance
                .timing
                .search
                .as_ref()
                .and_then(|search| search.success_percentage)
                .unwrap_or(100.0);
            PublicInstance {
                url,
                version: instance.version.unwrap_or_default(),
                median,
                on_time,
                median_text: format!("{median:.3}"),
                on_time_text: format!("{on_time:.1}"),
            }
        })
        .collect();
    instances.sort_by(|a, b| {
        a.median
            .partial_cmp(&b.median)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((Instant::now(), instances.clone()));
    }
    Ok(instances)
}

/// The engine that asks the public instances.
pub struct SearxngInstances {
    base: Base,
}

impl SearxngInstances {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct InstanceResults {
    #[serde(default)]
    results: Vec<InstanceResult>,
}

#[derive(Debug, Default, Deserialize)]
struct InstanceResult {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    img_src: Option<String>,
}

#[async_trait]
impl Engine for SearxngInstances {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "searxng instances"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let instances = list(&ctx.http).await?;
        if instances.is_empty() {
            return Err(EngineError::NoResults);
        }

        let mut last_error = None;
        for instance in instances.iter().take(MAX_INSTANCES) {
            let url = format!(
                "{}/search?q={}&format=json",
                instance.url.trim_end_matches('/'),
                encode_query(&ctx.query)
            );
            match ctx.http.get_json::<InstanceResults>(&url).await {
                Ok(response) => {
                    let mut results = Vec::new();
                    for item in response.results {
                        if item.url.is_empty() {
                            continue;
                        }
                        let mut result = SearchResult::new(item.url, item.title, item.content);
                        result.category = "general".into();
                        result.engine = item.engine.unwrap_or_else(|| self.base.name().to_string());
                        if let Some(image) = item.img_src {
                            result.img_src = Some(image);
                        }
                        results.push(result);
                    }
                    if !results.is_empty() {
                        return Ok(EngineResponse::with_results(results));
                    }
                    last_error = Some(EngineError::NoResults);
                }
                Err(error) => {
                    tracing::debug!("the instance {} failed: {error}", instance.url);
                    last_error = Some(error);
                }
            }
        }

        Err(last_error.unwrap_or(EngineError::NoResults))
    }
}

/// The shared client of the catalogue (not used, kept for the api).
pub type SharedInstances = Arc<Vec<PublicInstance>>;
