//! The news: reuters, tagesschau, il post, ansa, bpb and destatis.

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use sxn_core::engine::{EngineResult, SearchContext};
use sxn_core::model::{ResultKind, SearchResult, TimeRange, Video};

use super::{
    array, iso_date, join, json, nodes, page, some, text, timestamp, urlencode, xtext, Request,
    SocialEngine,
};

/// The days of a time range (`month`: `month_days`).
fn days(time_range: TimeRange, month_days: i64) -> i64 {
    match time_range {
        TimeRange::Day => 1,
        TimeRange::Week => 7,
        TimeRange::Month => month_days,
        TimeRange::Year => 365,
    }
}

// reuters

pub(super) fn reuters_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let string = |text: &str| serde_json::to_string(text).unwrap_or_default();
    // upstream: `json.dumps` of the arguments, in this order
    let mut args = format!(
        r#"{{"keyword": {}, "offset": {}, "orderby": {}, "size": 20, "website": "reuters""#,
        string(&ctx.query),
        (ctx.pageno - 1) * 20,
        string(&engine.option("sort_order", "relevance")),
    );
    if let Some(time_range) = ctx.time_range {
        let start =
            jiff::Zoned::now() - jiff::SignedDuration::from_hours(days(time_range, 30) * 24);
        let start = start.datetime().strftime("%Y-%m-%dT%H:%M:%S%.6f");
        args.push_str(&format!(r#", "start_date": "{start}""#));
    }
    args.push('}');
    let query: String = url::form_urlencoded::byte_serialize(args.as_bytes()).collect();
    Request::get(format!(
        "https://www.reuters.com/pf/api/v3/content/fetch/articles-by-search-v2?query={query}"
    ))
}

pub(super) fn reuters(body: &str) -> EngineResult<Vec<SearchResult>> {
    // HTTP 401/403: DataDome's captcha (`captcha-delivery.com`)
    if body.is_empty() || body.contains("captcha-delivery.com") {
        return Err(sxn_core::engine::EngineError::Captcha);
    }
    let data = json(body)?;
    let mut results = Vec::new();
    for article in array(&data, "/result/articles") {
        let mut result = SearchResult::new(
            format!("https://www.reuters.com{}", text(article, "/canonical_url")),
            text(article, "/web"),
            text(article, "/description"),
        );
        // the resizer makes a few KB of an image of several MB
        result.thumbnail =
            some(text(article, "/thumbnail/resizer_url")).map(|url| format!("{url}&height=80"));
        if let Some(kicker) = some(text(article, "/kicker/name")) {
            result.metadata = Some(vec![("kicker".into(), kicker)]);
        }
        result.published_date = iso_date(&text(article, "/display_time"));
        results.push(result);
    }
    Ok(results)
}

// tagesschau

pub(super) fn tagesschau_request(ctx: &SearchContext) -> Request {
    let args = [
        ("searchText", ctx.query.clone()),
        ("pageSize", "10".to_string()),
        ("resultPage", (ctx.pageno - 1).to_string()),
    ];
    Request::get(format!(
        "https://www.tagesschau.de/api2u/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn tagesschau(engine: &SocialEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    static APP: Lazy<Regex> = Lazy::new(|| Regex::new(r"APP\d+ (FC-)?").unwrap());
    let use_source_url = engine.flag("use_source_url", true);
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/searchResults") {
        let thumbnail = some(text(item, "/teaserImage/imageVariants/16x9-256"));
        let date = iso_date(&text(item, "/date"));
        let content = text(item, "/firstSentence");
        let mut result = match text(item, "/type").as_str() {
            "story" | "webview" => {
                let url = match use_source_url {
                    true => text(item, "/shareURL"),
                    false => text(item, "/detailsweb"),
                };
                SearchResult::new(url, text(item, "/title"), content)
            }
            "video" => {
                let streams = ["h264s", "h264m", "h264l", "h264xl"];
                let mut streams = streams.iter().map(|s| text(item, &format!("/streams/{s}")));
                let video = streams.find(|url| !url.is_empty());
                let mut title = text(item, "/title");
                if title.contains("_vapp.mxf") {
                    title = APP.replace(&title.replace("_vapp.mxf", ""), "").to_string();
                }
                let url = video.clone().unwrap_or_else(|| {
                    format!(
                        "https://www.tagesschau.de/multimedia/video/{}.html",
                        text(item, "/sophoraId")
                    )
                });
                let mut result = SearchResult::new(url, title, content);
                result.iframe_src = video;
                result.kind = ResultKind::Video(Video::default());
                result
            }
            // upstream logs the unknown type
            _ => continue,
        };
        result.thumbnail = thumbnail;
        result.published_date = date;
        results.push(result);
    }
    Ok(results)
}

// il post

pub(super) fn il_post_request(ctx: &SearchContext) -> Option<Request> {
    let mut filters = "ctype:articoli".to_string();
    match ctx.time_range {
        Some(TimeRange::Month) => filters.push_str(";pub_date:ultimi_30_giorni"),
        Some(TimeRange::Year) => filters.push_str(";pub_date:ultimo_anno"),
        // the site has no filter for a day or a week
        Some(_) => return None,
        None => {}
    }
    let args = [
        ("qs", ctx.query.clone()),
        ("pg", ctx.pageno.to_string()),
        ("sort", "date_d".to_string()),
        ("filters", filters),
    ];
    Some(Request::get(format!(
        "https://api.ilpost.org/search/api/site_search/?{}",
        urlencode(&args)
    )))
}

pub(super) fn il_post(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for doc in array(&data, "/docs") {
        let mut result = SearchResult::new(
            text(doc, "/link"),
            text(doc, "/title"),
            text(doc, "/summary"),
        );
        result.thumbnail = some(text(doc, "/image"));
        results.push(result);
    }
    Ok(results)
}

// ansa

const ANSA: &str = "https://www.ansa.it";

pub(super) fn ansa_request(ctx: &SearchContext) -> Request {
    let mut args = vec![
        ("any", ctx.query.clone()),
        ("start", ((ctx.pageno - 1) * 12).to_string()),
        ("sort", "data:desc".to_string()),
    ];
    if let Some(time_range) = ctx.time_range {
        args.push(("periodo", days(time_range, 31).to_string()));
    }
    Request::get(format!(
        "{ANSA}/ricerca/ansait/search.shtml?{}",
        urlencode(&args)
    ))
}

pub(super) fn ansa(body: &str) -> Vec<SearchResult> {
    let package = page(body);
    let document = package.as_document();
    let root = crate::xpath::html_element(document);
    // upstream's `//div[@class='article']` and today's teasers
    let articles =
        "//div[@class='article'] | //section[contains(@class, 'search-results')]//article";
    let mut results = Vec::new();
    for article in nodes(root, articles) {
        let title = ".//h2[contains(@class, 'title')]/a";
        let Some(url) = join(ANSA, &xtext(article, &format!("{title}/@href"))) else {
            continue;
        };
        let content = ".//div[@class='text'] | .//p[contains(@class, 'summary')]";
        let mut result = SearchResult::new(url, xtext(article, title), xtext(article, content));
        let thumbnail = xtext(article, "(.//img/@src)[1]");
        result.thumbnail = join(ANSA, &thumbnail);
        result.published_date = iso_date(&xtext(article, ".//time/@datetime"));
        results.push(result);
    }
    results
}

// bpb

const BPB: &str = "https://www.bpb.de";

pub(super) fn bpb_request(ctx: &SearchContext) -> Request {
    let args = [
        ("query[term]", ctx.query.clone()),
        ("page", (ctx.pageno - 1).to_string()),
        ("sort[direction]", "descending".to_string()),
        ("payload[nid]", "65350".to_string()),
    ];
    Request::get(format!("{BPB}/bpbapi/filter/search?{}", urlencode(&args)))
}

pub(super) fn bpb(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/teaser") {
        let mut result = SearchResult::new(
            format!("{BPB}{}", text(item, "/teaser/link/url")),
            text(item, "/teaser/title"),
            text(item, "/teaser/text"),
        );
        let sources = array(item, "/teaser/image/sources");
        result.thumbnail = sources
            .last()
            .and_then(|source| some(text(source, "/url")))
            .map(|url| format!("{BPB}{url}"));
        let authors = array(item, "/extension/authors").iter();
        let authors: Vec<String> = authors.map(|author| text(author, "/name")).collect();
        let mut metadata = vec![("overline".to_string(), text(item, "/extension/overline"))];
        if !authors.is_empty() {
            metadata.push(("authors".into(), authors.join(", ")));
        }
        result.metadata = Some(metadata);
        result.published_date = item
            .pointer("/extension/publishingDate")
            .and_then(Value::as_i64)
            .and_then(timestamp);
        results.push(result);
    }
    Ok(results)
}

// destatis

const DESTATIS: &str = "https://www.destatis.de";

pub(super) fn destatis_request(ctx: &SearchContext) -> Request {
    let args = [
        ("templateQueryString", ctx.query.clone()),
        // encoded twice, like upstream
        ("gtp", format!("474_list%3D{}", ctx.pageno)),
    ];
    Request::get(format!(
        "{DESTATIS}/SiteGlobals/Forms/Suche/Expertensuche_Formular.html?{}",
        urlencode(&args)
    ))
}

pub(super) fn destatis(ctx: &SearchContext, body: &str) -> Vec<SearchResult> {
    let package = page(body);
    let document = package.as_document();
    let root = crate::xpath::html_element(document);
    // the page repeats its recommendation on the next pages
    let extra = match ctx.pageno > 1 {
        true => " and not(contains(@class, 'c-result--recommended'))",
        false => "",
    };
    // upstream's `//div[...l-content-wrapper]`: the wrapper is a <section> now
    let results_xpath = format!(
        "//*[contains(@class, \"l-content-wrapper\")]/div[contains(@class, \"row\")]\
         /div[contains(@class, \"column\")]/div[contains(@class, \"c-result\"){extra}]"
    );
    let mut results = Vec::new();
    for item in nodes(root, &results_xpath) {
        // the links are absolute now (upstream prepends the site)
        let Some(url) = join(&format!("{DESTATIS}/"), &xtext(item, "(.//a/@href)[1]")) else {
            continue;
        };
        let doctype = xtext(item, ".//div[contains(@class, \"c-result__doctype\")]/p");
        let date = xtext(item, ".//a/span[contains(@class, \"c-result__date\")]");
        let mut result = SearchResult::new(
            url,
            xtext(item, ".//a/text()"),
            xtext(item, ".//div[contains(@class, \"column\")]/p/text()"),
        );
        let metadata = [("doctype", doctype), ("date", date)];
        let metadata = metadata.into_iter().filter(|(_, value)| !value.is_empty());
        let metadata: Vec<_> = metadata.map(|(k, v)| (k.to_string(), v)).collect();
        result.metadata = Some(metadata).filter(|metadata| !metadata.is_empty());
        results.push(result);
    }
    results
}
