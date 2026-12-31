//! More engines, all with a free api that needs no key:
//! the internet archive, Wikimedia Commons, Openverse, crates.io, Docker Hub,
//! PubMed, Europe PMC and the package registries.

use async_trait::async_trait;
use serde::Deserialize;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{File, Image, Package, Paper, Product, ResultKind, SearchResult, Video};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;
use crate::science::paper;

// ------------------------------------------------------- the internet archive --

/// The internet archive.
pub struct Archive {
    base: Base,
}

impl Archive {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct ArchiveResponse {
    response: ArchiveDocs,
}

#[derive(Deserialize)]
struct ArchiveDocs {
    #[serde(default)]
    docs: Vec<ArchiveDoc>,
}

// a field with several values is a list
#[derive(Deserialize, Default)]
#[serde(default)]
struct ArchiveDoc {
    identifier: String,
    title: serde_json::Value,
    description: serde_json::Value,
    creator: serde_json::Value,
    mediatype: String,
    item_size: Option<u64>,
    publicdate: String,
}

/// The text of a string or of a list of strings.
fn text_of(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

/// A size in bytes for humans ("1.50 MB"), like upstream's `humanize_bytes`.
fn humanize_bytes(size: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = size as f64;
    let mut unit = 0;
    while size > 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.2} {}", UNITS[unit])
}

#[async_trait]
impl Engine for Archive {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "archive.org"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://archive.org/advancedsearch.php?q={}&output=json&rows=20&fl%5B%5D=identifier&fl%5B%5D=title&fl%5B%5D=description&fl%5B%5D=creator&fl%5B%5D=mediatype&fl%5B%5D=item_size&fl%5B%5D=publicdate",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let mut results = Self::parse(&body)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl Archive {
    /// The items of an advanced search; the media items are files.
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        let response: ArchiveResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for doc in response.response.docs {
            if doc.identifier.is_empty() {
                continue;
            }
            let creator = text_of(&doc.creator);
            let description = sxn_core::util::html_to_text(&text_of(&doc.description));
            let content = if description.is_empty() {
                creator.clone()
            } else {
                description
            };
            let mut result = SearchResult::new(
                format!("https://archive.org/details/{}", doc.identifier),
                text_of(&doc.title),
                content,
            );
            result.category = "general".into();
            // a collection, a web capture or an account is no file
            let mtype = match doc.mediatype.as_str() {
                "audio" | "etree" => "audio",
                "movies" => "video",
                "texts" => "text",
                "image" => "image",
                "software" | "data" => "application",
                _ => "",
            };
            if !mtype.is_empty() {
                result.kind = ResultKind::File(File {
                    size: doc.item_size.map(humanize_bytes).unwrap_or_default(),
                    time: doc.publicdate,
                    mtype: mtype.to_string(),
                    author: creator,
                    ..Default::default()
                });
            }
            results.push(result);
        }
        Ok(results)
    }
}

// ------------------------------------------------------- Wikimedia Commons --

/// The media of Wikimedia Commons (upstream `wikicommons.py`):
/// `wc_search_type` is `image` (the default), `video`, `audio` or `file`.
pub struct Commons {
    base: Base,
    search_type: &'static str,
}

/// upstream `SEARCH_TYPES`: the `filetype:` of a search type.
const COMMONS_TYPES: &[(&str, &str)] = &[
    ("image", "bitmap|drawing"),
    ("video", "video"),
    ("audio", "audio"),
    ("file", "multimedia|office|archive|3d"),
];

impl Commons {
    pub fn new(settings: EngineSettings) -> Result<Self, String> {
        let wanted = crate::json_engine::setting(&settings, "wc_search_type");
        let wanted = wanted.as_deref().unwrap_or("image");
        let Some((search_type, _)) = COMMONS_TYPES.iter().find(|(name, _)| *name == wanted) else {
            return Err(format!(
                "wc_search_type: {wanted} isn't a valid file type (image, video, audio, file)"
            ));
        };
        Ok(Self {
            base: Base::new(settings),
            search_type,
        })
    }
}

#[derive(Deserialize)]
struct CommonsResponse {
    #[serde(default)]
    query: CommonsQuery,
}

#[derive(Debug, Default, Deserialize)]
struct CommonsQuery {
    #[serde(default)]
    pages: std::collections::HashMap<String, CommonsPage>,
}

