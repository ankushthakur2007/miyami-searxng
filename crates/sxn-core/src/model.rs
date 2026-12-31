//! Core domain model for searxng-rs.
//!
//! The structures in this module mirror the JSON contract of the upstream
//! Python SearXNG implementation (see `searx/result_types/_base.py`) so that
//! existing clients keep working unchanged.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Safe-search level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SafeSearch {
    /// 0 - no filtering
    #[default]
    Off = 0,
    /// 1 - moderate filtering
    Moderate = 1,
    /// 2 - strict filtering
    Strict = 2,
}

impl SafeSearch {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(SafeSearch::Off),
            1 => Some(SafeSearch::Moderate),
            2 => Some(SafeSearch::Strict),
            _ => None,
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            SafeSearch::Off => 0,
            SafeSearch::Moderate => 1,
            SafeSearch::Strict => 2,
        }
    }
}

/// Time range filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeRange {
    Day,
    Week,
    Month,
    Year,
}

impl TimeRange {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "day" => Some(TimeRange::Day),
            "week" => Some(TimeRange::Week),
            "month" => Some(TimeRange::Month),
            "year" => Some(TimeRange::Year),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TimeRange::Day => "day",
            TimeRange::Week => "week",
            TimeRange::Month => "month",
            TimeRange::Year => "year",
        }
    }
}

/// Search categories (mirrors upstream `searx.engines.categories`).
pub mod categories {
    pub const GENERAL: &str = "general";
    pub const IMAGES: &str = "images";
    pub const VIDEOS: &str = "videos";
    pub const NEWS: &str = "news";
    pub const MUSIC: &str = "music";
    pub const IT: &str = "it";
    pub const SCIENCE: &str = "science";
    pub const FILES: &str = "files";
    pub const SOCIAL_MEDIA: &str = "social media";
    pub const MAPS: &str = "maps";
    pub const BOOKS: &str = "books";
    pub const SCHOLAR: &str = "scholar";

    pub const ALL: &[&str] = &[
        GENERAL,
        IMAGES,
        VIDEOS,
        NEWS,
        MUSIC,
        IT,
        SCIENCE,
        FILES,
        SOCIAL_MEDIA,
        MAPS,
        BOOKS,
        SCHOLAR,
    ];
}

/// A single search result (a "main result" in upstream terms).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchResult {
    /// Target URL.
    pub url: String,
    /// Result title.
    #[serde(default)]
    pub title: String,
    /// Snippet / description.
    #[serde(default)]
    pub content: String,
    /// Name of the engine that produced this result.
    #[serde(default)]
    pub engine: String,
    /// All engines that returned this result (upstream uses a set).
    #[serde(default)]
    pub engines: BTreeSet<String>,
    /// Rank positions of the result inside each engine's result list.
    #[serde(default)]
    pub positions: Vec<usize>,
    /// Each engine's position of the result (engine, position): what the
    /// ranking reads (`positions` keeps upstream's JSON).
    #[serde(skip)]
    pub ranks: Vec<(String, usize)>,
    /// Ranking score (higher is better).
    #[serde(default)]
    pub score: f64,
    /// Category of the result.
    #[serde(default)]
    pub category: String,
    /// Publication date (free form, upstream uses RFC822-ish strings).
    #[serde(default, rename = "publishedDate")]
    pub published_date: Option<String>,
    /// Preview image of the result.
    #[serde(default)]
    pub img_src: Option<String>,
    /// Thumbnail of the result.
    #[serde(default)]
    pub thumbnail: Option<String>,
    /// The template used to render the result and its typed fields; they
    /// are serialized flat into the result (`"template": "paper.html"`).
    #[serde(flatten)]
    pub kind: ResultKind,
    /// Iframe source (videos).
    #[serde(default)]
    pub iframe_src: Option<String>,
    /// Priority: `low`, `normal` or `high`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// Additional metadata (`metadata` list of key/value pairs).
    #[serde(default)]
    pub metadata: Option<Vec<(String, String)>>,
    /// Parsed URL parts, mirrors upstream `parsed_url`.
    #[serde(default)]
    pub parsed_url: Option<Vec<String>>,
}

