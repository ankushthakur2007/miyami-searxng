//! Apps, packages, movies, books and recipes: pypi, steam, the app stores,
//! chefkoch, imdb, rotten tomatoes, moviepilot, senscritique and goodreads.

use serde_json::Value;
use sxn_core::engine::{EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Package, ResultKind, SafeSearch, SearchResult, Video};

use super::{
    array, html_to_text, iso_date, join, json, nodes, page, scalar, some, text, urlencode, xtext,
    Request, SocialEngine,
};
use crate::xpath::html_element;

// pypi

const PYPI: &str = "https://pypi.org";

pub(super) fn pypi_request(ctx: &SearchContext) -> Request {
    let args = [("q", ctx.query.clone()), ("page", ctx.pageno.to_string())];
    Request::get(format!("{PYPI}/search/?{}", urlencode(&args)))
}

pub(super) fn pypi(body: &str) -> EngineResult<Vec<SearchResult>> {
    // Fastly's bot challenge (a JavaScript page)
    if body.contains("<title>Client Challenge</title>") {
        return Err(EngineError::Captcha);
    }
    let package = page(body);
    let document = package.as_document();
    let mut results = Vec::new();
    // upstream: `/html/body/main/div/div/div/form/div/ul/li/a[...]`
    for entry in nodes(html_element(document), "//a[@class=\"package-snippet\"]") {
        let name = xtext(entry, "./h3/span[@class=\"package-snippet__name\"]");
        let created = "./h3/span[@class=\"package-snippet__created\"]/time/@datetime";
        let mut result = SearchResult::new(
            format!("{PYPI}{}", xtext(entry, "./@href")),
            &name,
            xtext(entry, "./p"),
        );
        result.published_date = iso_date(&xtext(entry, created));
        result.kind = ResultKind::Package(Package {
            package_name: name,
            version: xtext(entry, "./h3/span[@class=\"package-snippet__version\"]"),
            ..Default::default()
        });
        results.push(result);
    }
    Ok(results)
}

// steam

const STEAM: &str = "https://store.steampowered.com";

pub(super) fn steam_request(ctx: &SearchContext) -> Request {
    let args = [
        ("term", ctx.query.clone()),
        ("cc", "us".to_string()),
        ("l", "en".to_string()),
    ];
    Request::get(format!("{STEAM}/api/storesearch/?{}", urlencode(&args)))
}

pub(super) fn steam(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/items") {
        let currency = some(text(item, "/price/currency")).unwrap_or_else(|| "USD".into());
        let price = super::number(item, "/price/final").unwrap_or(0.0) / 100.0;
        // in the order of the answer (serde_json sorts the keys)
        let platforms = ["windows", "mac", "linux"].into_iter().filter(|platform| {
            let supported = item.pointer(&format!("/platforms/{platform}"));
            supported.and_then(Value::as_bool) == Some(true)
        });
        let platforms: Vec<_> = platforms.collect();
        let content = format!(
            "Price: {price:.2} {currency} | Platforms: {}",
            platforms.join(", ")
        );
        let mut result = SearchResult::new(
            format!("{STEAM}/app/{}", scalar(item, "/id")),
            text(item, "/name"),
            content,
        );
        result.thumbnail = some(text(item, "/tiny_image"));
        results.push(result);
    }
    Ok(results)
}

// apple app store

pub(super) fn apple_app_store_request(ctx: &SearchContext) -> Request {
    let explicit = match ctx.safesearch {
        SafeSearch::Off => "Yes",
        _ => "No",
    };
    let args = [
        ("term", ctx.query.clone()),
        ("media", "software".to_string()),
        ("explicit", explicit.to_string()),
    ];
    Request::get(format!(
        "https://itunes.apple.com/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn apple_app_store(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for app in array(&data, "/results") {
        let mut result = SearchResult::new(
            text(app, "/trackViewUrl"),
            text(app, "/trackName"),
            text(app, "/description"),
        );
        result.thumbnail = some(text(app, "/artworkUrl100"));
        result.published_date = iso_date(&text(app, "/currentVersionReleaseDate"));
        if let Some(seller) = some(text(app, "/sellerName")) {
            result.metadata = Some(vec![("author".into(), seller)]);
        }
        results.push(result);
    }
    Ok(results)
}

// google play

const PLAY: &str = "https://play.google.com";

pub(super) fn google_play_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let query = urlencode(&[("q", ctx.query.clone())]);
    let categ = engine.option("play_categ", "apps");
    Request::get(format!("{PLAY}/store/search?{query}&c={categ}")).header("Cookie", "CONSENT=YES+")
}