#[derive(Debug, Default, Deserialize)]
struct CommonsPage {
    #[serde(default)]
    title: String,
    /// The rank in the search.
    #[serde(default)]
    index: usize,
    #[serde(default)]
    imageinfo: Vec<CommonsImageInfo>,
    /// The match of the search (`gsrprop=snippet`).
    #[serde(default)]
    snippet: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CommonsImageInfo {
    url: String,
    /// A preview `iiurlwidth` wide: the original can weigh megabytes.
    thumburl: String,
    descriptionurl: String,
    mime: String,
    size: u64,
    width: u32,
    height: u32,
    /// The playing time of a video or a sound (seconds).
    duration: Option<f64>,
    extmetadata: std::collections::HashMap<String, CommonsMeta>,
}

#[derive(Debug, Default, Deserialize)]
struct CommonsMeta {
    // the value is a string for most fields, but a number for a few
    #[serde(default)]
    value: serde_json::Value,
}

#[async_trait]
impl Engine for Commons {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "commons"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // the files of the search type only (an image search gets no pdf,
        // video or sound: the gallery cannot show them)
        let filetype = COMMONS_TYPES
            .iter()
            .find(|(name, _)| *name == self.search_type)
            .map_or("bitmap|drawing", |(_, filetype)| filetype);
        let locale = ctx.searxng_locale();
        let uselang = match locale.split('-').next() {
            Some(language) if locale != "all" && !language.is_empty() => language,
            _ => "en",
        };
        let url = format!(
            "https://commons.wikimedia.org/w/api.php?action=query&format=json&uselang={}&generator=search&gsrnamespace=6&gsrprop=snippet&gsrsearch=filetype%3A{}%20{}&gsrlimit=20&gsroffset={}&prop=imageinfo&iiprop=url%7Csize%7Cmime%7Cextmetadata&iiextmetadatafilter=ImageDescription&iiurlwidth=400",
            encode_query(uselang),
            encode_query(filetype),
            encode_query(&ctx.query),
            (ctx.pageno - 1) * 20
        );
        let body = ctx.http.get_text(&url).await?;
        let mut results = Self::parse_type(&body, self.search_type)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl Commons {
    /// The images of a search of the api (upstream `wikicommons.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        Self::parse_type(body, "image")
    }

    /// The media of a search of the api: `search_type` is a
    /// `wc_search_type` (upstream `wikicommons.response`).
    pub fn parse_type(body: &str, search_type: &str) -> EngineResult<Vec<SearchResult>> {
        let response: CommonsResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut pages: Vec<CommonsPage> = response.query.pages.into_values().collect();
        pages.sort_by_key(|page| page.index);

        let mut results = Vec::new();
        for page in pages {
            let Some(info) = page.imageinfo.into_iter().next() else {
                continue;
            };
            let description = info
                .extmetadata
                .get("ImageDescription")
                .and_then(|meta| meta.value.as_str())
                .map(html_to_text)
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| html_to_text(&page.snippet));
            let size = if info.size > 0 {
                humanize_bytes(info.size)
            } else {
                String::new()
            };
            if search_type != "image" {
                let title = page.title.replace("File:", "");
                // upstream: the title without the file extension
                let title = title.rsplit_once('.').map_or(title.as_str(), |(t, _)| t);
                let mut result = SearchResult::new(info.descriptionurl, title, description);
                result.thumbnail = Some(info.thumburl).filter(|url| !url.is_empty());
                let length = info.duration.map(format_duration).unwrap_or_default();
                match search_type {
                    "video" => {
                        result.category = "videos".into();
                        result.iframe_src = Some(info.url);
                        result.kind = ResultKind::Video(Video {
                            length,
                            ..Default::default()
                        });
                    }
                    "audio" => {
                        // shortcut: no audio player in the templates, the sound is
                        // a file of the page; upgrade with an `audio_src` field
                        result.category = "music".into();
                        if !length.is_empty() {
                            result.metadata = Some(vec![("length".into(), length)]);
                        }
                        result.kind = ResultKind::File(File {
                            filename: file_name(&info.url),
                            size,
                            mimetype: info.mime.clone(),
                            mtype: "audio".into(),
                            ..Default::default()
                        });
                    }
                    _ => {
                        result.category = "files".into();
                        result.kind = ResultKind::File(File {
                            filename: file_name(&info.url),
                            size,
                            mtype: info.mime.split('/').next().unwrap_or_default().into(),
                            mimetype: info.mime.clone(),
                            ..Default::default()
                        });
                    }
                }
                results.push(result);
                continue;
            }
            let mut result = SearchResult::new(
                if info.descriptionurl.is_empty() {
                    info.url.clone()
                } else {
                    info.descriptionurl.clone()
                },
                page.title.replace("File:", ""),
                description,
            );
            result.category = "images".into();
            // the tile shows the preview: the original weighs megabytes and
            // can be a TIFF no browser shows
            result.thumbnail = Some(info.thumburl).filter(|url| !url.is_empty());
            result.img_src = Some(info.url);
            if info.width > 0 && info.height > 0 {
                result.metadata = Some(vec![
                    ("width".into(), info.width.to_string()),
                    ("height".into(), info.height.to_string()),
                ]);
            }
            result.kind = ResultKind::Image(Image {
                resolution: if info.width > 0 {
                    format!("{} x {}", info.width, info.height)
                } else {
                    String::new()
                },
                img_format: info.mime,
                filesize: size,
                ..Default::default()
            });
            results.push(result);
        }
        Ok(results)
    }
}

