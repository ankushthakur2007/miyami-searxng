//! Developer and social media engines.

use async_trait::async_trait;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Package, ResultKind, SearchResult};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;

/// GitHub repositories.
pub struct GitHub {
    base: Base,
}

impl GitHub {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for GitHub {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "github"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.github.com/search/repositories?q={}&per_page=20&page={}",
            encode_query(&ctx.query),
            ctx.pageno
        );

        let body = ctx
            .http
            .get_text_with_headers(&url, &[("Accept", "application/vnd.github+json")])
            .await
            .map_err(|error| match error {
                EngineError::Http(message) if message.contains("403") => {
                    EngineError::TooManyRequests
                }
                other => other,
            })?;
        Ok(EngineResponse::with_results(Self::parse(&body)?))
    }
}

impl GitHub {
    /// The repositories of a search (upstream `github.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        #[derive(serde::Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            items: Vec<ApiItem>,
        }
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct ApiItem {
            name: String,
            full_name: String,
            html_url: String,
            description: Option<String>,
            stargazers_count: u32,
            language: Option<String>,
            owner: Option<Owner>,
            topics: Vec<String>,
            license: Option<License>,
            homepage: Option<String>,
            clone_url: Option<String>,
            updated_at: Option<String>,
        }
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Owner {
            login: String,
            avatar_url: Option<String>,
        }
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct License {
            name: String,
            spdx_id: Option<String>,
        }

        let response: ApiResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for item in response.items {
            let content = [item.language.clone(), item.description]
                .into_iter()
                .flatten()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" / ");
            let mut metadata = vec![("stars".to_string(), item.stargazers_count.to_string())];
            if let Some(language) = item.language {
                metadata.push(("language".to_string(), language));
            }
            let owner = item.owner.unwrap_or_default();
            let license = item.license.unwrap_or_default();
            let mut result = SearchResult::new(item.html_url, item.full_name, content);
            result.category = "it".into();
            result.metadata = Some(metadata);
            result.thumbnail = owner.avatar_url;
            result.published_date = item.updated_at;
            result.kind = ResultKind::Package(Package {
                package_name: item.name,
                maintainer: owner.login,
                tags: item.topics,
                popularity: format!("{} stars", item.stargazers_count),
                license_url: license
                    .spdx_id
                    // "NOASSERTION" is no license of spdx.org
                    .filter(|id| !id.is_empty() && id != "NOASSERTION")
                    .map(|id| format!("https://spdx.org/licenses/{id}.html"))
                    .unwrap_or_default(),
                license_name: license.name,
                homepage: item.homepage.unwrap_or_default(),
                source_code_url: item.clone_url.unwrap_or_default(),
                ..Default::default()
            });
            results.push(result);
        }
        Ok(results)
    }
}

/// Stack Overflow and the other sites of the StackExchange network (API).
pub struct StackOverflow {
    base: Base,
}

impl StackOverflow {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for StackOverflow {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "stackoverflow"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // upstream `stackexchange.py`: `api_site` is the site of the network
        // (askubuntu, superuser, ...); miyami sorts by relevance
        let setting = |key: &str| crate::json_engine::setting(&self.base.settings, key);
        let url = format!(
            "https://api.stackexchange.com/2.3/search/advanced?site={}&q={}&pagesize=20&page={}&order=desc&sort={}",
            encode_query(&setting("api_site").unwrap_or_else(|| "stackoverflow".into())),
            encode_query(&ctx.query),
            ctx.pageno,
            encode_query(&setting("api_sort").unwrap_or_else(|| "relevance".into())),
        );

        #[derive(serde::Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            items: Vec<ApiItem>,
        }
        #[derive(serde::Deserialize)]
        struct ApiItem {
            title: String,
            link: String,
            #[serde(default)]
            score: i32,
            #[serde(default)]
            answer_count: i32,
            #[serde(default)]
            tags: Vec<String>,
        }

        let response: ApiResponse = ctx.http.get_json(&url).await?;
        let mut results = Vec::new();
        for item in response.items {
            let mut content = String::new();
            if !item.tags.is_empty() {
                content = item.tags.join(", ");
            }
            let mut result = SearchResult::new(item.link, item.title, content);
            result.category = "it".into();
            result.metadata = Some(vec![
                ("score".to_string(), item.score.to_string()),
                ("answers".to_string(), item.answer_count.to_string()),
            ]);
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Reddit.
pub struct Reddit {
    base: Base,
}

impl Reddit {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Reddit {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "reddit"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://www.reddit.com/search.json?q={}&limit=20&sort=relevance",
            encode_query(&ctx.query)
        );

        #[derive(serde::Deserialize)]
        struct ApiResponse {
            data: ApiData,
        }
        #[derive(serde::Deserialize)]
        struct ApiData {
            #[serde(default)]
            children: Vec<ApiChild>,
        }
        #[derive(serde::Deserialize)]
        struct ApiChild {
            data: ApiItem,
        }
        #[derive(serde::Deserialize)]
        struct ApiItem {
            title: String,
            permalink: String,
            #[serde(default)]
            selftext: String,
            #[serde(default)]
            score: i32,
            #[serde(default)]
            num_comments: i32,
            #[serde(default, rename = "created_utc")]
            _created_utc: f64,
        }

        let response: ApiResponse = ctx
            .http
            .get_json_with_headers(&url, &[("User-Agent", ctx.http.searxng_useragent())])
            .await
            .map_err(|error| match error {
                EngineError::Http(message) if message.contains("403") => EngineError::AccessDenied,
                other => other,
            })?;

        let mut results = Vec::new();
        for child in response.data.children {
            let url = format!("https://www.reddit.com{}", child.data.permalink);
            let mut result = SearchResult::new(url, child.data.title, child.data.selftext);
            result.category = "social media".into();
            result.metadata = Some(vec![
                ("score".to_string(), child.data.score.to_string()),
                ("comments".to_string(), child.data.num_comments.to_string()),
            ]);
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Hacker News (Algolia API).
pub struct HackerNews {
    base: Base,
}

impl HackerNews {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for HackerNews {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "hackernews"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://hn.algolia.com/api/v1/search?query={}&hitsPerPage=20&page={}",
            encode_query(&ctx.query),
            // Algolia counts the pages from 0 (upstream)
            ctx.pageno - 1
        );

        #[derive(serde::Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            hits: Vec<ApiItem>,
        }
        #[derive(serde::Deserialize)]
        struct ApiItem {
            #[serde(default)]
            title: Option<String>,
            #[serde(default)]
            url: Option<String>,
            #[serde(default, rename = "objectID")]
            object_id: String,
            #[serde(default)]
            story_text: Option<String>,
            #[serde(default)]
            points: Option<i32>,
            #[serde(default)]
            num_comments: Option<i32>,
        }

        let response: ApiResponse = ctx.http.get_json(&url).await?;
        let mut results = Vec::new();
        for item in response.hits {
            let title = item.title.unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let url = item.url.unwrap_or_else(|| {
                format!("https://news.ycombinator.com/item?id={}", item.object_id)
            });
            let mut result = SearchResult::new(url, title, item.story_text.unwrap_or_default());
            result.category = "social media".into();
            result.metadata = Some(vec![
                (
                    "points".to_string(),
                    item.points.unwrap_or_default().to_string(),
                ),
                (
                    "comments".to_string(),
                    item.num_comments.unwrap_or_default().to_string(),
                ),
            ]);
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}