/// The template of a result with the fields it shows: upstream's typed
/// results (`searx/result_types`) and the keys its engines set for the
/// legacy templates.  The key names are the ones of upstream's JSON API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "template")]
pub enum ResultKind {
    #[default]
    #[serde(rename = "default.html")]
    Default,
    #[serde(rename = "images.html")]
    Image(Image),
    #[serde(rename = "videos.html")]
    Video(Video),
    #[serde(rename = "map.html")]
    Map(Place),
    #[serde(rename = "paper.html")]
    Paper(Paper),
    #[serde(rename = "packages.html")]
    Package(Package),
    #[serde(rename = "code.html")]
    Code(Code),
    #[serde(rename = "torrent.html")]
    Torrent(Torrent),
    #[serde(rename = "file.html")]
    File(File),
    #[serde(rename = "keyvalue.html")]
    KeyValue(KeyValue),
    #[serde(rename = "products.html")]
    Product(Product),
}

/// An image (`images.html`); the preview is [`SearchResult::thumbnail`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Image {
    /// "1920 x 1080"
    pub resolution: String,
    /// The format of the image ("png", "image/jpeg").
    pub img_format: String,
    /// The source of the image.
    pub source: String,
    /// Human readable size ("1.2 MB").
    pub filesize: String,
    /// The author of the image (upstream `MainResult.author`).
    pub author: String,
}

/// A video (`videos.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Video {
    /// The playing time ("12:34").
    pub length: String,
    pub views: String,
    pub author: String,
}

/// A place on the map (`map.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Place {
    /// WGS84 coordinates, as the engine gives them (Nominatim: strings).
    pub latitude: String,
    pub longitude: String,
    /// `[min lat, max lat, min lon, max lon]` (the order of Nominatim).
    pub boundingbox: Vec<String>,
    pub geojson: Option<serde_json::Value>,
    pub address: Option<Address>,
    pub osm: Option<Osm>,
}

/// The postal address of a place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Address {
    pub name: String,
    pub house_number: String,
    pub road: String,
    pub locality: String,
    pub postcode: String,
    pub country: String,
    pub country_code: String,
}

/// The OpenStreetMap object of a place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Osm {
    /// `node`, `way` or `relation`
    #[serde(rename = "type")]
    pub kind: String,
    pub id: u64,
}

/// A scientific paper or another document (`paper.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Paper {
    pub authors: Vec<String>,
    pub editor: String,
    pub publisher: String,
    pub journal: String,
    pub volume: String,
    /// The issue number of a journal article, or the number of a report.
    pub number: String,
    /// The page range ("12-34").
    pub pages: String,
    /// The DOI without the resolver ("10.1038/d41586-018-07848-2").
    pub doi: String,
    pub issn: Vec<String>,
    pub isbn: Vec<String>,
    pub pdf_url: String,
    pub html_url: String,
    /// The medium ("journal-article", "book", "pdf").
    #[serde(rename = "type")]
    pub kind: String,
    pub tags: Vec<String>,
    /// Free text shown below the content (citations, the arXiv comment).
    pub comments: String,
}

/// A software package (`packages.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Package {
    pub package_name: String,
    pub version: String,
    pub maintainer: String,
    pub tags: Vec<String>,
    /// Free text ("1234 stars", "5M downloads").
    pub popularity: String,
    pub license_name: String,
    pub license_url: String,
    pub homepage: String,
    pub source_code_url: String,
}

/// Lines of source code (`code.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Code {
    /// The language of the code ("rust"), empty when unknown.
    pub code_language: String,
    /// `(line number, line)` pairs; a jump in the numbers starts a new block.
    pub codelines: Vec<(usize, String)>,
    /// The line numbers to highlight.
    pub hl_lines: Vec<usize>,
    pub repository: String,
    pub filename: String,
}

/// A torrent (`torrent.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Torrent {
    pub seed: Option<u64>,
    pub leech: Option<u64>,
    /// Human readable size ("1.2 GB").
    pub filesize: String,
    /// The number of files.
    pub files: Option<u64>,
    pub magnetlink: String,
    pub torrentfile: String,
}

