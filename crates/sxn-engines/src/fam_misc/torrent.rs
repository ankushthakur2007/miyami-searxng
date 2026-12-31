//! The torrent modules (upstream `kickass.py`, `piratebay.py`,
//! `solidtorrents.py`, `bt4g.py`, `1337x.py`, `nyaa.py`,
//! `tokyotoshokan.py`, `btdigg.py`): results of the torrent template.

use once_cell::sync::Lazy;
use regex::Regex;
use sxn_core::engine::{EngineError, EngineResult, SearchContext};
use sxn_core::model::{SearchResult, Torrent};
use sxn_core::util::collapse_whitespace;

use super::{
    by_seeders, humanize_bytes, int_or_zero, json, number, parse_date, quote, select, select_first,
    select_text, string, timestamp, torrent, urlencode, MiscEngine, Request,
};
use crate::html::absolute;
use crate::xpath::{self, node_text};

/// A count of a page (`None`: not a number).
fn count(text: &str) -> Option<u64> {
    text.trim().replace(',', "").parse().ok()
}

// kickass

pub(super) fn kickass_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let base_url = engine.base_url("https://kickasstorrents.to");
    let query = quote(&ctx.query);
    Request::get(format!("{base_url}/usearch/{query}/{}/", ctx.pageno))
}

