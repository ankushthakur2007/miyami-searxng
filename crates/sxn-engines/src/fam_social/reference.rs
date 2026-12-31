//! Maps, wikis, dictionaries and science: photon, pdbe, the arch linux wiki,
//! jisho and duden.

use serde_json::Value;
use sxn_core::engine::{EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Address, Infobox, InfoboxLink, Osm, Place, ResultKind, SearchResult};

use super::{
    array, join, json, nodes, page, scalar, some, text, urlencode, xtext, Request, SocialEngine,
};
use crate::xpath::html_element;

// photon

pub(super) fn photon_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let base_url = engine.base_url("https://photon.komoot.io");
    let query = urlencode(&[("q", ctx.query.clone())]);
    let mut url = format!("{base_url}/api/?{query}&limit=10");
    let locale = ctx.searxng_locale();
    let language = locale.split(['-', '_']).next().unwrap_or_default();
    if locale != "all" && ["de", "en", "fr", "it"].contains(&language) {
        url.push_str(&format!("&lang={language}"));
    }
    Request::get(url).header("User-Agent", ctx.http.searxng_useragent())
}

pub(super) fn photon(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for feature in array(&data, "/features") {
        let Some(properties) = feature.get("properties") else {
            continue;
        };
        let kind = match text(properties, "/osm_type").as_str() {
            "N" => "node",
            "W" => "way",
            "R" => "relation",
            _ => continue,
        };
        let id = properties
            .get("osm_id")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let geojson = feature.get("geometry").cloned();
        let coordinate = |index: usize| {
            let coordinate = feature.pointer(&format!("/geometry/coordinates/{index}"));
            coordinate.map(Value::to_string).unwrap_or_default()
        };
        let (longitude, latitude) = (coordinate(0), coordinate(1));
        let extent = array(properties, "/extent");
        let boundingbox = match extent.len() {
            4 => [3, 1, 0, 2].map(|index| extent[index].to_string()).to_vec(),
            _ => vec![
                latitude.clone(),
                latitude.clone(),
                longitude.clone(),
                longitude.clone(),
            ],
        };
        let name = text(properties, "/name");
        let shop = ["amenity", "shop", "tourism", "leisure"];
        let address = (shop.contains(&text(properties, "/osm_key").as_str()) && !name.is_empty())
            .then(|| Address {
                name: name.clone(),
                house_number: scalar(properties, "/housenumber"),
                road: text(properties, "/street"),
                locality: ["/city", "/town", "/village"]
                    .into_iter()
                    .map(|key| text(properties, key))
                    .find(|locality| !locality.is_empty())
                    .unwrap_or_default(),
                postcode: scalar(properties, "/postcode"),
                country: text(properties, "/country"),
                country_code: String::new(),
            });
        let url = format!("https://openstreetmap.org/{kind}/{id}");
        let mut result = SearchResult::new(url, name, "");
        result.kind = ResultKind::Map(Place {
            latitude,
            longitude,
            boundingbox,
            geojson,
            address,
            osm: Some(Osm {
                kind: kind.into(),
                id,
            }),
        });
        results.push(result);
    }
    Ok(results)
}

// pdbe

const PDBE_ENTRY: &str = "https://www.ebi.ac.uk/pdbe/entry/pdb";

pub(super) fn pdbe_request(ctx: &SearchContext) -> Request {
    let form = urlencode(&[("q", ctx.query.clone()), ("wt", "json".to_string())]);
    Request {
        url: "https://www.ebi.ac.uk/pdbe/search/pdb/select?".into(),
        headers: vec![("Content-Type", "application/x-www-form-urlencoded".into())],
        body: Some(form),
    }
}

