//! The video modules of the family.

use jiff::{
    civil::Date,
    tz::{Offset, TimeZone},
    SignedDuration, Timestamp, ToSpan,
};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use sxn_core::engine::{EngineError, EngineResult, SearchContext};
use sxn_core::model::{SafeSearch, SearchResult, TimeRange};
use sxn_core::util::{encode_query, html_to_text, html_unescape};

use super::{
    array, date, https, humanize, id, json, number, parse_duration, text, timestamp, urlencode,
    video, AvEngine, Module, Request,
};
use crate::general::{bing_market, google_args};
use crate::html;

/// The value of a time range: day, week, month, year.
fn pick<T: Copy>(range: TimeRange, values: [T; 4]) -> T {
    let index = match range {
        TimeRange::Day => 0,
        TimeRange::Week => 1,
        TimeRange::Month => 2,
        TimeRange::Year => 3,
    };
    values[index]
}

// bing_videos

pub(super) fn bing_request(engine: &AvEngine, ctx: &SearchContext) -> Request {
    let mut args = vec![
        ("q", ctx.query.clone()),
        ("async", "content".into()),
        // 35 videos per page, the default of bing
        ("first", ((ctx.pageno - 1) * 35 + 1).to_string()),
        ("count", "35".into()),
    ];
    if let Some(market) = bing_market(&engine.base.traits, ctx.searxng_locale()) {
        args.push(("mkt", market));
    }
    if let Some(range) = ctx.time_range {
        // the age in minutes (upstream `bing_images.time_map`)
        let minutes = pick(range, [1440, 10080, 44640, 525600]);
        args.push(("form", "VRFLTR".into()));
        args.push(("qft", format!(" filterui:videoage-lt{minutes}")));
    }
    let base_url = engine.base_url("https://www.bing.com");
    Request::get(format!("{base_url}/videos/asyncv2?{}", urlencode(&args)))
}