pub(super) fn kickass(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let base_url = engine.base_url("https://kickasstorrents.to");
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    // the first row is the head of the table
    let rows = select(
        root,
        r#"//table[contains(@class, "data")]//tr[descendant::a]"#,
    );
    for row in rows.into_iter().skip(1) {
        let href = select_first(row, r#".//a[contains(@class, "cellMainLink")]/@href"#);
        if href.is_empty() {
            continue;
        }
        let title = select_text(row, r#".//a[contains(@class, "cellMainLink")]"#);
        let content = select_text(row, r#".//span[@class="font11px lightgrey block"]"#);
        let fields = Torrent {
            seed: Some(int_or_zero(&select_text(
                row,
                r#".//td[contains(@class, "green")]"#,
            ))),
            leech: Some(int_or_zero(&select_text(
                row,
                r#".//td[contains(@class, "red")]"#,
            ))),
            filesize: select_text(row, r#".//td[contains(@class, "nobr")]"#),
            magnetlink: select_first(row, r#".//a[starts-with(@href, "magnet:")]/@href"#),
            ..Default::default()
        };
        results.push(torrent(
            format!("{base_url}{href}"),
            &title,
            &content,
            fields,
        ));
    }
    by_seeders(results)
}

// piratebay

/// The trackers of the magnet links (upstream's list).
const TRACKERS: [&str; 8] = [
    "udp://tracker.coppersurfer.tk:6969/announce",
    "udp://9.rarbg.to:2920/announce",
    "udp://tracker.opentrackr.org:1337",
    "udp://tracker.internetwarriors.net:1337/announce",
    "udp://tracker.leechers-paradise.org:6969/announce",
    "udp://tracker.coppersurfer.tk:6969/announce",
    "udp://tracker.pirateparty.gr:6969/announce",
    "udp://tracker.cyberia.is:6969/announce",
];

pub(super) fn piratebay_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    // the category of the search, else the first one of the engine
    let category = ctx.params.get("category").map(String::as_str);
    let categories = engine.base.categories();
    let category = category.or(categories.first().map(String::as_str));
    let search_type = match category {
        Some("music") => "100",
        Some("videos") => "200",
        _ => "0",
    };
    let query = quote(&ctx.query);
    Request::get(format!(
        "https://apibay.org/q.php?q={query}&cat={search_type}"
    ))
}

pub(super) fn piratebay(engine: &MiscEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let items = answer.as_array().map_or(&[][..], Vec::as_slice);
    let first = items.first().map(|item| string(item, "/name"));
    if first.as_deref() == Some("No results returned") {
        return Ok(Vec::new());
    }
    let url = engine.setting("url", "https://thepiratebay.org/");
    let url = url.trim_end_matches('/');
    let mut results = Vec::new();
    for item in items {
        let name = string(item, "/name");
        let magnetlink = format!(
            "magnet:?xt=urn:btih:{}&dn={}&tr={}",
            string(item, "/info_hash"),
            quote(&name),
            TRACKERS.join("&tr=")
        );
        let fields = Torrent {
            seed: number(item, "/seeders"),
            leech: number(item, "/leechers"),
            filesize: humanize_bytes(number(item, "/size").unwrap_or(0)),
            files: number(item, "/num_files"),
            magnetlink,
            ..Default::default()
        };
        let link = format!("{url}/description.php?id={}", string(item, "/id"));
        let mut result = torrent(link, &name, "", fields);
        result.published_date = number(item, "/added").and_then(|added| timestamp(added as i64));
        results.push(result);
    }
    Ok(by_seeders(results))
}

// solidtorrents

pub(super) fn solidtorrents_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let base_url = engine.base_url("https://solidtorrents.to");
    let args = [("q", ctx.query.clone()), ("page", ctx.pageno.to_string())];
    Request::get(format!("{base_url}/search?{}", urlencode(&args)))
}

pub(super) fn solidtorrents(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let base_url = engine.base_url("https://solidtorrents.to");
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    for item in select(root, r#"//li[contains(@class, "search-result")]"#) {
        let torrentfile = select_first(item, r#".//a[contains(@class, "dl-torrent")]/@href"#);
        let magnetlink = select_first(item, r#".//a[contains(@class, "dl-magnet")]/@href"#);
        // the anime results are not torrents
        let stats = select(item, r#".//div[contains(@class, "stats")]/div"#);
        if torrentfile.is_empty() || magnetlink.is_empty() || stats.len() < 5 {
            continue;
        }
        let stat = |index: usize| node_text(&stats[index]);
        let title = select_first(item, r#".//h5[contains(@class, "title")]"#);
        let href = select_first(item, r#".//h5[contains(@class, "title")]/a/@href"#);
        let fields = Torrent {
            seed: count(&stat(3)),
            leech: count(&stat(2)),
            filesize: stat(1),
            magnetlink,
            torrentfile,
            ..Default::default()
        };
        let mut result = torrent(format!("{base_url}{href}"), &title, "", fields);
        result.published_date = parse_date(&stat(4), "%b %d, %Y");
        let category = select_text(item, r#".//a[contains(@class, "category")]"#);
        if !category.is_empty() {
            result.metadata = Some(vec![("category".to_string(), category)]);
        }
        results.push(result);
    }
    results
}

// bt4g

pub(super) fn bt4g_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let url = engine.setting("url", "https://bt4gprx.com");
    let url = url.trim_end_matches('/');
    // a time range sorts the newest first
    let order_by = match ctx.time_range {
        Some(_) => "time".to_string(),
        None => engine.setting("bt4g_order_by", "relevance"),
    };
    let category = engine.setting("bt4g_category", "all");
    Request::get(format!(
        "{url}/search?q={}&orderby={order_by}&category={category}&p={}&page=rss",
        quote(&ctx.query),
        ctx.pageno
    ))
}

pub(super) fn bt4g(body: &str) -> EngineResult<Vec<SearchResult>> {
    let package = sxd_document::parser::parse(body)
        .map_err(|error| EngineError::Parse(format!("bt4g rss: {error:?}")))?;
    // the <rss> element
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    for item in select(root, "./channel/item") {
        let description = select_text(item, "./description");
        let filesize = description.split("<br>").nth(1).unwrap_or_default();
        let fields = Torrent {
            // upstream: "N/A"
            seed: None,
            leech: None,
            filesize: filesize.trim().to_string(),
            magnetlink: select_text(item, "./link"),
            ..Default::default()
        };
        let title = select_text(item, "./title");
        let mut result = torrent(select_text(item, "./guid"), &title, "", fields);
        let published = select_text(item, "./pubDate");
        result.published_date = parse_date(&published, "%a,%d %b %Y %H:%M:%S %z");
        results.push(result);
    }
    Ok(results)
}

// 1337x

const X1337_URL: &str = "https://1337x.to/";

pub(super) fn x1337_request(ctx: &SearchContext) -> Request {
    let query = quote(&ctx.query);
    Request::get(format!("{X1337_URL}search/{query}/{}/", ctx.pageno))
}

pub(super) fn x1337(body: &str) -> Vec<SearchResult> {
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    for row in select(root, r#"//table[contains(@class, "table-list")]/tbody//tr"#) {
        let href = select_first(row, r#"./td[contains(@class, "name")]/a[2]/@href"#);
        if href.is_empty() {
            continue;
        }
        let title = select_text(row, r#"./td[contains(@class, "name")]/a[2]"#);
        let fields = Torrent {
            seed: count(&select_text(row, r#".//td[contains(@class, "seeds")]"#)),
            leech: count(&select_text(row, r#".//td[contains(@class, "leeches")]"#)),
            filesize: select_text(row, r#".//td[contains(@class, "size")]/text()"#),
            ..Default::default()
        };
        results.push(torrent(absolute(X1337_URL, &href), &title, "", fields));
    }
    results
}

// nyaa

pub(super) fn nyaa_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let base_url = engine.base_url("https://nyaa.si");
    let args = [("q", ctx.query.clone()), ("p", ctx.pageno.to_string())];
    Request::get(format!("{base_url}/?{}", urlencode(&args)))
}

pub(super) fn nyaa(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let base_url = engine.base_url("https://nyaa.si") + "/";
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    for row in select(
        root,
        r#"//table[contains(@class, "torrent-list")]//tr[not(th)]"#,
    ) {
        let Some(link) = select(row, ".//td[2]/a[last()]").first().copied() else {
            continue;
        };
        let category = select_first(row, ".//td[1]/a[1]/@title");
        let mut fields = Torrent::default();
        for href in select(row, ".//td[3]/a/@href") {
            let href = node_text(&href);
            if href.contains("magnet") {
                fields.magnetlink = href;
            } else {
                // upstream keeps the link relative
                fields.torrentfile = absolute(&base_url, &href);
            }
        }
        fields.seed = Some(int_or_zero(&select_text(row, ".//td[6]/text()")));
        fields.leech = Some(int_or_zero(&select_text(row, ".//td[7]/text()")));
        fields.filesize = select_first(row, ".//td[4]/text()");
        let downloads = int_or_zero(&select_text(row, ".//td[8]/text()"));
        let content = format!("Category: \"{category}\". Downloaded {downloads} times.");
        let url = absolute(&base_url, &select_first(link, "./@href"));
        results.push(torrent(url, &node_text(&link), &content, fields));
    }
    results
}

// tokyotoshokan

const TOKYOTOSHOKAN_URL: &str = "https://www.tokyotosho.info/";

pub(super) fn tokyotoshokan_request(ctx: &SearchContext) -> Request {
    let args = [
        ("page", ctx.pageno.to_string()),
        ("terms", ctx.query.clone()),
    ];
    Request::get(format!(
        "{TOKYOTOSHOKAN_URL}search.php?{}",
        urlencode(&args)
    ))
}

pub(super) fn tokyotoshokan(body: &str) -> Vec<SearchResult> {
    static SIZE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[\d.]+(T|G|M)?B").unwrap());
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    // a torrent is two rows: its name, then its details
    let rows = select(
        root,
        r#"//table[@class="listing"]//tr[contains(@class, "category_0")]"#,
    );
    if !rows.len().is_multiple_of(2) {
        return Vec::new();
    }
    let mut results = Vec::new();
    for pair in rows.chunks(2) {
        let links = select(pair[0], r#"./td[@class="desc-top"]/a"#);
        let Some(last) = links.last().copied() else {
            continue;
        };
        let mut fields = Torrent::default();
        if links.len() == 2 {
            let magnet = select_first(links[0], "./@href");
            if magnet.starts_with("magnet") {
                fields.magnetlink = magnet;
            }
        }
        let mut content = String::new();
        let mut published = None;
        let details = select_first(pair[1], r#"./td[@class="desc-bot"]"#);
        for item in details.split('|').map(str::trim) {
            if item.starts_with("Size:") {
                let size = SIZE.find(item).map(|size| size.as_str().to_string());
                fields.filesize = size.unwrap_or_default();
            } else if item.starts_with("Date:") {
                published = parse_date(item, "Date: %Y-%m-%d %H:%M UTC");
            } else if item.starts_with("Comment:") {
                content = item.to_string();
            }
        }
        let stats = select(pair[1], r#"./td[@class="stats"]/span"#);
        if stats.len() == 3 {
            fields.seed = Some(int_or_zero(&node_text(&stats[0])));
            fields.leech = Some(int_or_zero(&node_text(&stats[1])));
        }
        let url = select_first(last, "./@href");
        let mut result = torrent(url, &node_text(&last), &content, fields);
        result.published_date = published;
        results.push(result);
    }
    results
}

// btdigg

const BTDIGG_URL: &str = "https://btdig.com";

pub(super) fn btdigg_request(ctx: &SearchContext) -> Request {
    let query = quote(&ctx.query);
    let page = ctx.pageno.max(1) - 1;
    Request::get(format!("{BTDIGG_URL}/search?q={query}&p={page}"))
}

pub(super) fn btdigg(body: &str) -> Vec<SearchResult> {
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    for item in select(root, r#"//div[@class="one_result"]"#) {
        let Some(link) = select(item, r#".//div[@class="torrent_name"]//a"#)
            .first()
            .copied()
        else {
            continue;
        };
        let url = absolute(BTDIGG_URL, &select_first(link, "./@href"));
        // the lines of the excerpt (the files of the torrent)
        let excerpt = select(item, r#".//div[@class="torrent_excerpt"]"#);
        let content = excerpt.first().map(|node| node.string_value());
        let content = content.unwrap_or_default().trim().replace('\n', " | ");
        let content = content.split_whitespace().collect::<Vec<_>>().join(" ");
        let files = select_first(item, r#".//span[@class="torrent_files"]/text()"#);
        let fields = Torrent {
            // "181.26&nbsp;GB"
            filesize: collapse_whitespace(&select_first(
                item,
                r#".//span[@class="torrent_size"]/text()"#,
            )),
            files: if files.is_empty() {
                Some(1)
            } else {
                count(&files)
            },
            magnetlink: select_first(item, r#".//div[@class="torrent_magnet"]//a/@href"#),
            ..Default::default()
        };
        results.push(torrent(url, &node_text(&link), &content, fields));
    }
    results
}
