//! Media engines: images, news and videos.

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Method;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Image, ResultKind, SearchResult, TimeRange, Video};
use sxn_core::settings::EngineSettings;
use sxn_core::util::{encode_query, html_to_text};

use crate::general::{
    bing_images_args, bing_market, duckduckgo_region, google_args, google_news_args, url_args, Base,
};
use crate::html;

/// Regex used to extract the `vqd` token from a DuckDuckGo page.
static VQD_REGEX: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"vqd=['"](?P<vqd>[^'"& ]{4,})['"]"#).unwrap());

/// Fetch a DuckDuckGo `vqd` token (needed by the JSON endpoints).
async fn duckduckgo_vqd(ctx: &SearchContext, images: bool) -> EngineResult<String> {
    let mut url = format!(
        "https://duckduckgo.com/?q={}&ia=web",
        encode_query(&ctx.query)
    );
    if images {
        url.push_str("&iax=images&ia=images");
    }
    let body = tokio::time::timeout(std::time::Duration::from_secs(5), ctx.http.get_text(&url))
        .await
        .map_err(|_| EngineError::Timeout)??;
    VQD_REGEX
        .captures(&body)
        .and_then(|caps| caps.name("vqd").map(|m| m.as_str().to_string()))
        .ok_or(EngineError::Parse("no vqd token".into()))
}

/// DuckDuckGo images.
pub struct DuckDuckGoImages {
    base: Base,
}

impl DuckDuckGoImages {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for DuckDuckGoImages {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "duckduckgo images"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let vqd = duckduckgo_vqd(ctx, true).await?;
        let url = format!(
            "https://duckduckgo.com/i.js?l={}&o=json&q={}&vqd={}&f=,,,&p=1&s={}",
            duckduckgo_region(&self.base.traits, ctx.searxng_locale()),
            encode_query(&ctx.query),
            vqd,
            (ctx.pageno - 1) * 100
        );

        #[derive(serde::Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            results: Vec<ApiItem>,
        }
        #[derive(serde::Deserialize)]
        struct ApiItem {
            title: String,
            url: String,
            #[serde(default)]
            image: String,
            #[serde(default)]
            thumbnail: String,
            #[serde(default)]
            width: u32,
            #[serde(default)]
            height: u32,
        }

        let response: ApiResponse = ctx.http.get_json(&url).await?;
        let mut results = Vec::new();
        for item in response.results {
            let mut result = SearchResult::new(item.url, item.title, "");
            result.category = "images".into();
            result.img_src = Some(item.image);
            result.thumbnail = Some(item.thumbnail);
            result.kind = ResultKind::Image(Image {
                resolution: format!("{} x {}", item.width, item.height),
                ..Default::default()
            });
            result.metadata = Some(vec![
                ("width".into(), item.width.to_string()),
                ("height".into(), item.height.to_string()),
            ]);
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Google images.
pub struct GoogleImages {
    base: Base,
}

impl GoogleImages {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for GoogleImages {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "google images"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://www.google.com/search?q={}&tbm=isch&num=20{}",
            encode_query(&ctx.query),
            url_args(&google_args(&self.base.traits, ctx.searxng_locale()))
        );
        let body = ctx.http.get_text(&url).await?;
        if body.contains("enablejs") {
            return Err(EngineError::Captcha);
        }
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "div[data-id], div.g") {
            let Some(link) = html::select_first_in(&item, "a[href]") else {
                continue;
            };
            let href = html::attr(&link, "href").unwrap_or_default();
            let url = if let Some(rest) = href.strip_prefix("/url?q=") {
                rest.split('&').next().unwrap_or("").to_string()
            } else {
                href.clone()
            };
            if url.is_empty() || !url.starts_with("http") {
                continue;
            }
            let image = html::select_first_in(&item, "img")
                .and_then(|img| html::attr(&img, "src"))
                .or_else(|| {
                    html::select_first_in(&item, "img").and_then(|img| {
                        html::attr(&img, "data-src").or_else(|| html::attr(&img, "data-iurl"))
                    })
                });
            let title = html::first_text_in(&item, "h3, .RgQxf").unwrap_or_default();
            let mut result = SearchResult::new(url, title, "");
            result.category = "images".into();
            result.img_src = image;
            result.kind = ResultKind::Image(Image::default());
            results.push(result);
            if results.len() >= 20 {
                break;
            }
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Bing images.
pub struct BingImages {
    base: Base,
}

impl BingImages {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for BingImages {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "bing images"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let first = (ctx.pageno - 1) * 35 + 1;
        let url = format!(
            "https://www.bing.com/images/search?q={}&first={}&count=35{}",
            encode_query(&ctx.query),
            first,
            url_args(&bing_images_args(&self.base.traits, ctx.searxng_locale()))
        );
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        #[derive(serde::Deserialize)]
        struct ImageMeta {
            #[serde(default)]
            murl: String,
            #[serde(default)]
            turl: String,
            #[serde(default)]
            purl: String,
            #[serde(default)]
            t: String,
        }

        let mut results = Vec::new();
        for element in html::select_all(&document, "a.iusc") {
            let Some(raw) = html::attr(&element, "m") else {
                continue;
            };
            let meta: ImageMeta = match serde_json::from_str(&raw) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            let url = if meta.purl.is_empty() {
                meta.murl.clone()
            } else {
                meta.purl.clone()
            };
            if url.is_empty() {
                continue;
            }
            let mut result = SearchResult::new(url, meta.t, "");
            result.category = "images".into();
            result.img_src = Some(meta.murl);
            result.thumbnail = Some(meta.turl);
            result.kind = ResultKind::Image(Image::default());
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Google news — implemented via the official RSS feed (no JavaScript needed).
pub struct GoogleNews {
    base: Base,
}

impl GoogleNews {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for GoogleNews {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "google news"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut url = format!(
            "https://news.google.com/rss/search?q={}{}",
            encode_query(&ctx.query),
            url_args(&google_news_args(&self.base.traits, ctx.searxng_locale()))
        );
        if let Some(range) = ctx.time_range_value() {
            let value = match range {
                "day" => "1d",
                "week" => "7d",
                "month" => "1m",
                _ => "1y",
            };
            url.push_str(&format!("&when={value}"));
        }
        let body = ctx.http.get_text(&url).await?;
        let items = crate::rss::parse_items(&body);

        let results = items.into_iter().map(google_news_result).collect();
        Ok(EngineResponse::with_results(results))
    }
}

/// A Google News item: the title is "Headline - Publisher" and the
/// description is HTML (the headline linked, then the publisher), so the
/// publisher becomes the metadata and a text that only repeats the headline
/// is no snippet.
fn google_news_result(item: crate::rss::RssItem) -> SearchResult {
    let (headline, publisher) = match item.title.rsplit_once(" - ") {
        Some((headline, publisher)) if !headline.is_empty() => {
            (headline.to_string(), publisher.trim().to_string())
        }
        _ => (item.title.clone(), String::new()),
    };
    let text = html_to_text(&item.description);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let repeated = text.starts_with(headline.trim()) || text.is_empty();
    let content = if repeated { String::new() } else { text };
    let mut result = SearchResult::new(item.link, headline, content);
    result.category = "news".into();
    result.published_date = item.pub_date;
    if !publisher.is_empty() {
        result.metadata = Some(vec![("source".into(), publisher)]);
    }
    result
}

/// DuckDuckGo news.
pub struct DuckDuckGoNews {
    base: Base,
}

impl DuckDuckGoNews {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for DuckDuckGoNews {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "duckduckgo news"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let vqd = duckduckgo_vqd(ctx, false).await?;
        let url = format!(
            "https://duckduckgo.com/news.js?l={}&o=json&q={}&vqd={}&p=1&s={}",
            duckduckgo_region(&self.base.traits, ctx.searxng_locale()),
            encode_query(&ctx.query),
            vqd,
            (ctx.pageno - 1) * 30
        );

        #[derive(serde::Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            results: Vec<ApiItem>,
        }
        #[derive(serde::Deserialize)]
        struct ApiItem {
            url: String,
            title: String,
            #[serde(default)]
            excerpt: String,
            #[serde(default)]
            date: i64,
            #[serde(default)]
            source: String,
            #[serde(default)]
            image: String,
            #[serde(default)]
            relative_time: String,
        }

        let response: ApiResponse = ctx.http.get_json(&url).await?;
        let mut results = Vec::new();
        for item in response.results {
            // the excerpt marks the terms with <b>; the publisher is metadata
            // (the meta line), not a prefix of the snippet
            let content = html_to_text(&item.excerpt);
            let published = if item.date > 0 {
                jiff::Timestamp::from_second(item.date)
                    .ok()
                    .map(|time| time.strftime("%Y-%m-%d %H:%M:%S UTC").to_string())
                    .unwrap_or_else(|| item.relative_time.clone())
            } else {
                item.relative_time.clone()
            };
            let mut result = SearchResult::new(item.url, item.title, content);
            result.category = "news".into();
            result.published_date = Some(published);
            if !item.source.is_empty() {
                result.metadata = Some(vec![("source".into(), item.source)]);
            }
            result.img_src = Some(item.image);
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Bing news.
pub struct BingNews {
    base: Base,
}

impl BingNews {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for BingNews {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "bing news"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://www.bing.com/news/search?q={}&qft=sortbydate%3d%221%22{}",
            encode_query(&ctx.query),
            url_args(
                &bing_market(&self.base.traits, ctx.searxng_locale())
                    .map(|market| vec![("mkt", market)])
                    .unwrap_or_default()
            )
        );
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        // upstream: one `newsitem` per result (its inner blocks matched twice)
        for item in html::select_all(&document, "div.newsitem") {
            let Some(link) = html::select_first_in(&item, "a.title") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if !url.starts_with("http") {
                continue;
            }
            let title = html::text(&link);
            let content = html::first_text_in(&item, "div.snippet, p").unwrap_or_default();
            let published = html::first_text_in(&item, "span.time, div.time");
            let mut result = SearchResult::new(url, title, content);
            result.category = "news".into();
            result.published_date = published;
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// DuckDuckGo videos.
pub struct DuckDuckGoVideos {
    base: Base,
}

impl DuckDuckGoVideos {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for DuckDuckGoVideos {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "duckduckgo videos"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let vqd = duckduckgo_vqd(ctx, false).await?;
        let url = format!(
            "https://duckduckgo.com/v.js?l={}&o=json&q={}&vqd={}&p=1&s={}",
            duckduckgo_region(&self.base.traits, ctx.searxng_locale()),
            encode_query(&ctx.query),
            vqd,
            (ctx.pageno - 1) * 60
        );

        #[derive(serde::Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            results: Vec<ApiItem>,
        }
        #[derive(serde::Deserialize)]
        struct ApiItem {
            title: String,
            /// The URL of the video (`content` in the API).
            #[serde(default, alias = "content")]
            url: String,
            #[serde(default)]
            description: String,
            #[serde(default)]
            thumbnail: String,
            #[serde(default)]
            embed_url: String,
            #[serde(default)]
            duration: String,
            #[serde(default)]
            publisher: String,
            #[serde(default)]
            uploader: String,
            #[serde(default)]
            published: String,
            #[serde(default)]
            images: serde_json::Value,
        }

        let response: ApiResponse = ctx.http.get_json(&url).await?;
        let mut results = Vec::new();
        for item in response.results {
            if item.url.is_empty() {
                continue;
            }
            let thumbnail = if item.thumbnail.is_empty() {
                item.images
                    .get("large")
                    .and_then(|value| value.as_str())
                    .or_else(|| item.images.get("small").and_then(|value| value.as_str()))
                    .unwrap_or_default()
                    .to_string()
            } else {
                item.thumbnail
            };
            let mut result = SearchResult::new(item.url, item.title, item.description);
            result.category = "videos".into();
            if !thumbnail.is_empty() {
                result.thumbnail = Some(thumbnail);
            }
            if !item.embed_url.is_empty() {
                result.iframe_src = Some(item.embed_url);
            }
            let mut metadata: Vec<(String, String)> = Vec::new();
            if !item.duration.is_empty() {
                metadata.push(("duration".into(), item.duration.clone()));
            }
            let source = if !item.uploader.is_empty() {
                item.uploader.clone()
            } else {
                item.publisher.clone()
            };
            result.kind = ResultKind::Video(Video {
                length: item.duration.clone(),
                author: source.clone(),
                ..Default::default()
            });
            if !source.is_empty() {
                metadata.push(("source".into(), source));
            }
            if !item.published.is_empty() {
                result.published_date = Some(item.published.clone());
            }
            if !metadata.is_empty() {
                result.metadata = Some(metadata);
            }
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// YouTube.
pub struct YouTube {
    base: Base,
}

impl YouTube {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for YouTube {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "youtube"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // A continuation token is returned by the previous page's search.
        // Without one, request the numbered HTML page as upstream does.
        let token = ctx
            .params
            .get("next_page_token")
            .filter(|token| !token.is_empty());
        let data = if let Some(token) = token {
            let body = serde_json::json!({
                "context": { "client": { "clientName": "WEB", "clientVersion": "2.20210310.12.01" } },
                "continuation": token,
            });
            let headers = [
                ("Content-Type", "application/json"),
                ("Cookie", "CONSENT=YES+"),
            ];
            // Web continuation requests work without an embedded API key.
            let body = ctx
                .http
                .request(
                    Method::POST,
                    "https://www.youtube.com/youtubei/v1/search",
                    &headers,
                    Some(body.to_string()),
                    &[],
                )
                .await?;
            serde_json::from_str(&body).map_err(|error| EngineError::Parse(error.to_string()))?
        } else {
            let mut url = format!(
                "https://www.youtube.com/results?search_query={}&page={}",
                encode_query(&ctx.query),
                ctx.pageno
            );
            if let Some(range) = ctx.time_range {
                let filter = match range {
                    TimeRange::Day => "Ag",
                    TimeRange::Week => "Aw",
                    TimeRange::Month => "BA",
                    TimeRange::Year => "BQ",
                };
                url.push_str(&format!("&sp=EgII{filter}%253D%253D"));
            }
            let body = ctx
                .http
                .get_text_with_headers(&url, &[("Cookie", "CONSENT=YES+")])
                .await?;
            extract_yt_initial_data(&body)
                .ok_or_else(|| EngineError::Parse("ytInitialData not found".into()))?
        };
        let sections = if token.is_some() {
            data.pointer(
                "/onResponseReceivedCommands/0/appendContinuationItemsAction/continuationItems",
            )
            .or_else(|| {
                data.pointer(
                    "/onResponseReceivedActions/0/appendContinuationItemsAction/continuationItems",
                )
            })
        } else {
            data.pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
                .or_else(|| data.pointer("/contents/sectionListRenderer/contents"))
        };
        let continuation = sections
            .and_then(|sections| sections.as_array())
            .and_then(|sections| sections.iter().find_map(|section| {
                section.pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")?.as_str()
            }))
            .filter(|token| !token.is_empty());
        let mut videos = Vec::new();
        collect_video_renderers(sections.unwrap_or(&data), &mut videos);

        let mut results = Vec::new();
        for video in videos.into_iter().take(20) {
            let video_id = video
                .get("videoId")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            if video_id.is_empty() {
                continue;
            }
            let title = extract_text(&video, "title");
            let description = extract_text(&video, "descriptionSnippet");
            let url = format!("https://www.youtube.com/watch?v={video_id}");
            let thumbnail = video
                .get("thumbnail")
                .and_then(|t| t.get("thumbnails"))
                .and_then(|t| t.as_array())
                .and_then(|a| a.last())
                .and_then(|t| t.get("url"))
                .and_then(|u| u.as_str())
                .map(|s| s.to_string());

            let mut result = SearchResult::new(url, title, description);
            result.category = "videos".into();
            result.thumbnail = thumbnail;
            result.iframe_src = Some(format!("https://www.youtube.com/embed/{video_id}"));
            let mut metadata: Vec<(String, String)> = Vec::new();
            let duration = extract_text(&video, "lengthText");
            let channel = extract_text(&video, "ownerText");
            result.kind = ResultKind::Video(Video {
                length: duration.clone(),
                views: extract_text(&video, "viewCountText"),
                author: channel.clone(),
            });
            if !duration.is_empty() {
                metadata.push(("duration".into(), duration));
            }
            if !channel.is_empty() {
                metadata.push(("source".into(), channel));
            }
            if !metadata.is_empty() {
                result.metadata = Some(metadata);
            }
            results.push(result);
        }

        let mut response = EngineResponse::with_results(results);
        if let Some(token) = continuation {
            response
                .engine_data
                .insert("next_page_token".into(), token.into());
        }
        Ok(response)
    }
}

/// Extract the `ytInitialData` JSON object from a YouTube page.
pub fn extract_yt_initial_data(body: &str) -> Option<serde_json::Value> {
    static PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r"ytInitialData\s*=\s*").unwrap());
    let start = PATTERN.find(body)?.end();
    let rest = body.get(start..)?;
    let trimmed = rest.trim_start();
    let offset = rest.len() - trimmed.len();
    let bytes = trimmed.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    let json = &trimmed[..=index];
                    return serde_json::from_str(json).ok();
                }
            }
            _ => {}
        }
    }
    let _ = offset;
    None
}

/// Recursively collect all `videoRenderer` objects of a JSON tree.
pub fn collect_video_renderers(value: &serde_json::Value, out: &mut Vec<serde_json::Value>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(renderer) = map.get("videoRenderer") {
                out.push(renderer.clone());
            }
            for child in map.values() {
                collect_video_renderers(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                collect_video_renderers(child, out);
            }
        }
        _ => {}
    }
}

/// Extract a readable text from a YouTube renderer object.
fn extract_text(value: &serde_json::Value, key: &str) -> String {
    let Some(node) = value.get(key) else {
        return String::new();
    };
    let mut parts = Vec::new();
    if let Some(text) = node.get("simpleText").and_then(|t| t.as_str()) {
        parts.push(text.to_string());
    }
    if let Some(runs) = node.get("runs").and_then(|r| r.as_array()) {
        for run in runs {
            if let Some(text) = run.get("text").and_then(|t| t.as_str()) {
                parts.push(text.to_string());
            }
        }
    }
    html_to_text(&parts.join(" "))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_google_news_item_is_text_with_its_publisher() {
        let item = crate::rss::RssItem {
            title: "I'm expecting a baby this summer - The Guardian".into(),
            link: "https://news.google.com/rss/articles/CBMi?oc=5".into(),
            description: "<a href=\"https://news.google.com/rss/articles/CBMi?oc=5\" target=\"_blank\">I'm expecting a baby this summer</a>&nbsp;&nbsp;<font color=\"#6f6f6f\">The Guardian</font>".into(),
            pub_date: None,
        };
        let result = super::google_news_result(item);
        assert_eq!(result.title, "I'm expecting a baby this summer");
        assert_eq!(result.content, "");
        assert_eq!(
            result.metadata,
            Some(vec![("source".to_string(), "The Guardian".to_string())])
        );
    }
}