pub(super) fn pdbe(engine: &SocialEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    const UNPUBLISHED: &[&str] = &[
        "HPUB", "HOLD", "PROC", "WAIT", "AUTH", "AUCO", "REPL", "POLC", "REFI", "TRSF", "WDRN",
    ];
    let hide_obsolete = engine.flag("hide_obsolete", false);
    let data = json(body)?;
    let mut results = Vec::new();
    for entry in array(&data, "/response/docs") {
        let status = text(entry, "/status");
        let pdb_id = text(entry, "/pdb_id");
        if UNPUBLISHED.contains(&status.as_str()) {
            continue;
        }
        let url = format!("{PDBE_ENTRY}/{pdb_id}");
        let result = if status == "OBS" {
            // upstream's `hide_obsolete` hides every entry: only the obsolete ones
            let superseded = text(entry, "/superseded_by");
            if hide_obsolete || superseded.is_empty() {
                continue;
            }
            let content = format!(
                "This entry has been superseded by: {PDBE_ENTRY}/{superseded} ({superseded})"
            );
            let title = format!("{} (OBSOLETE)", text(entry, "/title"));
            SearchResult::new(url, title, content)
        } else {
            // upstream `{title} - {authors} {journal} ({volume}) {page} ({year})`,
            // empty when one field is missing (a `KeyError`): the fields there are
            let field = |key: &str| scalar(entry, &format!("/{key}"));
            let year = some(field("citation_year")).unwrap_or_else(|| field("release_year"));
            let parens = |text: String| some(text).map(|text| format!("({text})"));
            let source = [
                some(text(entry, "/entry_author_list/0")),
                some(field("journal")),
                parens(field("journal_volume")),
                some(field("journal_page")),
                parens(year),
            ];
            let source: Vec<String> = source.into_iter().flatten().collect();
            let content = [field("citation_title"), source.join(" ")];
            let content: Vec<String> = content.into_iter().filter(|c| !c.is_empty()).collect();
            let content = content.join(" - ");
            let mut result = SearchResult::new(url, text(entry, "/title"), content);
            result.thumbnail = Some(format!(
                "https://www.ebi.ac.uk/pdbe/static/entry/{pdb_id}_deposited_chain_front_image-200x200.png"
            ));
            result
        };
        results.push(result);
    }
    Ok(results)
}

// arch linux wiki

const ARCH_WIKI: &str = "wiki.archlinux.org";

/// The wiki of a locale (`wiki.archlinux.de`) and the title of its search page.
fn arch_wiki(engine: &SocialEngine, ctx: &SearchContext) -> (String, String) {
    let traits = &engine.base.traits;
    let language = ctx.searxng_locale().split('-').next().unwrap_or_default();
    let netloc = traits.custom_map("wiki_netloc").remove(language);
    let title = traits.custom_map("title").remove(language);
    (
        netloc.unwrap_or_else(|| ARCH_WIKI.into()),
        title.unwrap_or_else(|| "Special:Search".into()),
    )
}

pub(super) fn archlinux_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let (netloc, title) = arch_wiki(engine, ctx);
    let mut query = ctx.query.clone();
    let mut base_url = format!("https://{netloc}/index.php?");
    let main_wiki = netloc == ARCH_WIKI;
    if main_wiki {
        // the main wiki has the translated pages: `pacman (Deutsch)`
        let language = ctx.searxng_locale().split('-').next().unwrap_or_default();
        let traits = &engine.base.traits;
        let language = traits.get_language(language, Some("English"));
        query.push_str(&format!(
            " ({})",
            language.unwrap_or_else(|| "English".into())
        ));
    } else if netloc == "wiki.archlinuxcn.org" {
        base_url = format!("https://{netloc}/wzh/index.php?");
    }
    let args = [
        ("search", query),
        ("title", title),
        ("limit", "20".to_string()),
        ("offset", ((ctx.pageno - 1) * 20).to_string()),
        ("profile", "default".to_string()),
    ];
    let request = Request::get(format!("{base_url}{}", urlencode(&args)));
    match main_wiki {
        true => request.header("User-Agent", ctx.http.searxng_useragent()),
        false => request,
    }
}

pub(super) fn archlinux(
    engine: &SocialEngine,
    ctx: &SearchContext,
    body: &str,
) -> EngineResult<Vec<SearchResult>> {
    // Anubis' proof of work page ("Making sure you're not a bot!")
    if body.contains("/.within.website/") {
        return Err(EngineError::Captcha);
    }
    let base_url = format!("https://{}/index.php?", arch_wiki(engine, ctx).0);
    let package = page(body);
    let document = package.as_document();
    let mut results = Vec::new();
    for item in nodes(
        html_element(document),
        "//ul[@class=\"mw-search-results\"]/li",
    ) {
        let link = "(.//div[@class=\"mw-search-result-heading\"]/a)[1]";
        let Some(url) = join(&base_url, &xtext(item, &format!("{link}/@href"))) else {
            continue;
        };
        results.push(SearchResult::new(
            url,
            xtext(item, link),
            xtext(item, ".//div[@class=\"searchresult\"]"),
        ));
    }
    Ok(results)
}

// jisho

const JISHO: &str = "https://jisho.org";

pub(super) fn jisho_request(ctx: &SearchContext) -> Request {
    let query = urlencode(&[("keyword", ctx.query.clone())]);
    Request::get(format!("{JISHO}/api/v1/search/words?{query}"))
}

