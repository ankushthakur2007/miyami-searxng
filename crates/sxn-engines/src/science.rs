//! Academic / scientific engines.

use async_trait::async_trait;
use quick_xml::events::Event;
use serde::Deserialize;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Paper, ResultKind, SearchResult};
use sxn_core::settings::EngineSettings;
use sxn_core::util::{encode_query, html_to_text};

use crate::general::{google_args, url_args, Base};
use crate::html;
use crate::xml::{append_text, attribute_value};

/// A paper result of the science category.
pub(crate) fn paper(
    url: String,
    title: String,
    content: &str,
    date: Option<String>,
    paper: Paper,
) -> SearchResult {
    let mut result = SearchResult::new(url, title, content);
    result.category = "science".into();
    result.published_date = date.filter(|date| !date.is_empty());
    result.kind = ResultKind::Paper(paper);
    result
}

/// "1234 citations", or nothing.
pub(crate) fn citations(count: Option<u64>) -> String {
    count
        .map(|count| format!("{count} citations"))
        .unwrap_or_default()
}

/// arXiv — the open access preprint server.
pub struct Arxiv {
    base: Base,
}

impl Arxiv {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Arxiv {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "arxiv"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://export.arxiv.org/api/query?search_query=all:{}&start={}&max_results=20",
            encode_query(&ctx.query),
            (ctx.pageno - 1) * 20
        );
        let body = ctx.http.get_text(&url).await?;
        Ok(EngineResponse::with_results(Self::parse(&body)))
    }
}