/// A file (`file.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct File {
    pub filename: String,
    /// Human readable size ("1.2 MB").
    pub size: String,
    /// A date of the file (free text: modified, created, published).
    pub time: String,
    pub mimetype: String,
    /// The base type of the mimetype (`audio`, `video`, `text`, ...).
    pub mtype: String,
    pub author: String,
    /// The URL of a player for the file (upstream `embedded`).
    pub embedded: String,
}

/// A table of keys and values (`keyvalue.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct KeyValue {
    /// The rows in their order (the JSON output makes an object of them).
    pub kvmap: Vec<(String, String)>,
    pub caption: String,
    pub key_title: String,
    pub value_title: String,
}

/// A product of a shop (`products.html`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Product {
    pub price: String,
    pub shipping: String,
    pub source_country: String,
    /// The shop(s) that sell the product.
    pub merchant: String,
}

impl SearchResult {
    pub fn new(
        url: impl Into<String>,
        title: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            url: url.into(),
            title: crate::util::collapse_whitespace(&title.into()),
            content: crate::util::truncate(&crate::util::collapse_whitespace(&content.into()), 320),
            ..Default::default()
        }
    }
}

/// An answer computed locally (calculator, unit converter, ...).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Answer {
    /// Answer text (a typed answer has none, like upstream).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answer: String,
    /// Optional URL the answer links to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Engine that produced the answer.
    #[serde(default)]
    pub engine: String,
    /// The template of the answer and its typed fields, serialized flat.
    #[serde(flatten)]
    pub kind: AnswerKind,
}

/// The answer types of upstream (`searx/result_types/answer.py`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "template")]
pub enum AnswerKind {
    /// A plain text answer.
    #[default]
    #[serde(rename = "answer/legacy.html")]
    Plain,
    #[serde(rename = "answer/translations.html")]
    Translations { translations: Vec<Translation> },
    #[serde(rename = "answer/weather.html")]
    Weather(Box<Weather>),
}

/// One translation of a translations answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Translation {
    pub text: String,
    pub transliteration: String,
    pub examples: Vec<String>,
    pub definitions: Vec<String>,
    pub synonyms: Vec<String>,
}

/// A weather answer: the current weather and the forecasts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Weather {
    pub current: WeatherItem,
    pub forecasts: Vec<WeatherItem>,
    /// The weather service the data comes from.
    pub service: String,
}

/// The weather at one place and time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WeatherItem {
    pub location: GeoLocation,
    pub temperature: Measure,
    /// "light rain showers"
    pub condition: String,
    /// The time of a forecast (ISO 8601), none for the current weather.
    pub datetime: Option<String>,
    /// One line about the weather ("Berlin: 12 °C, cloudy").
    pub summary: String,
    pub feels_like: Option<Measure>,
    pub pressure: Option<Measure>,
    pub humidity: Option<Measure>,
    /// The direction the wind comes from (unit "°").
    pub wind_from: Option<Measure>,
    pub wind_speed: Option<Measure>,
    /// Percent of the sky covered by clouds.
    pub cloud_cover: Option<i64>,
}

/// A place of the weather answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GeoLocation {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
    pub elevation: f64,
    pub country_code: String,
    pub timezone: String,
}

/// A value with its unit (`{"val": 12.5, "unit": "°C"}`, like upstream).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Measure {
    pub val: f64,
    pub unit: String,
}

/// An infobox (knowledge panel) attached to the result list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Infobox {
    /// Infobox id (engine specific).
    #[serde(default)]
    pub id: String,
    /// Engine that produced the infobox.
    #[serde(default)]
    pub engine: String,
    /// Infobox content, engine specific payload.
    #[serde(default)]
    pub content: serde_json::Value,
    /// Links related to the infobox.
    #[serde(default)]
    pub urls: Vec<InfoboxLink>,
}

/// A link inside an infobox.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InfoboxLink {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