pub(super) fn google_play(engine: &SocialEngine, body: &str) -> EngineResponse {
    let package = page(body);
    let document = package.as_document();
    let root = html_element(document);
    let base = format!("{PLAY}/store/search");
    let mut response = EngineResponse::default();
    if engine.option("play_categ", "apps") == "movies" {
        for section in nodes(root, "//c-wiz/section/header/..") {
            let section_name = xtext(section, "./header");
            for item in nodes(section, ".//a") {
                let divs = nodes(item, "./div");
                let (Some(cover), Some(info)) = (divs.first(), divs.get(1)) else {
                    continue;
                };
                let url = format!("{PLAY}{}", xtext(item, "./@href"));
                let title = xtext(*info, "./div[@title]");
                let mut result = SearchResult::new(url, title, &section_name);
                result.thumbnail = some(xtext(*cover, "(.//img)[1]/@src"));
                let info = xtext(*info, "./div[@class]");
                result.metadata = some(info).map(|info| vec![("info".into(), info)]);
                result.kind = ResultKind::Video(Video::default());
                response.results.push(result);
            }
        }
        return response;
    }
    // "no results"
    if !nodes(root, "//div[@class=\"v6DsQb\"]").is_empty() {
        return response;
    }
    let app = |url: &str, title: String, content: String, image: String| {
        let url = join(&base, url)?;
        let mut result = SearchResult::new(url, title, content);
        result.img_src = some(image);
        Some(result).filter(|result| !result.title.is_empty())
    };
    if let Some(spot) = nodes(root, "//div[@class=\"ipRz4\"]").first() {
        let spot = *spot;
        response.results.extend(app(
            &xtext(spot, "./a[@class=\"Qfxief\"]/@href"),
            xtext(spot, ".//div[@class=\"vWM94c\"]"),
            xtext(spot, ".//div[@class=\"LbQbAe\"]"),
            xtext(spot, ".//img[@class=\"T75of bzqKMd\"]/@src"),
        ));
    }
    let more = "//c-wiz[@jsrenderer=\"RBsfwb\"]//div[@role=\"listitem\"]";
    for item in nodes(root, more) {
        let image = ".//img[@class=\"T75of stzEZd\" or @class=\"T75of etjhNc Q8CSx \"]/@src";
        response.results.extend(app(
            &xtext(item, "(.//a/@href)[1]"),
            xtext(item, ".//span[@class=\"DdYX5\"]"),
            xtext(item, ".//span[@class=\"wMUdtb\"]"),
            xtext(item, image),
        ));
    }
    let suggestions = "//c-wiz[@jsrenderer=\"qyd4Kb\"]//div[@class=\"ULeU3b neq64b\"]";
    for suggestion in nodes(root, suggestions) {
        let suggestion = xtext(suggestion, ".//div[@class=\"Epkrse \"]");
        response.suggestions.extend(some(suggestion));
    }
    response
}

// f-droid

pub(super) fn fdroid_request(ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
        ("lang", String::new()),
    ];
    Request::get(format!("https://search.f-droid.org/?{}", urlencode(&args)))
}

pub(super) fn fdroid(body: &str) -> Vec<SearchResult> {
    let package = page(body);
    let document = package.as_document();
    let mut results = Vec::new();
    for app in nodes(html_element(document), "//a[@class=\"package-header\"]") {
        let summary = xtext(app, "./div/div/span[@class=\"package-summary\"]");
        let license = xtext(app, "./div/div/span[@class=\"package-license\"]");
        let mut result = SearchResult::new(
            xtext(app, "./@href"),
            xtext(app, "./div/h4[@class=\"package-name\"]/text()"),
            format!("{} - {}", summary.trim(), license.trim()),
        );
        result.thumbnail = some(xtext(app, "(./img[@class=\"package-icon\"]/@src)[1]"));
        results.push(result);
    }
    results
}

// apk mirror

const APKMIRROR: &str = "https://www.apkmirror.com";

pub(super) fn apkmirror_request(ctx: &SearchContext) -> Request {
    let query = urlencode(&[("s", ctx.query.clone())]);
    Request::get(format!(
        "{APKMIRROR}/?post_type=app_release&searchtype=apk&page={}&{query}",
        ctx.pageno
    ))
}