/// The definitions of a word: (parts of speech, definition, extra).
fn jisho_definitions(word: &Value) -> Vec<(String, String, String)> {
    let joined = |sense: &Value, key: &str, separator: &str| {
        let values = array(sense, key).iter().filter_map(Value::as_str);
        values.collect::<Vec<_>>().join(separator)
    };
    let mut definitions = Vec::new();
    for sense in array(word, "/senses") {
        let tags = array(sense, "/tags");
        let info = array(sense, "/info");
        let mut extra = String::new();
        if !tags.is_empty() {
            match info.first().and_then(Value::as_str) {
                Some(info) => {
                    let tag = tags[0].as_str().unwrap_or_default();
                    extra.push_str(&format!("{tag}, {info}. "));
                }
                None => extra.push_str(&format!("{}. ", joined(sense, "/tags", ", "))),
            }
        } else if !info.is_empty() {
            extra.push_str(&format!("{}. ", capitalize(&joined(sense, "/info", ", "))));
        }
        let restrictions = joined(sense, "/restrictions", ", ");
        if !restrictions.is_empty() {
            extra.push_str(&format!("Only applies to: {restrictions}. "));
        }
        // the last space goes
        extra.pop();
        definitions.push((
            joined(sense, "/parts_of_speech", ", "),
            joined(sense, "/english_definitions", "; "),
            extra,
        ));
    }
    definitions
}

/// Python's `str.capitalize`.
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first
            .to_uppercase()
            .chain(chars.flat_map(char::to_lowercase))
            .collect(),
        None => String::new(),
    }
}

pub(super) fn jisho(body: &str) -> EngineResult<EngineResponse> {
    let data = json(body)?;
    let mut response = EngineResponse::default();
    for word in array(&data, "/data") {
        let mut forms = Vec::new();
        for japanese in array(word, "/japanese") {
            let reading = text(japanese, "/reading");
            match some(text(japanese, "/word")) {
                None => forms.push(reading),
                Some(word) if reading.is_empty() => forms.push(word),
                Some(word) => forms.push(format!("{word} ({reading})")),
            }
        }
        let url = format!("{JISHO}/word/{}", super::quote(&text(word, "/slug")));
        let definitions = jisho_definitions(word);
        let content: Vec<String> = definitions
            .iter()
            .map(|(_, english, _)| format!("{english}."))
            .collect();
        let content = content.join(" ");
        let content = match content.chars().count() > 300 {
            true => format!("{}...", content.chars().take(300).collect::<String>()),
            false => content,
        };
        response
            .results
            .push(SearchResult::new(&url, forms.join(", "), content));
        if response.infoboxes.is_empty() {
            response
                .infoboxes
                .push(jisho_infobox(&forms, url, &definitions));
        }
    }
    Ok(response)
}

/// The infobox of the first word: its other forms and all its definitions.
fn jisho_infobox(
    forms: &[String],
    url: String,
    definitions: &[(String, String, String)],
) -> Infobox {
    let properties: Vec<Value> = definitions
        .iter()
        .map(|(speech, english, extra)| {
            let value = match extra.is_empty() {
                true => english.clone(),
                false => format!("{english} ({extra})"),
            };
            serde_json::json!({ "name": speech, "value": value })
        })
        .collect();
    let description = match forms.len() > 1 {
        true => format!("Other forms: {}", forms[1..].join(", ")),
        false => String::new(),
    };
    Infobox {
        id: url.clone(),
        engine: String::new(),
        content: serde_json::json!({
            "label": forms.first().cloned().unwrap_or_default(),
            "description": description,
            "url": url,
            "properties": properties,
            "attribution": "JMdict and JMnedict by EDRDG, CC BY-SA 3.0",
        }),
        urls: vec![InfoboxLink {
            url,
            title: Some("Jisho.org".into()),
            description: None,
            engine: None,
        }],
    }
}

// duden

const DUDEN: &str = "https://www.duden.de/";

pub(super) fn duden_request(ctx: &SearchContext) -> Request {
    let query = super::quote(&ctx.query);
    let url = match ctx.pageno {
        1 => format!("{DUDEN}suchen/dudenonline/{query}"),
        page => format!(
            "{DUDEN}suchen/dudenonline/{query}?search_api_fulltext=&page={}",
            page - 1
        ),
    };
    Request::get(url)
}

pub(super) fn duden(body: &str) -> Vec<SearchResult> {
    // HTTP 404: no word
    if body.is_empty() {
        return Vec::new();
    }
    let package = page(body);
    let document = package.as_document();
    let sections = "//section[not(contains(@class, \"essay\"))]";
    let mut results = Vec::new();
    for section in nodes(html_element(document), sections) {
        let Some(url) = join(DUDEN, &xtext(section, "(.//h2/a)[1]/@href")) else {
            continue;
        };
        // the soft hyphens of the syllables (`Haus hal\u{ad}ten`) go
        let title = xtext(section, "string(.//h2/a)").replace('\u{ad}', "");
        results.push(SearchResult::new(url, title.trim(), xtext(section, ".//p")));
    }
    results
}