pub(super) fn bing(body: &str) -> Vec<SearchResult> {
    // a client without javascript gets the results in <noscript>, which
    // html5ever reads as text
    let body = body.replace("<noscript>", "").replace("</noscript>", "");
    let document = html::parse(&body);
    let mut results = Vec::new();
    for item in html::select_all(&document, r#"div[id*="mc_vtvc_video"]"#) {
        let meta = html::select_first_in(&item, "div.vrhdata").and_then(|d| html::attr(&d, "vrhm"));
        let Some(meta) = meta.and_then(|meta| serde_json::from_str::<Value>(&meta).ok()) else {
            continue;
        };
        let spans = html::select_all_in(&item, "div.mc_vtvc_meta_block span");
        let info: Vec<String> = spans.iter().map(html::text).collect();
        let mut result = video(
            text(&meta, "/murl"),
            &text(&meta, "/vt"),
            info.join(" - ").trim(),
            parse_duration(&text(&meta, "/du")),
            "",
            String::new(),
        );
        result.thumbnail = html::select_first_in(&item, r#"img[class^="rms"]"#)
            .and_then(|img| html::attr(&img, "data-src-hq"));
        results.push(result);
    }
    results
}

// google_videos

pub(super) fn google_request(engine: &AvEngine, ctx: &SearchContext) -> Request {
    // upstream `google_request(use_locales=False)`: the interface language only
    let args = google_args(&engine.base.traits, ctx.searxng_locale());
    let hl = args
        .into_iter()
        .find(|(key, _)| *key == "hl")
        .map(|(_, v)| v);
    let mut args = vec![
        ("q", ctx.query.clone()),
        ("sca_esv", "1".into()),
        ("hl", hl.unwrap_or_default()),
        ("ie", "utf8".into()),
        ("oe", "utf8".into()),
        ("tbm", "vid".into()),
    ];
    if ctx.pageno > 1 {
        args.push(("start", ((ctx.pageno - 1) * 10).to_string()));
    }
    if let Some(range) = ctx.time_range {
        args.push(("tbs", format!("qdr:{}", pick(range, ["d", "w", "m", "y"]))));
    }
    if ctx.safesearch != SafeSearch::Off {
        let level = ["off", "medium", "high"][ctx.safesearch.as_u8() as usize];
        args.push(("safe", level.into()));
    }
    // these return the direct links of the results
    args.push(("adtest", "on".into()));
    args.push(("adtest-useragent", "SAMSUNG-GT-S5230".into()));
    args.push(("adtest", "preview".into()));
    Request::get(format!(
        "https://www.google.com/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn google(body: &str) -> EngineResult<Vec<SearchResult>> {
    // upstream `detect_google_sorry`
    if body.len() < 2000 && body.contains("/sorry/") {
        return Err(EngineError::Captcha);
    }
    let body = body.trim_start();
    let body = match body.strip_prefix("<?xml") {
        Some(rest) => rest.split_once("?>").map_or(rest, |(_, rest)| rest),
        None => body,
    };
    let document = html::parse(body);
    let mut results = Vec::new();
    for card in html::select_all(&document, r#"div[class*="zMzFAb"]"#) {
        let Some(link) = html::select_first_in(&card, r#"a[class*="fuLhoc"]"#) else {
            continue;
        };
        let title = html::first_text_in(&card, r#"span[class*="CVA68e"]"#).unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let length = html::select_all_in(&card, r#"span[class*="YVIcad"]"#)
            .iter()
            .find_map(|span| parse_duration(&html::text(span)));
        let url = unwrap_google_url(&html::attr(&link, "href").unwrap_or_default());
        let mut result = video(url, &title, "", length, "", String::new());
        result.thumbnail = html::select_first_in(&card, r#"img[class*="SygO9d"]"#)
            .and_then(|img| html::attr(&img, "src"));
        results.push(result);
    }
    Ok(results)
}

/// The target of a google link (`/url?q=<target>`).
fn unwrap_google_url(raw: &str) -> String {
    let base = url::Url::parse("https://www.google.com/").unwrap();
    let target = base.join(raw).ok().and_then(|url| {
        let mut pairs = url.query_pairs();
        pairs
            .find(|(key, _)| key == "q")
            .map(|(_, value)| value.into_owned())
    });
    target
        .filter(|target| target.starts_with("http"))
        .unwrap_or_else(|| raw.to_string())
}

// dailymotion

pub(super) fn dailymotion_request(engine: &AvEngine, ctx: &SearchContext) -> Option<Request> {
    if ctx.query.is_empty() {
        return None;
    }
    let traits = &engine.base.traits;
    let locale = ctx.searxng_locale();
    let region = traits.get_region(locale, Some("en_US")).unwrap_or_default();
    let filter = ctx.safesearch != SafeSearch::Off;
    let fields = "allow_embed,description,title,created_time,duration,url,thumbnail_360_url,id";
    let mut args = vec![
        ("search", ctx.query.clone()),
        ("family_filter", filter.to_string()),
        ("thumbnail_ratio", "original".into()),
        ("languages", traits.get_language(locale, Some("en"))?),
        ("page", ctx.pageno.to_string()),
        ("password_protected", "false".into()),
        ("private", "false".into()),
        ("sort", "relevance".into()),
        ("limit", "10".into()),
        ("fields", fields.into()),
    ];
    if filter {
        // "created for kids": an audience under 16
        args.push(("is_created_for_kids", "true".into()));
    }
    if locale.contains('-') {
        let country = region.split('_').nth(1).unwrap_or_default().to_string();
        args.push(("localization", region));
        args.push(("country", country));
    }
    if let Some(range) = ctx.time_range {
        let days = pick(range, [1, 7, 31, 365]);
        let after = Timestamp::now() - SignedDuration::from_hours(days * 24);
        args.push(("created_after", after.as_second().to_string()));
    }
    let url = format!("https://api.dailymotion.com/videos?{}", urlencode(&args));
    Some(Request::get(url))
}

pub(super) fn dailymotion(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    if let Some(error) = data.get("error") {
        return Err(EngineError::Other(text(error, "/message")));
    }
    let mut results = Vec::new();
    for item in array(&data, "/list") {
        let mut content = html_to_text(&text(item, "/description"));
        if content.chars().count() > 300 {
            content = content.chars().take(300).collect::<String>() + "...";
        }
        let seconds = number(item, "/duration");
        let mut result = video(
            text(item, "/url"),
            &text(item, "/title"),
            &content,
            seconds,
            "",
            String::new(),
        );
        result.published_date = number(item, "/created_time").and_then(timestamp);
        result.thumbnail = Some(https(&text(item, "/thumbnail_360_url")));
        if item["allow_embed"].as_bool() == Some(true) {
            let id = text(item, "/id");
            result.iframe_src = Some(format!("https://www.dailymotion.com/embed/video/{id}"));
        }
        results.push(result);
    }
    Ok(results)
}

// vimeo

/// The JSON web token of the vimeo API (anonymous).
pub(super) async fn vimeo_token(ctx: &SearchContext) -> EngineResult<String> {
    let headers = [("x-requested-with", "XMLHttpRequest")];
    let data: Value = ctx
        .http
        .get_json_with_headers("https://vimeo.com/_next/jwt", &headers)
        .await?;
    let token = text(&data, "/token");
    Some(token)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| EngineError::Parse("vimeo sent no token".into()))
}

pub(super) fn vimeo_request(engine: &AvEngine, ctx: &SearchContext, token: &str) -> Request {
    let args = [
        ("filter_type", "clip".into()),
        ("query", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
        ("per_page", "20".into()),
    ];
    let base_url = engine.base_url("https://api.vimeo.com");
    Request {
        url: format!("{base_url}/search?{}", urlencode(&args)),
        headers: vec![
            ("content-type", "application/json".into()),
            ("authorization", format!("jwt {token}")),
            ("Accept", "application/vnd.vimeo.*+json;version=3.3".into()),
        ],
        body: None,
    }
}

pub(super) fn vimeo(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/data") {
        let clip = &item["clip"];
        let link = text(clip, "/link");
        let id = url::Url::parse(&link)
            .map(|url| url.path().trim_matches('/').to_string())
            .unwrap_or_default();
        let mut result = video(
            link,
            &text(clip, "/name"),
            "",
            number(clip, "/duration"),
            &text(clip, "/user/name"),
            String::new(),
        );
        result.thumbnail = Some(text(clip, "/pictures/base_link"));
        result.published_date = date(text(clip, "/created_time"));
        result.iframe_src = Some(format!("https://player.vimeo.com/video/{id}"));
        results.push(result);
    }
    Ok(results)
}

// peertube and sepiasearch (the same API)

pub(super) fn peertube_request(engine: &AvEngine, ctx: &SearchContext) -> Option<Request> {
    if ctx.query.is_empty() {
        return None;
    }
    let peertube = engine.module == Module::Peertube;
    let mut args = vec![("search", ctx.query.clone())];
    if peertube {
        // upstream also asks for `searchTarget=search-index`, which an
        // instance without the search index (peer.tube) refuses (HTTP 400)
        args.push(("resultType", "videos".into()));
    }
    args.extend([
        ("start", ((ctx.pageno - 1) * 10).to_string()),
        ("count", "10".into()),
        // by match, descending
        ("sort", "-match".into()),
        (
            "nsfw",
            ["both", "false", "false"][ctx.safesearch.as_u8() as usize].into(),
        ),
    ]);
    let mut url = format!(
        "{}/api/v1/search/videos?{}",
        peertube_url(engine),
        urlencode(&args)
    );
    if let Some(language) = engine.base.traits.get_language(ctx.searxng_locale(), None) {
        url.push_str(&format!(
            "&languageOneOf[]={language}&boostLanguages[]={language}"
        ));
    }
    if let Some(range) = ctx.time_range {
        let today = TimeZone::UTC.to_datetime(Timestamp::now()).date();
        let start = match range {
            TimeRange::Day => Ok(today),
            TimeRange::Week => today.checked_sub(7.days()),
            TimeRange::Month => today.checked_sub(1.months()),
            TimeRange::Year => today.checked_sub(12.months()),
        };
        if let Ok(start) = start {
            url.push_str(&format!("&startDate={}", start.strftime("%Y-%m-%d")));
        }
    }
    Some(Request::get(url))
}

/// The instance of peertube (sepiasearch).
pub(super) fn peertube_url(engine: &AvEngine) -> String {
    match engine.module {
        Module::Peertube => engine.base_url("https://peer.tube"),
        _ => engine.base_url("https://sepiasearch.org"),
    }
}

/// The videos of peertube and sepiasearch (upstream `video_response`); an
/// instance sends the paths of its thumbnail and player, not their URLs.
pub(super) fn peertube(body: &str, base_url: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/data") {
        let mut result = video(
            text(item, "/url"),
            &text(item, "/name"),
            &html_to_text(&text(item, "/description")),
            number(item, "/duration"),
            &text(item, "/account/displayName"),
            number(item, "/views").map(humanize).unwrap_or_default(),
        );
        result.published_date = date(text(item, "/publishedAt"));
        // upstream's metadata: the channel (name, handle) and the tags
        let (name, host) = (text(item, "/channel/name"), text(item, "/channel/host"));
        let handle = (!name.is_empty()).then(|| format!("{name}@{host}"));
        let channel: Vec<String> = date(text(item, "/channel/displayName"))
            .into_iter()
            .chain(handle)
            .collect();
        let tags: Vec<&str> = array(item, "/tags")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let metadata = [("channel", channel.join(" | ")), ("tags", tags.join(", "))];
        for (key, value) in metadata.into_iter().filter(|(_, value)| !value.is_empty()) {
            let entries = result.metadata.get_or_insert_with(Vec::new);
            entries.push((key.to_string(), value));
        }
        let url = |key: &str| {
            let path = text(item, &format!("/{key}Path"));
            date(text(item, &format!("/{key}Url")))
                .or_else(|| (!path.is_empty()).then(|| format!("{base_url}{path}")))
        };
        result.iframe_src = url("embed");
        result.thumbnail = url("thumbnail").or_else(|| url("preview"));
        results.push(result);
    }
    Ok(results)
}

// odysee

pub(super) fn odysee_request(engine: &AvEngine, ctx: &SearchContext) -> Request {
    let mut args = vec![
        ("s", ctx.query.clone()),
        ("size", "20".into()),
        ("from", ((ctx.pageno - 1) * 20).to_string()),
        (
            "include",
            "channel,thumbnail_url,title,description,duration,release_time".into(),
        ),
        ("mediaType", "video".into()),
    ];
    if let Some(language) = engine.base.traits.get_language(ctx.searxng_locale(), None) {
        args.push(("language", language));
    }
    if let Some(range) = ctx.time_range {
        let filter = pick(range, ["today", "thisweek", "thismonth", "thisyear"]);
        args.push(("time_filter", filter.into()));
    }
    let base_url = engine.base_url("https://lighthouse.odysee.tv/search");
    Request::get(format!("{base_url}?{}", urlencode(&args)))
}

pub(super) fn odysee(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in data.as_array().map_or(&[][..], Vec::as_slice) {
        let claim = format!("{}:{}", text(item, "/name"), text(item, "/claimId"));
        let mut result = video(
            format!("https://odysee.com/{claim}"),
            &text(item, "/title"),
            &text(item, "/description"),
            number(item, "/duration"),
            &text(item, "/channel"),
            String::new(),
        );
        let released = text(item, "/release_time");
        result.published_date = date(released.split('T').next().unwrap_or_default().into());
        result.thumbnail = Some(format!(
            "https://thumbnails.odycdn.com/optimize/s:390:0/quality:85/plain/{}",
            text(item, "/thumbnail_url")
        ));
        result.iframe_src = Some(format!("https://odysee.com/$/embed/{claim}"));
        results.push(result);
    }
    Ok(results)
}

// rumble

pub(super) fn rumble_request(engine: &AvEngine, ctx: &SearchContext) -> Request {
    let mut args = vec![("q", ctx.query.clone())];
    if ctx.pageno > 1 {
        args.push(("page", ctx.pageno.to_string()));
    }
    let base_url = engine.base_url("https://rumble.com");
    Request::get(format!("{base_url}/search/video?{}", urlencode(&args)))
}

pub(super) fn rumble(body: &str, base_url: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    let mut results = Vec::new();
    for item in html::select_all(&document, r#"li[class*="video-listing-entry"]"#) {
        let attr = |pattern: &str, name: &str| {
            let element = html::select_first_in(&item, pattern);
            element
                .and_then(|e| html::attr(&e, name))
                .unwrap_or_default()
        };
        let Some(href) = html::select_first_in(&item, "a.video-item--a")
            .and_then(|link| html::attr(&link, "href"))
        else {
            continue;
        };
        let views = attr("span.video-item--views", "data-value");
        let rumbles = attr("span.video-item--rumbles", "data-value");
        let mut content = format!("{views} views - {rumbles} rumbles");
        let earned = attr("span.video-item--earned", "data-value");
        if !earned.is_empty() {
            content.push_str(&format!(" - ${earned}"));
        }
        let mut result = video(
            html::absolute(base_url, &href),
            &html::first_text_in(&item, "h3.video-item--title").unwrap_or_default(),
            &content,
            parse_duration(&attr("span.video-item--duration", "data-value")),
            &html::first_text_in(&item, "div.ellipsis-1").unwrap_or_default(),
            views,
        );
        result.published_date = date(attr("time.video-item--time", "datetime"));
        result.thumbnail = date(attr("img.video-item--img", "src"));
        results.push(result);
    }
    results
}

// bitchute

pub(super) fn bitchute_request(ctx: &SearchContext) -> Request {
    let body = serde_json::json!({
        "offset": (ctx.pageno - 1) * 20,
        "limit": 20,
        "query": ctx.query,
        "sensitivity_id": "normal",
        "sort": "new",
    });
    Request {
        url: "https://api.bitchute.com/api/beta/search/videos".into(),
        headers: vec![("content-type", "application/json".into())],
        body: Some(body.to_string()),
    }
}

pub(super) fn bitchute(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/videos") {
        let id = text(item, "/video_id");
        let mut result = video(
            format!("https://www.bitchute.com/video/{id}"),
            &text(item, "/video_name"),
            &html_to_text(&text(item, "/description")),
            parse_duration(&text(item, "/duration")),
            &text(item, "/channel/channel_name"),
            number(item, "/view_count").map_or(String::new(), |n| n.to_string()),
        );
        result.published_date = date(text(item, "/date_published"));
        result.thumbnail = date(text(item, "/thumbnail_url"));
        result.iframe_src = Some(format!("https://www.bitchute.com/embed/{id}"));
        results.push(result);
    }
    Ok(results)
}

// ccc_media (media.ccc.de)

pub(super) fn ccc_request(ctx: &SearchContext) -> Request {
    let args = [("q", ctx.query.clone()), ("page", ctx.pageno.to_string())];
    let url = "https://api.media.ccc.de/public/events/search";
    Request::get(format!("{url}?{}", urlencode(&args)))
}

pub(super) fn ccc(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/events") {
        // the first video, an mp4 one if there is one
        let mut iframe_src = None;
        for recording in array(item, "/recordings") {
            let mime_type = text(recording, "/mime_type");
            if mime_type.starts_with("video") && (iframe_src.is_none() || mime_type == "video/mp4")
            {
                iframe_src = date(text(recording, "/recording_url"));
            }
        }
        let mut result = video(
            text(item, "/frontend_link"),
            &text(item, "/title"),
            &text(item, "/description"),
            number(item, "/length"),
            "",
            String::new(),
        );
        result.published_date = date(text(item, "/date"));
        result.thumbnail = date(text(item, "/thumb_url"));
        result.iframe_src = iframe_src;
        results.push(result);
    }
    Ok(results)
}

// bilibili

/// The `buvid3` cookie of bilibili: random, once per process (upstream).
static BUVID3: Lazy<String> = Lazy::new(|| {
    use std::hash::{BuildHasher, Hasher};
    let random = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    format!("{random:016X}infoc")
});

pub(super) fn bilibili_request(ctx: &SearchContext) -> Request {
    let mut args = vec![
        ("__refresh__", "true".into()),
        ("page", ctx.pageno.to_string()),
        ("page_size", "20".into()),
        ("single_column", "0".into()),
        ("keyword", ctx.query.clone()),
        ("search_type", "video".into()),
    ];
    if let Some(range) = ctx.time_range {
        let (begin, end) = bilibili_pubtime(range, Timestamp::now());
        args.push(("pubtime_begin_s", begin.to_string()));
        args.push(("pubtime_end_s", end.to_string()));
    }
    let url = "https://api.bilibili.com/x/web-interface/search/type";
    let cookie = format!(
        "innersign=0; buvid3={}; i-wanna-go-back=-1; b_ut=7; FEED_LIVE_VERSION=V8; \
         header_theme_version=undefined; home_feed_column=4",
        *BUVID3
    );
    Request {
        url: format!("{url}?{}", urlencode(&args)),
        headers: vec![
            ("Referer", "https://www.bilibili.com/".into()),
            (
                "Accept",
                "application/json, text/javascript, */*; q=0.01".into(),
            ),
            ("Cookie", cookie),
        ],
        body: None,
    }
}

/// The publication times of a time range: calendar days of China Standard
/// Time, like bilibili's web site (`day`: today 00:00:00 to 23:59:59).
fn bilibili_pubtime(range: TimeRange, now: Timestamp) -> (i64, i64) {
    let china = Offset::from_hours(8).unwrap();
    let today = china.to_datetime(now).date();
    let first = today - pick(range, [0_i64, 6, 29, 364]).days();
    let at = |day: Date, h, m, s| {
        let time = day.at(h, m, s, 0);
        china.to_timestamp(time).unwrap().as_second()
    };
    (at(first, 0, 0, 0), at(today, 23, 59, 59))
}

/// A text without its tags; the tags of bilibili's titles mark the words
/// of the query inside a word (`学会<em>Linux</em>`).
fn strip_tags(text: &str) -> String {
    static TAG: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]*>").unwrap());
    html_unescape(&TAG.replace_all(text, ""))
}

