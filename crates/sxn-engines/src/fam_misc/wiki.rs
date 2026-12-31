//! The generic MediaWiki engine (upstream `mediawiki.py`): the search of
//! the Action API (`action=query&list=search`) of a wiki.

use sxn_core::engine::{EngineResult, SearchContext};
use sxn_core::model::SearchResult;
use sxn_core::util::html_to_text;

use super::{array, iso_date, json, quote, string, urlencode, MiscEngine, Request};

/// The results of a page.
const PAGE_SIZE: usize = 5;

/// The language of the wiki: `en` for all, else the language of the locale.
fn language(ctx: &SearchContext) -> &str {
    match ctx.searxng_locale() {
        "all" => "en",
        locale => locale.split('-').next().unwrap_or("en"),
    }
}

/// The `base_url` of the wiki in the language of the search (without the
/// trailing `/`).
fn base_url(engine: &MiscEngine, ctx: &SearchContext) -> String {
    let base_url = engine.base_url("https://{language}.wikipedia.org/");
    base_url.replace("{language}", language(ctx))
}

pub(super) fn request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let api_path = engine.setting("api_path", "w/api.php");
    let api_path = api_path.replace("{language}", language(ctx));
    let mut args = vec![
        ("action", "query".to_string()),
        ("list", "search".to_string()),
        ("format", "json".to_string()),
        ("srsearch", ctx.query.clone()),
        (
            "sroffset",
            ((ctx.pageno.max(1) - 1) * PAGE_SIZE).to_string(),
        ),
        ("srlimit", PAGE_SIZE.to_string()),
        ("srwhat", engine.setting("search_type", "nearmatch")),
        (
            "srprop",
            engine.setting("srprop", "sectiontitle|snippet|timestamp|categorysnippet"),
        ),
        ("srsort", engine.setting("srsort", "relevance")),
    ];
    let rewrites = engine.setting("srenablerewrites", "True");
    if !matches!(rewrites.as_str(), "False" | "false" | "0") {
        args.push(("srenablerewrites", "1".to_string()));
    }
    let base_url = base_url(engine, ctx);
    Request::get(format!("{base_url}/{api_path}?{}", urlencode(&args)))
}

pub(super) fn parse(
    engine: &MiscEngine,
    ctx: &SearchContext,
    body: &str,
) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let base_url = base_url(engine, ctx);
    let mut results = Vec::new();
    for item in array(&answer, "/query/search") {
        let snippet = string(item, "/snippet");
        if snippet.starts_with("#REDIRECT") {
            continue;
        }
        let mut title = string(item, "/title");
        let mut url = format!("{base_url}/wiki/{}", quote(&title.replace(' ', "_")));
        let section = string(item, "/sectiontitle");
        if !section.is_empty() {
            // a link to the section of the page
            url = format!("{url}#{}", quote(&section.replace(' ', "_")));
            title = format!("{title} / {section}");
        }
        let mut result = SearchResult::new(url, title, html_to_text(&snippet));
        let categories = html_to_text(&string(item, "/categorysnippet"));
        if !categories.is_empty() {
            result.metadata = Some(vec![("categories".to_string(), categories)]);
        }
        result.published_date = iso_date(&string(item, "/timestamp"));
        results.push(result);
    }
    Ok(results)
}