impl Arxiv {
    /// The papers of an arXiv Atom feed (upstream `arxiv.py`).
    pub fn parse(xml: &str) -> Vec<SearchResult> {
        #[derive(Default)]
        struct Entry {
            id: String,
            link: String,
            title: String,
            summary: String,
            published: String,
            paper: Paper,
        }

        let mut reader = quick_xml::Reader::from_str(xml);
        let mut results = Vec::new();
        let mut entry: Option<Entry> = None;
        let mut text = Some(String::new());
        loop {
            match reader.read_event() {
                Ok(Event::Start(element)) => {
                    if element.local_name().as_ref() == b"entry" {
                        entry = Some(Entry::default());
                    }
                    text = Some(String::new());
                }
                Ok(Event::Empty(element)) => {
                    let Some(entry) = entry.as_mut() else {
                        continue;
                    };
                    match element.local_name().as_ref() {
                        b"link"
                            if attribute_value(&element, b"title").as_deref() == Some("pdf") =>
                        {
                            entry.paper.pdf_url =
                                attribute_value(&element, b"href").unwrap_or_default();
                        }
                        b"link"
                            if attribute_value(&element, b"rel").as_deref()
                                == Some("alternate") =>
                        {
                            entry.link = attribute_value(&element, b"href").unwrap_or_default();
                        }
                        b"category" => entry.paper.tags.extend(attribute_value(&element, b"term")),
                        _ => {}
                    }
                }
                Ok(event @ (Event::Text(_) | Event::CData(_) | Event::GeneralRef(_))) => {
                    append_text(&mut text, event);
                }
                Ok(Event::End(element)) => {
                    let Some(current) = entry.as_mut() else {
                        continue;
                    };
                    let value = text.take().unwrap_or_default().trim().to_string();
                    text = Some(String::new());
                    match element.local_name().as_ref() {
                        b"id" => current.id = value,
                        b"title" => current.title = value,
                        b"summary" => current.summary = value,
                        b"published" => current.published = value,
                        b"name" => current.paper.authors.push(value),
                        b"doi" => current.paper.doi = value,
                        b"journal_ref" => current.paper.journal = value,
                        b"comment" => current.paper.comments = value,
                        b"entry" => {
                            let Entry {
                                id,
                                link,
                                title,
                                summary,
                                published,
                                paper: fields,
                            } = entry.take().unwrap_or_default();
                            let url = if link.is_empty() { id } else { link };
                            if !url.is_empty() {
                                results.push(paper(url, title, &summary, Some(published), fields));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        results
    }
}

/// Crossref — metadata for academic papers.
pub struct Crossref {
    base: Base,
}

impl Crossref {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Crossref {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "crossref"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.crossref.org/works?query={}&rows=20&offset={}&select=title,URL,abstract,author,issued,DOI,container-title,publisher,type,volume,issue,page,ISSN,ISBN,subject",
            encode_query(&ctx.query),
            (ctx.pageno - 1) * 20
        );
        let body = ctx.http.get_text(&url).await?;
        Ok(EngineResponse::with_results(Self::parse(&body)?))
    }
}

impl Crossref {
    /// The works of a crossref answer (upstream `crossref.py`).
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        #[derive(Deserialize)]
        struct ApiResponse {
            message: ApiMessage,
        }
        #[derive(Deserialize)]
        struct ApiMessage {
            #[serde(default)]
            items: Vec<ApiItem>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct ApiItem {
            title: Vec<String>,
            #[serde(rename = "URL")]
            url: String,
            #[serde(rename = "abstract")]
            abstract_text: String,
            #[serde(rename = "DOI")]
            doi: String,
            author: Vec<Author>,
            issued: Issued,
            #[serde(rename = "container-title")]
            container_title: Vec<String>,
            publisher: String,
            #[serde(rename = "type")]
            kind: String,
            volume: String,
            issue: String,
            page: String,
            #[serde(rename = "ISSN")]
            issn: Vec<String>,
            #[serde(rename = "ISBN")]
            isbn: Vec<String>,
            subject: Vec<String>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Author {
            given: String,
            family: String,
            // an organization
            name: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Issued {
            #[serde(rename = "date-parts")]
            date_parts: Vec<Vec<Option<u32>>>,
        }

        let response: ApiResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for item in response.message.items {
            // the files published along with a paper
            if item.kind == "component" {
                continue;
            }
            let first = |list: &[String]| list.first().cloned().unwrap_or_default();
            let (title, journal) = if item.kind == "book-chapter" {
                let mut book = first(&item.container_title);
                let chapter = first(&item.title);
                if !chapter.is_empty()
                    && chapter.trim().to_lowercase() != book.trim().to_lowercase()
                {
                    book = format!("{book} ({chapter})");
                }
                (book, String::new())
            } else if item.title.is_empty() {
                (first(&item.container_title), String::new())
            } else {
                (first(&item.title), first(&item.container_title))
            };
            let url = if item.url.is_empty() {
                format!("https://doi.org/{}", item.doi)
            } else {
                item.url
            };
            // [[2011, 8, 1]], [[2022]] or [[null]]; the missing parts are 1 like upstream
            let date = item.issued.date_parts.first().and_then(|parts| {
                let part = |index: usize, default: u32| match parts.get(index) {
                    Some(value) => *value,
                    None => Some(default),
                };
                Some(format!(
                    "{:04}-{:02}-{:02}",
                    part(0, 0).filter(|year| *year > 0)?,
                    part(1, 1)?,
                    part(2, 1)?
                ))
            });
            let fields = Paper {
                authors: item
                    .author
                    .iter()
                    .map(|author| {
                        if author.name.is_empty() {
                            format!("{} {}", author.given, author.family)
                                .trim()
                                .to_string()
                        } else {
                            author.name.clone()
                        }
                    })
                    .filter(|name| !name.is_empty())
                    .collect(),
                journal,
                publisher: item.publisher,
                volume: item.volume,
                number: item.issue,
                pages: item.page,
                doi: item.doi,
                issn: item.issn,
                isbn: item.isbn,
                kind: item.kind,
                tags: item.subject,
                ..Default::default()
            };
            results.push(paper(
                url,
                title,
                &html_to_text(&item.abstract_text),
                date,
                fields,
            ));
        }
        Ok(results)
    }
}

/// Semantic Scholar.
pub struct SemanticScholar {
    base: Base,
}

impl SemanticScholar {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for SemanticScholar {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "semantic scholar"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.semanticscholar.org/graph/v1/paper/search?query={}&limit=20&offset={}&fields=title,url,abstract,year,authors,venue,journal,externalIds,openAccessPdf,publicationDate,publicationTypes,fieldsOfStudy,citationCount",
            encode_query(&ctx.query),
            (ctx.pageno - 1) * 20
        );
        let body = ctx.http.get_text(&url).await.map_err(|error| match error {
            EngineError::Http(message) if message.contains("429") => EngineError::TooManyRequests,
            other => other,
        })?;
        Ok(EngineResponse::with_results(Self::parse(&body)?))
    }
}

impl SemanticScholar {
    /// The papers of a search of the graph api.
    pub fn parse(body: &str) -> EngineResult<Vec<SearchResult>> {
        // most fields can be null
        #[derive(Deserialize)]
        struct ApiResponse {
            #[serde(default)]
            data: Vec<ApiItem>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct ApiItem {
            title: Option<String>,
            url: Option<String>,
            #[serde(rename = "abstract")]
            abstract_text: Option<String>,
            year: Option<i32>,
            authors: Vec<Name>,
            venue: Option<String>,
            journal: Option<Journal>,
            external_ids: Option<std::collections::HashMap<String, serde_json::Value>>,
            open_access_pdf: Option<Pdf>,
            publication_date: Option<String>,
            publication_types: Option<Vec<String>>,
            fields_of_study: Option<Vec<String>>,
            citation_count: Option<u64>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Name {
            name: Option<String>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Journal {
            name: Option<String>,
            volume: Option<String>,
            pages: Option<String>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Pdf {
            url: Option<String>,
        }

        let response: ApiResponse =
            serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))?;
        let mut results = Vec::new();
        for item in response.data {
            let (Some(url), Some(title)) = (item.url, item.title) else {
                continue;
            };
            let journal = item.journal.unwrap_or_default();
            let fields = Paper {
                authors: item
                    .authors
                    .into_iter()
                    .filter_map(|author| author.name)
                    .collect(),
                journal: journal
                    .name
                    .filter(|name| !name.is_empty())
                    .or(item.venue)
                    .unwrap_or_default(),
                volume: journal.volume.unwrap_or_default().trim().to_string(),
                pages: journal.pages.unwrap_or_default().trim().to_string(),
                doi: item
                    .external_ids
                    .as_ref()
                    .and_then(|ids| ids.get("DOI"))
                    .and_then(|doi| doi.as_str())
                    .unwrap_or_default()
                    .to_string(),
                pdf_url: item
                    .open_access_pdf
                    .and_then(|pdf| pdf.url)
                    .unwrap_or_default(),
                kind: item.publication_types.unwrap_or_default().join(", "),
                tags: item.fields_of_study.unwrap_or_default(),
                comments: citations(item.citation_count),
                ..Default::default()
            };
            let date = item
                .publication_date
                .or_else(|| item.year.map(|year| year.to_string()));
            results.push(paper(
                url,
                title,
                &item.abstract_text.unwrap_or_default(),
                date,
                fields,
            ));
        }
        Ok(results)
    }
}

/// Google Scholar (scholar.google.com).
pub struct GoogleScholar {
    base: Base,
}

impl GoogleScholar {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for GoogleScholar {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "google scholar"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://scholar.google.com/scholar?q={}{}&num=20&start={}",
            encode_query(&ctx.query),
            url_args(&google_args(&self.base.traits, ctx.searxng_locale())),
            (ctx.pageno - 1) * 20
        );
        // the Accept-Language of the search locale is set by the search
        let body = ctx.http.get_text(&url).await?;

        if body.contains("not a robot") || body.contains("/sorry/index") {
            return Err(EngineError::Captcha);
        }
        Ok(EngineResponse::with_results(Self::parse(&body)))
    }
}

impl GoogleScholar {
    /// The papers of a result page (upstream `google_scholar.py`).
    pub fn parse(body: &str) -> Vec<SearchResult> {
        let document = html::parse(body);
        let mut results = Vec::new();
        for item in html::select_all(&document, "div[data-rp]") {
            // a [CITATION] block has no link
            let Some(link) = html::select_first_in(&item, "h3 a") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let title = html::text(&link);
            let content = html::first_text_in(&item, "div.gs_rs").unwrap_or_default();
            let (authors, journal, mut publisher, year) =
                parse_gs_a(&html::first_text_in(&item, "div.gs_a").unwrap_or_default());
            if !publisher.is_empty() && url.contains(&publisher) {
                publisher.clear();
            }
            // "[PDF]", "[HTML]", "[BOOK]"
            let doc_type = html::first_text_in(&item, "span.gs_ctg2").unwrap_or_default();
            let doc_url = html::select_first_in(&item, "div.gs_or_ggsm a")
                .and_then(|link| html::attr(&link, "href"))
                .unwrap_or_default();
            let (pdf_url, html_url) = if doc_type == "[PDF]" {
                (doc_url, String::new())
            } else {
                (String::new(), doc_url)
            };
            let fields = Paper {
                authors,
                journal,
                publisher,
                pdf_url,
                html_url,
                kind: doc_type
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_lowercase(),
                comments: html::select_all_in(&item, "div.gs_fl a")
                    .into_iter()
                    .find(|link| {
                        html::attr(link, "href")
                            .is_some_and(|href| href.starts_with("/scholar?cites="))
                    })
                    .map(|link| html::text(&link))
                    .unwrap_or_default(),
                ..Default::default()
            };
            results.push(paper(url, title, &content, year, fields));
        }
        results
    }
}

/// The green line of a Google Scholar result: the authors, the journal, the
/// publisher and the year.  Its formats:
///
/// * "{authors} - {journal}, {year} - {publisher}"
/// * "{authors} - {year} - {publisher}"
/// * "{authors} - {publisher}"
fn parse_gs_a(text: &str) -> (Vec<String>, String, String, Option<String>) {
    if text.trim().is_empty() {
        return (Vec::new(), String::new(), String::new(), None);
    }
    let parts: Vec<&str> = text.split(" - ").collect();
    let authors = parts[0]
        .split(',')
        .map(|author| author.trim().to_string())
        .filter(|author| !author.is_empty() && author != "…")
        .collect();
    let publisher = parts[parts.len() - 1].trim().to_string();
    if parts.len() != 3 {
        return (authors, String::new(), publisher, None);
    }
    let (journal, year) = match parts[1].rsplit_once(',') {
        Some((journal, year)) => (journal.trim(), year.trim()),
        None => ("", parts[1].trim()),
    };
    let journal = if journal == "…" { "" } else { journal };
    let year =
        (year.len() == 4 && year.chars().all(|c| c.is_ascii_digit())).then(|| year.to_string());
    (authors, journal.to_string(), publisher, year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_green_line_of_google_scholar_is_split_like_upstream() {
        let (authors, journal, publisher, year) =
            parse_gs_a("AK Geim, KS Novoselov - Nature materials, 2007 - nature.com");
        assert_eq!(authors, ["AK Geim", "KS Novoselov"]);
        assert_eq!(journal, "Nature materials");
        assert_eq!(publisher, "nature.com");
        assert_eq!(year.as_deref(), Some("2007"));

        let (authors, journal, publisher, year) = parse_gs_a("C Lee, X Wei - 2008 - science.org");
        assert_eq!(authors, ["C Lee", "X Wei"]);
        assert_eq!((journal.as_str(), publisher.as_str()), ("", "science.org"));
        assert_eq!(year.as_deref(), Some("2008"));

        let (authors, journal, publisher, year) = parse_gs_a("A Author - books.google.com");
        assert_eq!(authors, ["A Author"]);
        assert_eq!(
            (journal.as_str(), publisher.as_str()),
            ("", "books.google.com")
        );
        assert_eq!(year, None);

        // a journal with a comma, an elided journal
        let (_, journal, _, _) = parse_gs_a("X - Small, Large and Huge, 2020 - wiley.com");
        assert_eq!(journal, "Small, Large and Huge");
        let (_, journal, _, _) = parse_gs_a("X - …, 2020 - wiley.com");
        assert_eq!(journal, "");
        assert_eq!(parse_gs_a("").0, Vec::<String>::new());
    }
}