/// The name of the file of a URL (`.../Some%20file.ogg` -> `Some file.ogg`).
fn file_name(url: &str) -> String {
    let name = url.rsplit('/').next().unwrap_or_default();
    percent_encoding::percent_decode_str(name)
        .decode_utf8_lossy()
        .into_owned()
}

/// A playing time: `m:ss`, `h:mm:ss` from an hour on.
fn format_duration(seconds: f64) -> String {
    let seconds = seconds.max(0.0).round() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

// --------------------------------------------------------------- Openverse --

/// The openverse (the open images and audio of the web).
pub struct Openverse {
    base: Base,
}

impl Openverse {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct OpenverseResponse {
    #[serde(default)]
    results: Vec<OpenverseItem>,
}

#[derive(Deserialize)]
struct OpenverseItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    thumbnail: String,
    #[serde(default)]
    creator: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    foreign_landing_url: String,
}

#[async_trait]
impl Engine for Openverse {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "openverse"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.openverse.org/v1/images/?q={}&page_size=20",
            encode_query(&ctx.query)
        );
        let response: OpenverseResponse = ctx.http.get_json(&url).await?;

        let mut results = Vec::new();
        for item in response.results {
            let title = if item.title.is_empty() {
                "image".to_string()
            } else {
                item.title
            };
            let link = if item.foreign_landing_url.is_empty() {
                item.url.clone()
            } else {
                item.foreign_landing_url.clone()
            };
            let mut result = SearchResult::new(link, title, item.creator.clone());
            result.category = "images".into();
            result.engine = self.base.name().to_string();
            result.img_src = Some(item.url);
            if !item.thumbnail.is_empty() {
                result.thumbnail = Some(item.thumbnail);
            }
            result.kind = ResultKind::Image(Image::default());
            if !item.license.is_empty() {
                result
                    .metadata
                    .get_or_insert_with(Vec::new)
                    .push(("license".into(), item.license));
            }
            results.push(result);
        }

        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

// ------------------------------------------------------------ the products --

/// The products of Open Food Facts (the open database of food products).
///
/// It is the only product database with a free api that needs no key, so it
/// is what the shopping tab uses.  The search comes from the search api of
/// Open Food Facts, the details (the picture, the quantity) from the product
/// api of a mirror.
pub struct Products {
    base: Base,
}

impl Products {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

/// How many products are asked for.
const PRODUCT_COUNT: usize = 12;
/// How many products are asked for their details (the picture).
const DETAIL_COUNT: usize = 6;

#[derive(Debug, Default, Deserialize)]
struct ProductSearch {
    #[serde(default)]
    hits: Vec<ProductHit>,
}

#[derive(Debug, Default, Deserialize)]
struct ProductHit {
    #[serde(default)]
    code: String,
    #[serde(default)]
    product_name: Option<String>,
    #[serde(default)]
    brands: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct ProductDetails {
    #[serde(default)]
    code: String,
    #[serde(default)]
    product: Option<ProductDetail>,
}

#[derive(Debug, Default, Deserialize)]
struct ProductDetail {
    #[serde(default)]
    brands: Option<String>,
    #[serde(default)]
    quantity: Option<String>,
    #[serde(default)]
    image_front_small_url: Option<String>,
    #[serde(default)]
    image_front_url: Option<String>,
    #[serde(default)]
    image_small_url: Option<String>,
    #[serde(default)]
    image_url: Option<String>,
    #[serde(default)]
    categories_tags: Option<Vec<String>>,
    /// The shops that sell the product ("Carrefour, Lidl").
    #[serde(default)]
    stores: Option<String>,
}

#[async_trait]
impl Engine for Products {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "open food facts"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://search.openfoodfacts.org/search?q={}&page_size={PRODUCT_COUNT}&fields=code,product_name,brands",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let response: ProductSearch =
            serde_json::from_str(&body).map_err(|error| EngineError::Parse(error.to_string()))?;

        // the details of the first products (the picture, the quantity).  The
        // api of Open Food Facts answers only one request at a time per
        // address, so they are asked one after the other.
        let mut details = Vec::new();
        for hit in response.hits.iter().take(DETAIL_COUNT) {
            if hit.code.is_empty() {
                continue;
            }
            let url = format!(
                "https://fr.openfoodfacts.org/api/v0/product/{}.json",
                hit.code
            );
            if let Ok(detail) = ctx.http.get_text(&url).await {
                details.push(detail);
            }
        }

        let mut results = Self::parse(&body, &details)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl Products {
    /// The products of a search answer and the answers of the product api
    /// for some of them.
    pub fn parse(search: &str, details: &[String]) -> EngineResult<Vec<SearchResult>> {
        let response: ProductSearch =
            serde_json::from_str(search).map_err(|error| EngineError::Parse(error.to_string()))?;
        let details: std::collections::HashMap<String, ProductDetail> = details
            .iter()
            .filter_map(|body| serde_json::from_str::<ProductDetails>(body).ok())
            .filter_map(|answer| Some((answer.code, answer.product?)))
            .collect();

        let mut results = Vec::new();
        for hit in response.hits.iter().take(PRODUCT_COUNT) {
            if hit.code.is_empty() {
                continue;
            }
            let title = match hit.product_name.clone() {
                Some(name) if !name.trim().is_empty() => name,
                _ => continue,
            };
            let detail = details.get(&hit.code);
            let brand = detail
                .and_then(|detail| detail.brands.clone())
                .or_else(|| {
                    hit.brands
                        .as_ref()
                        .and_then(|brands| brands.first())
                        .cloned()
                })
                .unwrap_or_default();
            let quantity = detail
                .and_then(|detail| detail.quantity.clone())
                .unwrap_or_default();
            let content = match (brand.is_empty(), quantity.is_empty()) {
                (true, true) => String::new(),
                (false, true) => brand,
                (true, false) => quantity,
                (false, false) => format!("{brand} · {quantity}"),
            };
            let link = format!("https://world.openfoodfacts.org/product/{}", hit.code);
            let mut result = SearchResult::new(link, title, content);
            result.category = "shopping".into();
            if let Some(image) = detail
                .and_then(|detail| detail.image_front_small_url.clone())
                .or_else(|| detail.and_then(|detail| detail.image_front_url.clone()))
                .or_else(|| detail.and_then(|detail| detail.image_small_url.clone()))
                .or_else(|| detail.and_then(|detail| detail.image_url.clone()))
            {
                result.img_src = Some(image);
            }
            if let Some(category) = detail.and_then(|detail| {
                detail
                    .categories_tags
                    .as_ref()
                    .and_then(|tags| tags.iter().find(|tag| tag.starts_with("en:")))
            }) {
                result.metadata.get_or_insert_with(Vec::new).push((
                    "category".into(),
                    category.trim_start_matches("en:").to_string(),
                ));
            }
            // Open Food Facts knows no prices, only the shops
            result.kind = ResultKind::Product(Product {
                merchant: detail
                    .and_then(|detail| detail.stores.clone())
                    .unwrap_or_default(),
                ..Default::default()
            });
            results.push(result);
        }
        Ok(results)
    }
}

// -------------------------------------------------------------- crates.io --

/// The crates of the rust registry.
pub struct Crates {
    base: Base,
}

impl Crates {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct CratesResponse {
    #[serde(default)]
    crates: Vec<Crate>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Crate {
    name: String,
    description: Option<String>,
    downloads: u64,
    newest_version: Option<String>,
    max_stable_version: Option<String>,
    max_version: Option<String>,
    updated_at: Option<String>,
    keywords: Option<Vec<String>>,
    homepage: Option<String>,
    repository: Option<String>,
}

#[async_trait]
impl Engine for Crates {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "crates.io"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://crates.io/api/v1/crates?q={}&per_page=20",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let mut results = Self::parse(&body)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl Crates {
    /// The crates of a search (upstream `crates.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        let response: CratesResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for item in response.crates {
            let mut result = SearchResult::new(
                format!("https://crates.io/crates/{}", item.name),
                item.name.clone(),
                item.description.unwrap_or_default(),
            );
            result.category = "it".into();
            result
                .metadata
                .get_or_insert_with(Vec::new)
                .push(("downloads".into(), item.downloads.to_string()));
            result.published_date = item.updated_at;
            result.kind = ResultKind::Package(Package {
                package_name: item.name,
                version: item
                    .newest_version
                    .or(item.max_stable_version)
                    .or(item.max_version)
                    .unwrap_or_default(),
                tags: item.keywords.unwrap_or_default(),
                popularity: format!("{} downloads", item.downloads),
                homepage: item.homepage.unwrap_or_default(),
                source_code_url: item.repository.unwrap_or_default(),
                ..Default::default()
            });
            results.push(result);
        }
        Ok(results)
    }
}

// -------------------------------------------------------------- Docker Hub --

/// The images of Docker Hub.
pub struct DockerHub {
    base: Base,
}

impl DockerHub {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct DockerResponse {
    #[serde(default)]
    results: Vec<DockerRepo>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DockerRepo {
    repo_name: String,
    short_description: Option<String>,
    star_count: u32,
    pull_count: u64,
    repo_owner: Option<String>,
    is_official: bool,
}

#[async_trait]
impl Engine for DockerHub {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "docker hub"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://hub.docker.com/v2/search/repositories/?query={}&page_size=20",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let mut results = Self::parse(&body)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl DockerHub {
    /// The repositories of a search (upstream `docker_hub.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        let response: DockerResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for item in response.results {
            // an official image lives under `_/`
            let path = if item.is_official { "_" } else { "r" };
            let mut result = SearchResult::new(
                format!("https://hub.docker.com/{path}/{}", item.repo_name),
                item.repo_name.clone(),
                item.short_description.unwrap_or_default(),
            );
            result.category = "it".into();
            result.metadata = Some(vec![
                ("stars".into(), item.star_count.to_string()),
                ("pulls".into(), item.pull_count.to_string()),
            ]);
            let maintainer = match item.repo_owner.filter(|owner| !owner.is_empty()) {
                Some(owner) => owner,
                None if item.is_official => "Docker Official Images".to_string(),
                None => item
                    .repo_name
                    .split_once('/')
                    .map(|(owner, _)| owner.to_string())
                    .unwrap_or_default(),
            };
            result.kind = ResultKind::Package(Package {
                package_name: item.repo_name,
                maintainer,
                popularity: format!("{} pulls, {} stars", item.pull_count, item.star_count),
                ..Default::default()
            });
            results.push(result);
        }
        Ok(results)
    }
}

// ----------------------------------------------------------------- PubMed --

/// The papers of PubMed.
pub struct PubMed {
    base: Base,
}

impl PubMed {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct EsearchResponse {
    esearchresult: EsearchResult,
}

#[derive(Debug, Default, Deserialize)]
struct EsearchResult {
    #[serde(default)]
    idlist: Vec<String>,
}

#[derive(Deserialize)]
struct EsummaryResponse {
    result: EsummaryResult,
}

#[derive(Deserialize)]
struct EsummaryResult {
    #[serde(default)]
    uids: Vec<String>,
    #[serde(default)]
    #[serde(flatten)]
    items: std::collections::HashMap<String, EsummaryItem>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EsummaryItem {
    title: String,
    pubdate: String,
    /// "2026/12/04 00:00"
    sortpubdate: String,
    fulljournalname: String,
    volume: String,
    issue: String,
    pages: String,
    authors: Vec<EsummaryName>,
    articleids: Vec<EsummaryId>,
    issn: String,
    essn: String,
    pubtype: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EsummaryName {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EsummaryId {
    idtype: String,
    value: String,
}

#[async_trait]
impl Engine for PubMed {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "pubmed"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let search_url = format!(
            "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi?db=pubmed&term={}&retmax=20&retmode=json",
            encode_query(&ctx.query)
        );
        let search: EsearchResponse = ctx.http.get_json(&search_url).await?;
        if search.esearchresult.idlist.is_empty() {
            return Err(EngineError::NoResults);
        }

        let ids = search.esearchresult.idlist.join(",");
        let summary_url = format!(
            "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi?db=pubmed&id={}&retmode=json",
            ids
        );
        let body = ctx.http.get_text(&summary_url).await?;
        let mut results = Self::parse(&body)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl PubMed {
    /// The papers of an esummary answer.
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        let mut summary: EsummaryResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for uid in &summary.result.uids {
            let Some(item) = summary.result.items.remove(uid) else {
                continue;
            };
            // "2026/12/04 00:00" -> "2026-12-04"; "2026 Dec 4" is no date
            let date = item
                .sortpubdate
                .get(..10)
                .map(|day| day.replace('/', "-"))
                .filter(|day| jiff::civil::Date::strptime("%Y-%m-%d", day).is_ok())
                .or(Some(item.pubdate));
            let fields = Paper {
                authors: item.authors.into_iter().map(|author| author.name).collect(),
                journal: item.fulljournalname,
                volume: item.volume,
                number: item.issue,
                pages: item.pages,
                doi: item
                    .articleids
                    .into_iter()
                    .find(|id| id.idtype == "doi")
                    .map(|id| id.value)
                    .unwrap_or_default(),
                issn: [item.issn, item.essn]
                    .into_iter()
                    .filter(|issn| !issn.is_empty())
                    .collect(),
                kind: item.pubtype.join(", "),
                ..Default::default()
            };
            results.push(paper(
                format!("https://pubmed.ncbi.nlm.nih.gov/{uid}/"),
                item.title,
                "",
                date,
                fields,
            ));
        }
        Ok(results)
    }
}

// ------------------------------------------------------------- Europe PMC --

/// The papers of Europe PMC.
pub struct EuropePmc {
    base: Base,
}

impl EuropePmc {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct EuropeResponse {
    #[serde(default, rename = "resultList")]
    result_list: EuropeResultList,
}

#[derive(Debug, Default, Deserialize)]
struct EuropeResultList {
    #[serde(default)]
    result: Vec<EuropeItem>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct EuropeItem {
    title: String,
    author_string: String,
    journal_title: String,
    pub_year: String,
    first_publication_date: String,
    pmid: String,
    pmcid: String,
    id: String,
    source: String,
    doi: String,
    journal_volume: String,
    issue: String,
    page_info: String,
    /// "1932-7447; 1932-7455; "
    journal_issn: String,
    pub_type: String,
    is_open_access: String,
    #[serde(rename = "hasPDF")]
    has_pdf: String,
}

#[async_trait]
impl Engine for EuropePmc {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "europepmc"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://www.ebi.ac.uk/europepmc/webservices/rest/search?query={}&format=json&pageSize=20",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let mut results = Self::parse(&body)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl EuropePmc {
    /// The papers of a search (upstream `europepmc.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        let response: EuropeResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for item in response.result_list.result {
            let id = if item.pmid.is_empty() {
                item.id.clone()
            } else {
                item.pmid.clone()
            };
            let link = if item.source == "MED" {
                format!("https://pubmed.ncbi.nlm.nih.gov/{id}/")
            } else {
                format!(
                    "https://europepmc.org/article/{}/{id}",
                    item.source.to_lowercase()
                )
            };
            let list = |text: &str, separator: char| -> Vec<String> {
                text.split(separator)
                    .map(|part| part.trim().trim_end_matches('.').to_string())
                    .filter(|part| !part.is_empty())
                    .collect()
            };
            let open = item.is_open_access == "Y" && item.has_pdf == "Y" && !item.pmcid.is_empty();
            let fields = Paper {
                authors: list(&item.author_string, ','),
                journal: item.journal_title,
                volume: item.journal_volume,
                number: item.issue,
                pages: item.page_info,
                doi: item.doi,
                issn: list(&item.journal_issn, ';'),
                kind: item.pub_type,
                pdf_url: if open {
                    format!("https://europepmc.org/articles/{}?pdf=render", item.pmcid)
                } else {
                    String::new()
                },
                ..Default::default()
            };
            let date = if item.first_publication_date.is_empty() {
                item.pub_year
            } else {
                item.first_publication_date
            };
            results.push(paper(
                link,
                html_to_text(&item.title),
                "",
                Some(date),
                fields,
            ));
        }
        Ok(results)
    }
}

// -------------------------------------------------------- the registries --

/// A package registry (packagist, rubygems, nuget, hex.pm, maven).
pub struct Registry {
    base: Base,
    kind: RegistryKind,
}

/// The registries we know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryKind {
    Packagist,
    RubyGems,
    NuGet,
    Hex,
    Maven,
}

impl Registry {
    pub fn new(settings: EngineSettings, kind: RegistryKind) -> Self {
        Self {
            base: Base::new(settings),
            kind,
        }
    }
}

#[derive(Deserialize)]
struct PackagistResponse {
    #[serde(default)]
    results: Vec<PackagistItem>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PackagistItem {
    name: String,
    description: String,
    url: String,
    repository: Option<String>,
    downloads: u64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RubyGem {
    name: String,
    version: String,
    downloads: u64,
    info: String,
    authors: Option<String>,
    licenses: Option<Vec<String>>,
    homepage_uri: Option<String>,
    source_code_uri: Option<String>,
}

#[derive(Deserialize)]
struct NuGetResponse {
    #[serde(default)]
    data: Vec<NuGetItem>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct NuGetItem {
    id: String,
    version: String,
    title: String,
    description: String,
    authors: Vec<String>,
    tags: Vec<String>,
    total_downloads: u64,
    project_url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct HexPackage {
    name: String,
    releases: Vec<HexRelease>,
    downloads: HexDownloads,
    meta: HexMeta,
    latest_stable_version: Option<String>,
    latest_version: Option<String>,
    docs_html_url: Option<String>,
    updated_at: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct HexRelease {
    #[serde(default)]
    version: String,
}

#[derive(Debug, Default, Deserialize)]
struct HexDownloads {
    #[serde(default)]
    recent: u64,
    #[serde(default)]
    all: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct HexMeta {
    description: Option<String>,
    licenses: Vec<String>,
    maintainers: Vec<String>,
    /// "GitHub" -> url
    links: std::collections::HashMap<String, String>,
}

#[derive(Deserialize)]
struct MavenResponse {
    response: MavenDocs,
}

#[derive(Deserialize)]
struct MavenDocs {
    #[serde(default)]
    docs: Vec<MavenDoc>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct MavenDoc {
    id: String,
    a: String,
    g: String,
    latest_version: String,
    /// milliseconds since the epoch
    timestamp: Option<i64>,
    version_count: Option<u64>,
}

#[async_trait]
impl Engine for Registry {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        match self.kind {
            RegistryKind::Packagist => "packagist",
            RegistryKind::RubyGems => "rubygems",
            RegistryKind::NuGet => "nuget",
            RegistryKind::Hex => "hex.pm",
            RegistryKind::Maven => "maven",
        }
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let query = encode_query(&ctx.query);
        let page = ctx.pageno;
        let url = match self.kind {
            RegistryKind::Packagist => {
                format!("https://packagist.org/search.json?q={query}&per_page=20&page={page}")
            }
            RegistryKind::RubyGems => {
                format!("https://rubygems.org/api/v1/search.json?query={query}&page={page}")
            }
            RegistryKind::NuGet => {
                format!("https://azuresearch-usnc.nuget.org/query?q={query}&take=20")
            }
            RegistryKind::Hex => {
                format!("https://hex.pm/api/packages?search={query}&sort=recent_downloads")
            }
            RegistryKind::Maven => {
                format!("https://search.maven.org/solrsearch/select?q={query}&rows=20&wt=json")
            }
        };
        let body = ctx.http.get_text(&url).await?;
        let mut results = Self::parse(self.kind, &body)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl Registry {
    /// The packages of a search of the registry.
    pub fn parse(kind: RegistryKind, body: &str) -> EngineResult<Vec<SearchResult>> {
        fn decode<T: serde::de::DeserializeOwned>(body: &str) -> EngineResult<T> {
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))
        }
        fn package(
            url: String,
            title: String,
            content: String,
            metadata: Vec<(String, String)>,
            fields: Package,
        ) -> SearchResult {
            let mut result = SearchResult::new(url, title, content);
            result.category = "it".into();
            result.metadata = (!metadata.is_empty()).then_some(metadata);
            result.kind = ResultKind::Package(fields);
            result
        }

        let results = match kind {
            RegistryKind::Packagist => decode::<PackagistResponse>(body)?
                .results
                .into_iter()
                .map(|item| {
                    package(
                        item.url,
                        item.name.clone(),
                        item.description,
                        vec![("downloads".into(), item.downloads.to_string())],
                        Package {
                            // "vendor/package"
                            maintainer: item
                                .name
                                .split_once('/')
                                .map(|(vendor, _)| vendor.to_string())
                                .unwrap_or_default(),
                            package_name: item.name,
                            popularity: format!("{} downloads", item.downloads),
                            source_code_url: item.repository.unwrap_or_default(),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            RegistryKind::RubyGems => decode::<Vec<RubyGem>>(body)?
                .into_iter()
                .map(|item| {
                    package(
                        format!("https://rubygems.org/gems/{}", item.name),
                        item.name.clone(),
                        item.info,
                        vec![
                            ("version".into(), item.version.clone()),
                            ("downloads".into(), item.downloads.to_string()),
                        ],
                        Package {
                            package_name: item.name,
                            version: item.version,
                            maintainer: item.authors.unwrap_or_default(),
                            popularity: format!("{} downloads", item.downloads),
                            license_name: item.licenses.unwrap_or_default().join(", "),
                            homepage: item.homepage_uri.unwrap_or_default(),
                            source_code_url: item.source_code_uri.unwrap_or_default(),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            RegistryKind::NuGet => decode::<NuGetResponse>(body)?
                .data
                .into_iter()
                .map(|item| {
                    package(
                        format!("https://www.nuget.org/packages/{}", item.id),
                        item.title,
                        item.description,
                        vec![("downloads".into(), item.total_downloads.to_string())],
                        Package {
                            package_name: item.id,
                            version: item.version,
                            maintainer: item.authors.join(", "),
                            tags: item.tags,
                            popularity: format!("{} downloads", item.total_downloads),
                            homepage: item.project_url.unwrap_or_default(),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            RegistryKind::Hex => decode::<Vec<HexPackage>>(body)?
                .into_iter()
                .map(|item| {
                    let version = item
                        .latest_stable_version
                        .or(item.latest_version)
                        .or_else(|| item.releases.first().map(|release| release.version.clone()))
                        .unwrap_or_default();
                    let source = item
                        .meta
                        .links
                        .iter()
                        .find(|(name, _)| {
                            matches!(
                                name.to_lowercase().as_str(),
                                "github" | "gitlab" | "source" | "repository"
                            )
                        })
                        .map(|(_, url)| url.clone())
                        .unwrap_or_default();
                    let mut result = package(
                        format!("https://hex.pm/packages/{}", item.name),
                        item.name.clone(),
                        item.meta.description.unwrap_or_default(),
                        vec![
                            ("version".into(), version.clone()),
                            ("releases".into(), item.releases.len().to_string()),
                            ("downloads".into(), item.downloads.recent.to_string()),
                            ("downloads all".into(), item.downloads.all.to_string()),
                        ],
                        Package {
                            package_name: item.name,
                            version,
                            maintainer: item.meta.maintainers.join(", "),
                            popularity: format!("{} recent downloads", item.downloads.recent),
                            license_name: item.meta.licenses.join(", "),
                            homepage: item.docs_html_url.unwrap_or_default(),
                            source_code_url: source,
                            ..Default::default()
                        },
                    );
                    result.published_date = item.updated_at;
                    result
                })
                .collect(),
            RegistryKind::Maven => decode::<MavenResponse>(body)?
                .response
                .docs
                .into_iter()
                .map(|item| {
                    let mut result = package(
                        format!(
                            "https://central.sonatype.com/artifact/{}/{}",
                            item.g, item.a
                        ),
                        item.a,
                        item.id.clone(),
                        Vec::new(),
                        Package {
                            package_name: item.id,
                            version: item.latest_version,
                            maintainer: item.g,
                            popularity: item
                                .version_count
                                .map(|count| format!("{count} versions"))
                                .unwrap_or_default(),
                            ..Default::default()
                        },
                    );
                    result.published_date = item
                        .timestamp
                        .and_then(|millis| jiff::Timestamp::from_millisecond(millis).ok())
                        .map(|time| time.strftime("%Y-%m-%dT%H:%M:%S").to_string());
                    result
                })
                .collect(),
        };
        Ok(results)
    }
}

/// The text of an html string.
fn html_to_text(text: &str) -> String {
    sxn_core::util::html_to_text(text)
}