pub(super) fn apkmirror(body: &str) -> Vec<SearchResult> {
    let package = page(body);
    let document = package.as_document();
    let rows = "//div[@id='content']//div[@class='listWidget']/div/div[@class='appRow']";
    let mut results = Vec::new();
    for row in nodes(html_element(document), rows) {
        let link = "(.//h5/a)[1]";
        let href = xtext(row, &format!("{link}/@href"));
        if href.is_empty() {
            continue;
        }
        let mut result =
            SearchResult::new(format!("{APKMIRROR}{href}#downloads"), xtext(row, link), "");
        let image = xtext(row, "(.//img/@src)[1]");
        result.thumbnail = some(image).map(|image| format!("{APKMIRROR}{image}"));
        results.push(result);
    }
    results
}

// chefkoch

pub(super) fn chefkoch_request(ctx: &SearchContext) -> Request {
    let args = [
        ("query", ctx.query.clone()),
        ("limit", "20".to_string()),
        ("offset", ((ctx.pageno - 1) * 20).to_string()),
    ];
    Request::get(format!(
        "https://api.chefkoch.de/v2/search-gateway/recipes?{}",
        urlencode(&args)
    ))
}

pub(super) fn chefkoch(engine: &SocialEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    let skip_premium = engine.flag("skip_premium", true);
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/results") {
        let Some(recipe) = item.get("recipe") else {
            continue;
        };
        let flag = |key: &str| recipe.get(key).and_then(Value::as_bool) == Some(true);
        if skip_premium && (flag("isPremium") || flag("isPlus")) {
            continue;
        }
        let mut content = vec![
            format!(
                "Schwierigkeitsstufe (1-3): {}",
                scalar(recipe, "/difficulty")
            ),
            format!(
                "Zubereitungszeit: {}min",
                scalar(recipe, "/preparationTime")
            ),
            format!("Anzahl der Zutaten: {}", scalar(recipe, "/ingredientCount")),
        ];
        if let Some(subtitle) = some(text(recipe, "/subtitle")) {
            content.insert(0, subtitle);
        }
        let mut result = SearchResult::new(
            text(recipe, "/siteUrl"),
            text(recipe, "/title"),
            content.join(" | "),
        );
        let image = text(recipe, "/previewImageUrlTemplate");
        result.thumbnail = some(image.replace("<format>", "crop-240x300"));
        result.published_date = iso_date(&text(recipe, "/submissionDate"));
        results.push(result);
    }
    Ok(results)
}

// imdb

pub(super) fn imdb_request(ctx: &SearchContext) -> Option<Request> {
    let query = ctx.query.replace(' ', "_").to_lowercase();
    let letter = query.chars().next()?;
    Some(Request::get(format!(
        "https://v2.sg.media-imdb.com/suggestion/{}/{}.json",
        super::quote(&letter.to_string()),
        super::quote(&query)
    )))
}

pub(super) fn imdb(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for entry in array(&data, "/d") {
        let id = text(entry, "/id");
        let category = match id.get(..2) {
            Some("nm") => "name",
            Some("tt") => "title",
            Some("kw") => "keyword",
            Some("co") => "company",
            Some("ep") => "episode",
            // upstream logs the unknown category
            _ => continue,
        };
        let mut title = text(entry, "/l");
        if let Some(kind) = some(text(entry, "/q")) {
            title.push_str(&format!(" ({kind})"));
        }
        let mut content = String::new();
        if let Some(rank) = some(scalar(entry, "/rank")) {
            content.push_str(&format!("({rank}) "));
        }
        if let Some(year) = some(scalar(entry, "/y")) {
            content.push_str(&format!("{year} - "));
        }
        content.push_str(&text(entry, "/s"));
        let mut result =
            SearchResult::new(format!("https://imdb.com/{category}/{id}"), title, content);
        // a small poster instead of the original (megabytes)
        result.thumbnail = some(text(entry, "/i/imageUrl")).and_then(|image| {
            let (name, extension) = image.rsplit_once('.')?;
            let magic = match name.ends_with("_V1_") {
                true => "QL75_UX280_CR0,0,280,414_",
                false => "_V1_QL75_UX280_CR0,0,280,414_",
            };
            Some(format!("{name}{magic}.{extension}"))
        });
        results.push(result);
    }
    Ok(results)
}