/// Status of a single engine execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineStatus {
    /// Engine name.
    pub name: String,
    /// `success`, `failure` or `suspended` (the engine was not called).
    pub status: String,
    /// Optional error message / error type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Wall clock duration of the engine call in seconds.
    #[serde(default)]
    pub timing: f64,
    /// Number of results returned.
    #[serde(default)]
    pub result_count: usize,
}

/// The full result of a search request (upstream `ResultContainer`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchResponse {
    /// The (cleaned) query string.
    pub query: String,
    /// Merged, ordered results.
    pub results: Vec<SearchResult>,
    /// Computed answers.
    pub answers: Vec<Answer>,
    /// Spelling corrections.
    pub corrections: Vec<String>,
    /// Search suggestions.
    pub suggestions: Vec<String>,
    /// Knowledge panels.
    pub infoboxes: Vec<Infobox>,
    /// Engines that failed / timed out.
    pub unresponsive_engines: Vec<EngineStatus>,
    /// Per engine timings (engine name, total seconds).
    pub timings: Vec<(String, f64)>,
    /// True when more results are available (paging).
    pub paging: bool,
    /// Continuation data returned by engines for the next page.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub engine_data: BTreeMap<String, BTreeMap<String, String>>,
}

impl SearchResponse {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Default::default()
        }
    }
}

/// A fully resolved search request.
#[derive(Debug, Clone)]
pub struct SearchQuery {
    /// Cleaned query text (without bangs).
    pub query: String,
    /// Raw query text as sent by the user.
    pub raw_query: String,
    /// Engines that should be queried, as `name` + `category` pairs.
    pub engines: Vec<EngineRef>,
    /// Categories selected for this search.
    pub categories: Vec<String>,
    /// Language code, `auto` or `all`.
    pub language: String,
    /// Safe-search level.
    pub safesearch: SafeSearch,
    /// 1-based page number.
    pub pageno: usize,
    /// Optional time range filter.
    pub time_range: Option<TimeRange>,
    /// Optional hard timeout for the whole search (seconds).
    pub timeout_limit: Option<f64>,
    /// Per engine parameters coming from `engine_data-*` form fields.
    pub engine_data: std::collections::HashMap<String, std::collections::HashMap<String, String>>,
    /// Redirect to the first result (upstream `redirect_to_first_result`).
    pub redirect_to_first_result: bool,
    /// External bang redirect url.
    pub redirect_url: Option<String>,
}

/// Reference to an engine plus the category it is used for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EngineRef {
    pub name: String,
    pub category: String,
}

impl EngineRef {
    pub fn new(name: impl Into<String>, category: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            category: category.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_and_the_typed_fields_are_serialized_flat() {
        let plain = serde_json::to_value(SearchResult::new("https://a.org/", "a", "")).unwrap();
        assert_eq!(plain["template"], "default.html");

        let mut paper = SearchResult::new("https://a.org/", "a", "");
        paper.kind = ResultKind::Paper(Paper {
            doi: "10.1/x".into(),
            kind: "journal-article".into(),
            ..Default::default()
        });
        let value = serde_json::to_value(&paper).unwrap();
        assert_eq!(value["template"], "paper.html");
        assert_eq!(value["doi"], "10.1/x");
        assert_eq!(value["type"], "journal-article");
        assert_eq!(value["authors"], serde_json::json!([]));
        // the template names the variant when it is read back
        let back: SearchResult = serde_json::from_value(value).unwrap();
        assert_eq!(back.kind, paper.kind);

        let answer = Answer {
            engine: "lingva".into(),
            kind: AnswerKind::Translations {
                translations: vec![Translation {
                    text: "Hallo".into(),
                    ..Default::default()
                }],
            },
            ..Default::default()
        };
        let value = serde_json::to_value(&answer).unwrap();
        assert_eq!(value["template"], "answer/translations.html");
        assert_eq!(value["translations"][0]["text"], "Hallo");
        assert!(value.get("answer").is_none());
        let plain = serde_json::to_value(Answer {
            answer: "42".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(plain["template"], "answer/legacy.html");
        assert_eq!(plain["answer"], "42");
    }
}
