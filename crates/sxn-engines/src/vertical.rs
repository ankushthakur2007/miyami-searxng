//! Engines for the vertical tabs that the big engines do not cover:
//! maps (OpenStreetMap), books (Open Library), science (OpenAlex) and music
//! (MusicBrainz).  All of them have a free API without a key.

use async_trait::async_trait;
use serde::Deserialize;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Address, Osm, Paper, Place as MapPlace, ResultKind, SearchResult};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::Base;
use crate::science::{citations, paper};

// ------------------------------------------------------------------ maps --

/// OpenStreetMap places (Nominatim).
pub struct Maps {
    base: Base,
}

impl Maps {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Place {
    name: String,
    display_name: String,
    lat: String,
    lon: String,
    osm_type: String,
    osm_id: Option<u64>,
    boundingbox: Vec<String>,
    geojson: Option<serde_json::Value>,
    address: std::collections::HashMap<String, String>,
}

#[async_trait]
impl Engine for Maps {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "maps"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // the outlines are simplified to ~1 km: upstream's full polygons of a
        // country weigh megabytes
        let url = format!(
            "https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit=20&addressdetails=1&polygon_geojson=1&polygon_threshold=0.01",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let results = Self::parse(&body, self.base.name())?;
        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

impl Maps {
    /// The places of a Nominatim answer (upstream `openstreetmap.py`).
    pub fn parse(body: &str, engine: &str) -> EngineResult<Vec<SearchResult>> {
        let places: Vec<Place> =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for mut place in places {
            let title = if place.name.is_empty() {
                place.display_name.clone()
            } else {
                place.name.clone()
            };
            if title.is_empty() {
                continue;
            }
            let url = match place.osm_id {
                Some(id) if !place.osm_type.is_empty() => {
                    format!("https://www.openstreetmap.org/{}/{id}", place.osm_type)
                }
                _ => format!(
                    "https://www.openstreetmap.org/?mlat={}&mlon={}#map=13/{}/{}",
                    place.lat, place.lon, place.lat, place.lon
                ),
            };
            let has_address = !place.address.is_empty();
            let mut field = |key: &str| place.address.remove(key).unwrap_or_default();
            let address = has_address.then(|| Address {
                name: place.name.clone(),
                house_number: field("house_number"),
                road: field("road"),
                locality: ["city", "town", "village"]
                    .into_iter()
                    .map(&mut field)
                    .find(|value| !value.is_empty())
                    .unwrap_or_default(),
                postcode: field("postcode"),
                country: field("country"),
                country_code: field("country_code"),
            });
            // a node has no outline: its point, like upstream
            let geojson = place.geojson.or_else(|| {
                (place.osm_type == "node").then(|| {
                    serde_json::json!({
                        "type": "Point",
                        "coordinates": [
                            place.lon.parse::<f64>().unwrap_or_default(),
                            place.lat.parse::<f64>().unwrap_or_default()
                        ]
                    })
                })
            });
            let mut result = SearchResult::new(url, title, "");
            result.category = "maps".into();
            result.engine = engine.to_string();
            result.kind = ResultKind::Map(MapPlace {
                latitude: place.lat,
                longitude: place.lon,
                boundingbox: place.boundingbox,
                geojson,
                address,
                osm: place.osm_id.map(|id| Osm {
                    kind: place.osm_type,
                    id,
                }),
            });
            results.push(result);
        }
        Ok(results)
    }
}

// ----------------------------------------------------------------- books --

/// Books (Open Library).
pub struct Books {
    base: Base,
}

impl Books {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct BookSearch {
    #[serde(default)]
    docs: Vec<Book>,
}

#[derive(Deserialize)]
struct Book {
    #[serde(default)]
    title: String,
    #[serde(default)]
    author_name: Vec<String>,
    #[serde(default)]
    first_publish_year: Option<i32>,
    #[serde(default)]
    key: String,
    #[serde(default)]
    subject: Vec<String>,
}

#[async_trait]
impl Engine for Books {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "books"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://openlibrary.org/search.json?q={}&limit=20&fields=title,author_name,first_publish_year,key,subject",
            encode_query(&ctx.query)
        );
        let search: BookSearch = ctx.http.get_json(&url).await?;

        let mut results = Vec::new();
        for book in search.docs {
            if book.title.is_empty() {
                continue;
            }
            let author = book.author_name.first().cloned().unwrap_or_default();
            let content = match (&author, book.first_publish_year) {
                (author, Some(year)) if !author.is_empty() => format!("{author} ({year})"),
                (_, Some(year)) => year.to_string(),
                (author, None) => author.clone(),
            };
            let link = if book.key.is_empty() {
                format!(
                    "https://openlibrary.org/search?q={}",
                    encode_query(&ctx.query)
                )
            } else {
                format!("https://openlibrary.org{}", book.key)
            };
            let mut result = SearchResult::new(link, book.title.clone(), content);
            result.category = "books".into();
            result.engine = self.base.name().to_string();
            if let Some(subject) = book.subject.first() {
                result
                    .metadata
                    .get_or_insert_with(Vec::new)
                    .push(("subject".into(), subject.clone()));
            }
            results.push(result);
        }

        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}

// --------------------------------------------------------------- science --

/// Scientific papers (OpenAlex).
pub struct Papers {
    base: Base,
}

impl Papers {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct OpenAlexResponse {
    #[serde(default)]
    results: Vec<Work>,
}

// most fields of OpenAlex can be null
#[derive(Deserialize, Default)]
#[serde(default)]
struct Work {
    id: Option<String>,
    title: Option<String>,
    doi: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    publication_date: Option<String>,
    cited_by_count: Option<u64>,
    primary_location: Option<Location>,
    open_access: Option<OpenAccess>,
    authorships: Vec<Authorship>,
    biblio: Option<Biblio>,
    concepts: Vec<Named>,
    abstract_inverted_index: Option<std::collections::HashMap<String, Vec<usize>>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Location {
    landing_page_url: Option<String>,
    pdf_url: Option<String>,
    source: Option<Source>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Source {
    display_name: Option<String>,
    host_organization_name: Option<String>,
    issn: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OpenAccess {
    oa_url: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Authorship {
    author: Option<Named>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    display_name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Biblio {
    volume: Option<String>,
    issue: Option<String>,
    first_page: Option<String>,
    last_page: Option<String>,
}

/// The abstract of OpenAlex: every word with its positions.
fn abstract_text(index: &std::collections::HashMap<String, Vec<usize>>) -> String {
    let mut words: Vec<(usize, &str)> = index
        .iter()
        .flat_map(|(word, positions)| {
            positions
                .iter()
                .map(move |position| (*position, word.as_str()))
        })
        .collect();
    words.sort_unstable();
    words
        .into_iter()
        .map(|(_, word)| word)
        .collect::<Vec<_>>()
        .join(" ")
}

#[async_trait]
impl Engine for Papers {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "openalex"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.openalex.org/works?search={}&per-page=20",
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

impl Papers {
    /// The works of an OpenAlex answer (upstream `openalex.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        let response: OpenAlexResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for work in response.results {
            let Some(title) = work.title.filter(|title| !title.is_empty()) else {
                continue;
            };
            let location = work.primary_location.unwrap_or_default();
            let landing = location.landing_page_url.unwrap_or_default();
            let Some(url) = [Some(landing.clone()), work.id]
                .into_iter()
                .flatten()
                .find(|url| !url.is_empty())
            else {
                continue;
            };
            let source = location.source.unwrap_or_default();
            let biblio = work.biblio.unwrap_or_default();
            let pages = match (biblio.first_page, biblio.last_page) {
                (Some(first), Some(last)) if first != last => format!("{first}-{last}"),
                (Some(page), _) | (None, Some(page)) => page,
                (None, None) => String::new(),
            };
            let fields = Paper {
                authors: work
                    .authorships
                    .into_iter()
                    .filter_map(|authorship| authorship.author?.display_name)
                    .collect(),
                journal: source.display_name.unwrap_or_default(),
                publisher: source.host_organization_name.unwrap_or_default(),
                volume: biblio.volume.unwrap_or_default(),
                number: biblio.issue.unwrap_or_default(),
                pages,
                doi: work
                    .doi
                    .unwrap_or_default()
                    .trim_start_matches("https://doi.org/")
                    .to_string(),
                issn: source.issn.unwrap_or_default(),
                pdf_url: location
                    .pdf_url
                    .or(work.open_access.and_then(|access| access.oa_url))
                    .unwrap_or_default(),
                html_url: landing,
                kind: work.kind.unwrap_or_default(),
                tags: work
                    .concepts
                    .into_iter()
                    .filter_map(|concept| concept.display_name)
                    .collect(),
                comments: citations(work.cited_by_count),
                ..Default::default()
            };
            let content = work
                .abstract_inverted_index
                .as_ref()
                .map(abstract_text)
                .unwrap_or_default();
            results.push(paper(url, title, &content, work.publication_date, fields));
        }
        Ok(results)
    }
}

// ----------------------------------------------------------------- music --

/// Music (MusicBrainz).
pub struct Music {
    base: Base,
}

impl Music {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[derive(Deserialize)]
struct ReleaseSearch {
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    #[serde(default)]
    title: String,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<ArtistCredit>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    id: String,
}

#[derive(Deserialize)]
struct ArtistCredit {
    #[serde(default)]
    name: String,
}

#[async_trait]
impl Engine for Music {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "musicbrainz"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://musicbrainz.org/ws/2/release/?query={}&fmt=json&limit=20",
            encode_query(&ctx.query)
        );
        let search: ReleaseSearch = ctx.http.get_json(&url).await?;

        let mut results = Vec::new();
        for release in search.releases {
            if release.title.is_empty() {
                continue;
            }
            let artist = release
                .artist_credit
                .iter()
                .map(|credit| credit.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            let content = match (&artist, &release.date) {
                (artist, Some(date)) if !artist.is_empty() => format!("{artist} ({date})"),
                (_, Some(date)) => date.clone(),
                (artist, None) => artist.clone(),
            };
            let link = format!("https://musicbrainz.org/release/{}", release.id);
            let mut result = SearchResult::new(link, release.title, content);
            result.category = "music".into();
            result.engine = self.base.name().to_string();
            results.push(result);
        }

        if results.is_empty() {
            return Err(EngineError::NoResults);
        }
        Ok(EngineResponse::with_results(results))
    }
}