// rotten tomatoes

pub(super) fn rottentomatoes_request(ctx: &SearchContext) -> Request {
    let query = urlencode(&[("search", ctx.query.clone())]);
    Request::get(format!("https://www.rottentomatoes.com/search?{query}"))
}

pub(super) fn rottentomatoes(body: &str) -> Vec<SearchResult> {
    let package = page(body);
    let document = package.as_document();
    let mut results = Vec::new();
    for row in nodes(html_element(document), "//search-page-media-row") {
        // upstream reads `@releaseyear` and `@tomatometerscore`: the
        // attributes are `release-year` and `tomatometer-score` now
        let attribute = |names: &[&str]| {
            let mut values = names
                .iter()
                .map(|name| xtext(row, &format!("string(./@{name})")));
            values.find(|value| !value.is_empty())
        };
        let content = [
            ("From ", attribute(&["release-year", "releaseyear"])),
            (
                "Score: ",
                attribute(&["tomatometer-score", "tomatometerscore"]),
            ),
            ("Starring ", attribute(&["cast"])),
        ];
        let content = content
            .into_iter()
            .filter_map(|(label, value)| Some(format!("{label}{}", value?)));
        let mut result = SearchResult::new(
            xtext(row, "./a[1]/@href"),
            xtext(row, "(./a/img/@alt)[1]"),
            content.collect::<Vec<_>>().join(", "),
        );
        result.thumbnail = some(xtext(row, "(./a/img/@src)[1]"));
        results.push(result);
    }
    results
}

// moviepilot

const MOVIEPILOT: &str = "https://www.moviepilot.de";

/// The discovery filters of a query (`genre-actionfilm`, `jahr-2020`).
fn moviepilot_filters(query: &str) -> Vec<&str> {
    const FILTERS: &[&str] = &[
        "fsk",
        "genre",
        "jahr",
        "jahrzehnt",
        "land",
        "online",
        "stimmung",
        "person",
    ];
    let filters = query.split(' ').filter(|part| {
        let category = part.split_once('-').map(|(category, _)| category);
        category.is_some_and(|category| FILTERS.contains(&category))
    });
    filters.collect()
}

pub(super) fn moviepilot_request(ctx: &SearchContext) -> Request {
    let filters = moviepilot_filters(&ctx.query);
    if filters.is_empty() {
        let args = [
            ("q", ctx.query.clone()),
            ("page", ctx.pageno.to_string()),
            ("type", "suggest".to_string()),
        ];
        return Request::get(format!("{MOVIEPILOT}/api/search?{}", urlencode(&args)));
    }
    let args = [
        ("page", ctx.pageno.to_string()),
        ("order", "beste".to_string()),
    ];
    let mut url = format!("{MOVIEPILOT}/api/discovery?{}", urlencode(&args));
    for filter in filters {
        url.push_str(&format!("&filters[]={filter}"));
    }
    Request::get(url)
}

pub(super) fn moviepilot(ctx: &SearchContext, body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let discovery = !moviepilot_filters(&ctx.query).is_empty();
    let items = match discovery {
        true => array(&data, "/results"),
        false => data.as_array().map_or(&[][..], Vec::as_slice),
    };
    let mut results = Vec::new();
    for item in items {
        let title = text(item, "/title");
        let result = if discovery {
            let content = [text(item, "/abstract"), text(item, "/summary")];
            let content: Vec<_> = content.into_iter().filter(|c| !c.is_empty()).collect();
            let mut result = SearchResult::new(
                format!("{MOVIEPILOT}{}", text(item, "/path")),
                title,
                html_to_text(&content.join(" | ")),
            );
            let meta = html_to_text(&text(item, "/meta_short"));
            result.metadata = some(meta).map(|meta| vec![("info".into(), meta)]);
            result.thumbnail = some(scalar(item, "/image")).map(|image| {
                format!(
                    "https://assets.cdn.moviepilot.de/files/{image}/fill/155/223/{}",
                    text(item, "/image_filename")
                )
            });
            result
        } else {
            let content = [
                text(item, "/class"),
                text(item, "/info"),
                text(item, "/more"),
            ];
            let mut result = SearchResult::new(text(item, "/url"), title, content.join(", "));
            result.thumbnail = some(text(item, "/image"));
            result
        };
        results.push(result);
    }
    Ok(results)
}