pub(super) fn bilibili(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    // -412: the request was blocked (bilibili's "risk control")
    if number(&data, "/code") == Some(-412) {
        return Err(EngineError::AccessDenied);
    }
    let mut results = Vec::new();
    for item in array(&data, "/data/result") {
        let mut result = video(
            text(item, "/arcurl"),
            &strip_tags(&text(item, "/title")),
            &text(item, "/description"),
            // minutes past the hour too: "801:43"
            parse_duration(&text(item, "/duration")),
            &text(item, "/author"),
            String::new(),
        );
        result.published_date = number(item, "/pubdate").and_then(timestamp);
        let picture = text(item, "/pic");
        result.thumbnail = date(match picture.starts_with("//") {
            true => format!("https:{picture}"),
            false => picture,
        });
        let aid = id(item, "/aid");
        result.iframe_src = Some(format!(
            "https://player.bilibili.com/player.html?aid={aid}&high_quality=1&autoplay=false&danmaku=0"
        ));
        results.push(result);
    }
    Ok(results)
}

// niconico

pub(super) fn niconico_request(ctx: &SearchContext) -> Request {
    let mut url = format!(
        "https://www.nicovideo.jp/search/{}?page={}",
        encode_query(&ctx.query),
        ctx.pageno
    );
    if let Some(range) = ctx.time_range {
        let start =
            Timestamp::now() - SignedDuration::from_hours(pick(range, [1, 7, 30, 365]) * 24);
        url.push_str(&format!("&start={}", start.strftime("%Y-%m-%d")));
    }
    Request::get(url)
}