// senscritique

const SENSCRITIQUE_QUERY: &str = "query SearchProductExplorer($query: String, $offset: Int, \
$limit: Int, $sortBy: SearchProductExplorerSort) { searchProductExplorer(query: $query \
filters: [] sortBy: $sortBy offset: $offset limit: $limit) { items { category dateRelease \
duration id originalTitle rating title url yearOfProduction medias { picture } countries { name } \
genresInfos { label } directors { name } stats { ratingCount } } } }";

pub(super) fn senscritique_request(ctx: &SearchContext) -> Request {
    let body = serde_json::json!({
        "operationName": "SearchProductExplorer",
        "variables": {
            "offset": (ctx.pageno - 1) * 16,
            "limit": 16,
            "query": ctx.query,
            "sortBy": "RELEVANCE",
        },
        "query": SENSCRITIQUE_QUERY,
    });
    Request {
        url: "https://apollo.senscritique.com/".into(),
        headers: vec![("Content-Type", "application/json".into())],
        body: Some(body.to_string()),
    }
}

pub(super) fn senscritique(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/data/searchProductExplorer/items") {
        let title = text(item, "/title");
        if title.is_empty() {
            continue;
        }
        let names = |pointer: &str, key: &str| {
            let names = array(item, pointer).iter().map(|entry| text(entry, key));
            names.collect::<Vec<_>>().join(", ")
        };
        let mut content = Vec::new();
        content.extend(some(text(item, "/category")));
        let original = text(item, "/originalTitle");
        if !original.is_empty() && original != title {
            content.push(format!("Original title: {original}"));
        }
        if let Some(directors) = some(names("/directors", "/name")) {
            content.push(format!("Director(s): {directors}"));
        }
        if let Some(countries) = some(names("/countries", "/name")) {
            content.push(format!("Country: {countries}"));
        }
        if let Some(genres) = some(names("/genresInfos", "/label")) {
            content.push(format!("Genre(s): {genres}"));
        }
        let minutes = super::number(item, "/duration").unwrap_or(0.0) as i64 / 60;
        if minutes > 0 {
            content.push(format!("Duration: {minutes} min"));
        }
        let rating = scalar(item, "/rating");
        let votes = super::number(item, "/stats/ratingCount").unwrap_or(0.0);
        if !rating.is_empty() && rating != "0" && votes > 0.0 {
            content.push(format!("Rating: {rating}/10 ({votes} votes)"));
        }
        let year = scalar(item, "/yearOfProduction");
        let title = match year.is_empty() || year == "0" {
            true => title,
            false => format!("{title} ({year})"),
        };
        let mut result = SearchResult::new(
            format!("https://www.senscritique.com{}", text(item, "/url")),
            title,
            content.join(" | "),
        );
        result.thumbnail = some(text(item, "/medias/picture"));
        results.push(result);
    }
    Ok(results)
}

// goodreads

const GOODREADS: &str = "https://www.goodreads.com";

pub(super) fn goodreads_request(ctx: &SearchContext) -> Request {
    let args = [("q", ctx.query.clone()), ("page", ctx.pageno.to_string())];
    Request::get(format!("{GOODREADS}/search?{}", urlencode(&args)))
}

pub(super) fn goodreads(body: &str) -> Vec<SearchResult> {
    let package = page(body);
    let document = package.as_document();
    let mut results = Vec::new();
    for row in nodes(html_element(document), "//table//tr") {
        let href = xtext(row, ".//a[contains(@class, 'bookTitle')]/@href");
        // a row that is no book (upstream makes a result of the site)
        if href.is_empty() {
            continue;
        }
        let mut result = SearchResult::new(
            format!("{GOODREADS}{href}"),
            xtext(row, ".//a[contains(@class, 'bookTitle')]"),
            xtext(row, ".//span[contains(@class, 'uitext')]"),
        );
        result.thumbnail = some(xtext(row, ".//img[contains(@class, 'bookCover')]/@src"));
        // upstream glues the names of several authors together
        let authors = nodes(row, ".//a[contains(@class, 'authorName')]");
        let authors: Vec<String> = authors.into_iter().map(|a| xtext(a, ".")).collect();
        let authors = authors.join(", ");
        result.metadata = some(authors).map(|authors| vec![("author".into(), authors)]);
        results.push(result);
    }
    results
}