/// Upstream reads the result list of the page, which niconico now renders
/// with javascript; the page has the search answer in a `<meta>`.
pub(super) fn niconico(body: &str) -> EngineResult<Vec<SearchResult>> {
    let document = html::parse(body);
    let meta = html::select_first(&document, r#"meta[name="server-response"]"#)
        .and_then(|meta| html::attr(&meta, "content"))
        .ok_or_else(|| EngineError::Parse("niconico sent no server-response".into()))?;
    let data = json(&meta)?;
    let mut results = Vec::new();
    for item in array(&data, "/data/response/$getSearchVideoV2/data/items") {
        let id = text(item, "/id");
        if id.is_empty() {
            continue;
        }
        let mut result = video(
            format!("https://www.nicovideo.jp/watch/{id}"),
            &text(item, "/title"),
            &text(item, "/shortDescription"),
            number(item, "/duration"),
            &text(item, "/owner/name"),
            number(item, "/count/view").map_or(String::new(), humanize),
        );
        result.published_date = date(text(item, "/registeredAt"));
        result.thumbnail = date(text(item, "/thumbnail/listingUrl"));
        result.iframe_src = Some(format!("https://embed.nicovideo.jp/watch/{id}"));
        results.push(result);
    }
    Ok(results)
}

// acfun

pub(super) fn acfun_request(ctx: &SearchContext) -> Request {
    let args = [
        ("keyword", ctx.query.clone()),
        ("pCursor", ctx.pageno.to_string()),
    ];
    Request::get(format!("https://www.acfun.cn/search?{}", urlencode(&args)))
}

/// The page sends its parts as JSON (`bigPipe.onPageletArrive({...})`).
pub(super) fn acfun(body: &str) -> Vec<SearchResult> {
    static PAGELET: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"(?s)bigPipe\.onPageletArrive\((\{.*?\})\);").unwrap());
    let mut results = Vec::new();
    for pagelet in PAGELET.captures_iter(body) {
        let Ok(pagelet) = serde_json::from_str::<Value>(&pagelet[1]) else {
            continue;
        };
        let document = html::parse(&text(&pagelet, "/html"));
        for block in html::select_all(&document, r#"div[class*="search-video"]"#) {
            let log = html::attr(&block, "data-exposure-log").unwrap_or_default();
            let Ok(log) = serde_json::from_str::<Value>(&log) else {
                continue;
            };
            let id = id(&log, "/content_id");
            let title = text(&log, "/title");
            if title.is_empty() || id.is_empty() {
                continue;
            }
            let first_text =
                |pattern: &str| html::first_text_in(&block, pattern).unwrap_or_default();
            let mut result = video(
                format!("https://www.acfun.cn/v/ac{id}"),
                &title,
                &first_text(r#"div[class*="video__main__intro"]"#),
                parse_duration(&first_text(r#"span[class*="video__duration"]"#)),
                &first_text(r#"span[class*="user-name"]"#),
                String::new(),
            );
            result.published_date = date(first_text(r#"span[class*="info__create-time"]"#));
            result.thumbnail = html::select_first_in(&block, r#"div[class*="video__cover"] a img"#)
                .and_then(|img| html::attr(&img, "src"));
            result.iframe_src = Some(format!("https://www.acfun.cn/player/ac{id}"));
            results.push(result);
        }
    }
    results
}

// iqiyi

pub(super) fn iqiyi_request(ctx: &SearchContext) -> Request {
    let mut args = vec![
        ("key", ctx.query.clone()),
        ("pageNum", ctx.pageno.to_string()),
        ("pageSize", "25".into()),
    ];
    // iqiyi has no filter for a year
    if let Some(filter) = ctx
        .time_range
        .and_then(|r| pick(r, [Some("1"), Some("2"), Some("3"), None]))
    {
        args.push(("sitePublishDate", filter.into()));
    }
    let url = "https://mesh.if.iqiyi.com/portal/lw/search/homePageV3";
    Request::get(format!("{url}?{}", urlencode(&args)))
}

pub(super) fn iqiyi(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let Some(templates) = data.pointer("/data/templates").and_then(Value::as_array) else {
        return Err(EngineError::Other("iqiyi: invalid response".into()));
    };
    let mut results = Vec::new();
    for entry in templates {
        let album = &entry["albumInfo"];
        let videos = match album.get("videos").and_then(Value::as_array) {
            Some(videos) => videos.iter().collect(),
            None => vec![album],
        };
        for item in videos {
            let url = https(&text(item, "/pageUrl"));
            // the other templates (actors, channels) have no page
            if url.is_empty() {
                continue;
            }
            let mut result = video(
                url,
                &text(item, "/title"),
                &text(album, "/brief/value"),
                number(item, "/duration").map(|ms| ms / 1000),
                "",
                String::new(),
            );
            result.published_date = date(text(album, "/releaseTime/value"));
            result.thumbnail = date(text(album, "/img"));
            results.push(result);
        }
    }
    Ok(results)
}

// mediathekviewweb

pub(super) fn mediathekviewweb_request(ctx: &SearchContext) -> Request {
    let body = serde_json::json!({
        "queries": [{"fields": ["title", "topic", "description"], "query": ctx.query}],
        "sortBy": "timestamp",
        "sortOrder": "desc",
        "future": true,
        "offset": (ctx.pageno - 1) * 10,
        "size": 10,
    });
    Request {
        url: "https://mediathekviewweb.de/api/query".into(),
        headers: vec![("Content-type", "text/plain".into())],
        body: Some(body.to_string()),
    }
}

pub(super) fn mediathekviewweb(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/result/results") {
        let url = ["/url_video_hd", "/url_video", "/url_video_low"]
            .iter()
            .map(|pointer| text(item, pointer))
            .find(|url| !url.is_empty());
        let Some(url) = url else {
            continue;
        };
        let seconds = number(item, "/duration").unwrap_or_default();
        // Python's str(timedelta)
        let hms = format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        );
        let title = format!(
            "{}: {} ({hms})",
            text(item, "/channel"),
            text(item, "/title")
        );
        let mut result = video(
            url.clone(),
            &title,
            &text(item, "/description"),
            Some(seconds),
            "",
            String::new(),
        );
        result.published_date = number(item, "/timestamp").and_then(timestamp);
        result.iframe_src = Some(url);
        results.push(result);
    }
    Ok(results)
}

// ina

pub(super) fn ina_request(ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("espace", "1".into()),
        ("sort", "pertinence".into()),
        ("order", "desc".into()),
        // upstream starts the first page at 12 (and misses 12 results)
        ("offset", ((ctx.pageno - 1) * 12).to_string()),
        ("modified", "size".into()),
    ];
    Request::get(format!(
        "https://www.ina.fr/ajax/recherche?{}",
        urlencode(&args)
    ))
}

pub(super) fn ina(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    let mut results = Vec::new();
    for item in html::select_all(&document, "div#searchHits > div") {
        let href = html::select_first_in(&item, "a").and_then(|a| html::attr(&a, "href"));
        let Some(href) = href else {
            continue;
        };
        let first_text = |pattern: &str| html::first_text_in(&item, pattern).unwrap_or_default();
        let content = first_text(r#"div[class*="dateAgenda"]"#)
            + &first_text(r#"div[class*="sous-titre-fonction"]"#);
        let mut result = video(
            html::absolute("https://www.ina.fr", &href),
            &first_text(r#"div[class*="title-bloc-small"]"#),
            &content,
            None,
            "",
            String::new(),
        );
        result.thumbnail =
            html::select_first_in(&item, "img").and_then(|img| html::attr(&img, "data-src"));
        results.push(result);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bilibili_time_ranges_are_days_of_china() {
        // 2026-12-06 02:00 in China
        let now = "2026-12-05T18:00:00Z".parse::<Timestamp>().unwrap();
        let (begin, end) = bilibili_pubtime(TimeRange::Day, now);
        let china = Offset::from_hours(8).unwrap();
        let begin = Timestamp::from_second(begin)
            .unwrap()
            .to_zoned(china.to_time_zone());
        let end = Timestamp::from_second(end)
            .unwrap()
            .to_zoned(china.to_time_zone());
        assert_eq!(
            begin.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            "2026-12-06T00:00:00+08:00"
        );
        assert_eq!(
            end.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            "2026-12-06T23:59:59+08:00"
        );
        let (begin, _) = bilibili_pubtime(TimeRange::Week, now);
        let begin = Timestamp::from_second(begin)
            .unwrap()
            .to_zoned(china.to_time_zone());
        assert_eq!((begin.day(), begin.month()), (30, 11));
    }

    #[test]
    fn google_links_are_unwrapped() {
        assert_eq!(
            unwrap_google_url("/url?q=https://example.org/a&sa=U"),
            "https://example.org/a"
        );
        assert_eq!(unwrap_google_url("https://x.org/"), "https://x.org/");
    }
}
