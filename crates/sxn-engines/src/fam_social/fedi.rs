//! The fediverse and the forums: lemmy, mastodon, tootfinder, 9gag,
//! discourse and boardreader.

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use sxn_core::engine::{EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Image, ResultKind, SearchResult, TimeRange, Video};
use sxn_core::util::html_unescape;

use super::{
    array, html_to_text, iso_date, json, markdown_to_text, scalar, some, text, timestamp,
    urlencode, Request, SocialEngine,
};

// lemmy

pub(super) fn lemmy_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
        ("type_", engine.option("lemmy_type", "Communities")),
    ];
    let base_url = engine.base_url("https://lemmy.ml");
    Request::get(format!("{base_url}/api/v3/search?{}", urlencode(&args)))
}

pub(super) fn lemmy(engine: &SocialEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let lemmy_type = engine.option("lemmy_type", "Communities");
    let key = lemmy_type.to_lowercase();
    let mut results = Vec::new();
    for item in array(&data, &format!("/{key}")) {
        let user = || {
            some(text(item, "/creator/display_name")).unwrap_or_else(|| text(item, "/creator/name"))
        };
        let votes = || {
            vec![
                ("upvotes".to_string(), scalar(item, "/counts/upvotes")),
                ("downvotes".to_string(), scalar(item, "/counts/downvotes")),
                ("user".to_string(), user()),
            ]
        };
        let community = ("community".to_string(), text(item, "/community/title"));
        let result = match lemmy_type.as_str() {
            "Communities" => {
                let mut result = SearchResult::new(
                    text(item, "/community/actor_id"),
                    text(item, "/community/title"),
                    markdown_to_text(&text(item, "/community/description")),
                );
                result.thumbnail = some(text(item, "/community/icon"))
                    .or_else(|| some(text(item, "/community/banner")));
                result.published_date = iso_date(&text(item, "/counts/published"));
                result.metadata = Some(vec![
                    ("subscribers".into(), scalar(item, "/counts/subscribers")),
                    ("posts".into(), scalar(item, "/counts/posts")),
                    (
                        "active users".into(),
                        scalar(item, "/counts/users_active_half_year"),
                    ),
                ]);
                result
            }
            "Users" => SearchResult::new(
                text(item, "/person/actor_id"),
                text(item, "/person/name"),
                markdown_to_text(&text(item, "/person/bio")),
            ),
            "Posts" => {
                let mut result = SearchResult::new(
                    text(item, "/post/ap_id"),
                    text(item, "/post/name"),
                    markdown_to_text(text(item, "/post/body").trim()),
                );
                result.thumbnail = some(text(item, "/post/thumbnail_url"))
                    .map(|url| format!("{url}?format=webp&thumbnail=208"));
                result.published_date = iso_date(&text(item, "/post/published"));
                let mut metadata = votes();
                metadata.push(("comments".into(), scalar(item, "/counts/comments")));
                metadata.push(community);
                result.metadata = Some(metadata);
                result
            }
            _ => {
                let mut result = SearchResult::new(
                    text(item, "/comment/ap_id"),
                    text(item, "/post/name"),
                    markdown_to_text(text(item, "/comment/content").trim()),
                );
                result.published_date = iso_date(&text(item, "/comment/published"));
                let mut metadata = votes();
                metadata.push(community);
                result.metadata = Some(metadata);
                result
            }
        };
        results.push(result);
    }
    Ok(results)
}

// mastodon

pub(super) fn mastodon_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("resolve", "false".to_string()),
        ("type", engine.option("mastodon_type", "accounts")),
        ("limit", "40".to_string()),
    ];
    let base_url = engine.base_url("https://mastodon.social");
    Request::get(format!("{base_url}/api/v2/search?{}", urlencode(&args)))
}

pub(super) fn mastodon(engine: &SocialEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mastodon_type = engine.option("mastodon_type", "accounts");
    let mut results = Vec::new();
    for item in array(&data, &format!("/{mastodon_type}")) {
        if mastodon_type == "accounts" {
            let title = format!(
                "{} ({} followers)",
                text(item, "/username"),
                scalar(item, "/followers_count")
            );
            // the note is HTML (upstream shows it as it is)
            let note = html_to_text(&text(item, "/note"));
            let mut result = SearchResult::new(text(item, "/uri"), title, note);
            result.thumbnail = some(text(item, "/avatar"));
            result.published_date = iso_date(text(item, "/created_at").get(..10).unwrap_or(""));
            results.push(result);
        } else {
            let history = array(item, "/history");
            let sum = |key: &str| -> i64 {
                let counts = history.iter().map(|day| scalar(day, key).parse::<i64>());
                counts.map(|count| count.unwrap_or(0)).sum()
            };
            let content = format!(
                "Hashtag has been used {} times by {} different users",
                sum("/uses"),
                sum("/accounts")
            );
            results.push(SearchResult::new(
                text(item, "/url"),
                text(item, "/name"),
                content,
            ));
        }
    }
    Ok(results)
}

// tootfinder

pub(super) fn tootfinder_request(ctx: &SearchContext) -> Request {
    let query = super::quote(&ctx.query);
    Request::get(format!("https://www.tootfinder.ch/rest/api/search/{query}"))
}

pub(super) fn tootfinder(body: &str) -> EngineResult<Vec<SearchResult>> {
    // PHP warnings come before the JSON line
    let Some(line) = body.lines().find(|line| line.starts_with("[{")) else {
        return Ok(Vec::new());
    };
    let data = json(line)?;
    let mut results = Vec::new();
    for item in data.as_array().map_or(&[][..], Vec::as_slice) {
        let content = html_to_text(&text(item, "/content"));
        let title = some(html_unescape(&text(item, "/card/title")))
            .unwrap_or_else(|| content.chars().take(75).collect());
        let mut result = SearchResult::new(text(item, "/url"), title, content);
        let mut attachments = array(item, "/media_attachments").iter();
        result.thumbnail = attachments
            .find(|attachment| text(attachment, "/type") == "image")
            .and_then(|image| some(text(image, "/preview_url")));
        result.published_date = iso_date(&text(item, "/created_at"));
        results.push(result);
    }
    Ok(results)
}

// 9gag

pub(super) fn ninegag_request(ctx: &SearchContext) -> Request {
    let args = [
        ("query", ctx.query.clone()),
        ("c", ((ctx.pageno - 1) * 10).to_string()),
    ];
    Request::get(format!(
        "https://9gag.com/v1/search-posts?{}",
        urlencode(&args)
    ))
}

pub(super) fn ninegag(body: &str) -> EngineResult<EngineResponse> {
    let data = json(body)?;
    let mut response = EngineResponse::default();
    for post in array(&data, "/data/posts") {
        let image = text(post, "/images/image700/url");
        let tall = super::number(post, "/images/image700/height").unwrap_or(0.0) > 400.0;
        let thumbnail = match tall {
            true => text(post, "/images/imageFbThumbnail/url"),
            false => image.clone(),
        };
        let mut result = SearchResult::new(
            text(post, "/url"),
            text(post, "/title"),
            text(post, "/description"),
        );
        result.published_date = post
            .pointer("/creationTs")
            .and_then(Value::as_i64)
            .and_then(timestamp);
        result.thumbnail = some(thumbnail);
        match text(post, "/type").as_str() {
            "Photo" => {
                result.img_src = some(image);
                result.kind = ResultKind::Image(Image::default());
            }
            "Animated" => {
                result.iframe_src = some(text(post, "/images/image460sv/url"));
                result.kind = ResultKind::Video(Video::default());
            }
            _ => continue,
        }
        response.results.push(result);
    }
    for tag in array(&data, "/data/tags") {
        response.suggestions.push(text(tag, "/key"));
    }
    Ok(response)
}

// discourse

pub(super) fn discourse_request(engine: &SocialEngine, ctx: &SearchContext) -> Option<Request> {
    if ctx.query.chars().count() <= 2 {
        return None;
    }
    let mut query = format!(
        "{} order:{}",
        ctx.query,
        engine.option("api_order", "likes")
    );
    if let Some(time_range) = ctx.time_range {
        let days = match time_range {
            TimeRange::Day => 1,
            TimeRange::Week => 7,
            TimeRange::Month => 31,
            TimeRange::Year => 365,
        };
        let after = jiff::Zoned::now() - jiff::SignedDuration::from_hours(days * 24);
        query.push_str(&format!(" after:{}", after.strftime("%Y-%m-%d")));
    }
    let args = [("q", query), ("page", ctx.pageno.to_string())];
    let url = format!(
        "{}{}?{}",
        engine.base_url(""),
        engine.option("search_endpoint", "/search.json"),
        urlencode(&args)
    );
    let mut request = Request::get(url)
        .header("Accept", "application/json, text/javascript, */*; q=0.01")
        .header("X-Requested-With", "XMLHttpRequest");
    let api_key = engine.base.settings.api_key.clone().unwrap_or_default();
    if let Some(api_key) = some(api_key) {
        request = request.header("Api-Key", api_key);
    }
    if let Some(api_username) = some(engine.option("api_username", "")) {
        request = request.header("Api-Username", api_username);
    }
    Some(request)
}

pub(super) fn discourse(engine: &SocialEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    if data.get("topics").is_none() {
        return Ok(Vec::new());
    }
    let base_url = engine.base_url("");
    let show_avatar = engine.flag("show_avatar", false);
    let mut results = Vec::new();
    for post in array(&data, "/posts") {
        let topic_id = post.get("topic_id");
        let mut topics = array(&data, "/topics").iter();
        // a post without its topic has no title (upstream fails)
        let Some(topic) = topics.find(|topic| topic.get("id") == topic_id) else {
            continue;
        };
        let comments = super::number(topic, "/posts_count").unwrap_or(0.0) as i64;
        let mut metadata = vec![("user".to_string(), format!("@{}", text(post, "/username")))];
        if comments > 1 {
            metadata.push(("comments".into(), comments.to_string()));
        }
        let answered = topic.get("has_accepted_answer").and_then(Value::as_bool);
        if answered == Some(true) {
            metadata.push(("status".into(), "answered".into()));
        } else if comments > 1 {
            let closed = topic.get("closed").and_then(Value::as_bool) == Some(true);
            let status = if closed { "closed" } else { "open" };
            metadata.push(("status".into(), status.into()));
        }
        let mut result = SearchResult::new(
            format!("{base_url}/p/{}", scalar(post, "/id")),
            html_unescape(&text(topic, "/title")),
            html_unescape(&text(post, "/blurb")),
        );
        result.published_date = iso_date(&text(topic, "/created_at"));
        result.metadata = Some(metadata);
        let avatar = text(post, "/avatar_template").replace("{size}", "96");
        if show_avatar && !avatar.is_empty() {
            result.thumbnail = Some(format!("{base_url}{avatar}"));
        }
        results.push(result);
    }
    Ok(results)
}

// boardreader

const BOARDREADER: &str = "https://boardreader.com";

/// The session id of boardreader's home page.
pub(super) async fn boardreader_session(ctx: &SearchContext) -> EngineResult<String> {
    let home = ctx.http.get_text(BOARDREADER).await?;
    boardreader_session_of(&home)
        .ok_or_else(|| EngineError::Other("failed to obtain session id".into()))
}

/// The session id in boardreader's home page (upstream `extr`).
pub fn boardreader_session_of(home: &str) -> Option<String> {
    let start = home.find("'currentSessionId', '")? + "'currentSessionId', '".len();
    let length = home[start..].find('\'')?;
    some(home[start..start + length].to_string())
}

pub(super) fn boardreader_request(
    engine: &SocialEngine,
    ctx: &SearchContext,
    session: &str,
) -> Request {
    let traits = &engine.base.traits;
    let language = traits.get_language(ctx.searxng_locale(), Some("All"));
    let mut args = vec![
        ("query", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
        ("language", language.unwrap_or_else(|| "All".into())),
        ("session_id", session.to_string()),
    ];
    // upstream looks the time range up in json_engine's safe_search_map (a
    // bug that fails every search with a time range): its time_range_map
    let days = match ctx.time_range {
        Some(TimeRange::Day) => Some("1"),
        Some(TimeRange::Week) => Some("7"),
        Some(TimeRange::Month) => Some("30"),
        Some(TimeRange::Year) => Some("365"),
        None => None,
    };
    if let Some(days) = days {
        args.push(("period", days.to_string()));
    }
    Request::get(format!("{BOARDREADER}/return.php?{}", urlencode(&args)))
}

pub(super) fn boardreader(body: &str) -> EngineResult<Vec<SearchResult>> {
    static KEYWORD: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[/?Keyword\]").unwrap());
    let clean = |text: String| html_to_text(&KEYWORD.replace_all(&text, ""));
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/SearchResults") {
        let mut result = SearchResult::new(
            text(item, "/Url"),
            clean(text(item, "/Subject")),
            clean(text(item, "/Text")),
        );
        result.published_date = iso_date(&text(item, "/Published"));
        result.metadata = Some(vec![("author".into(), text(item, "/Author"))]);
        results.push(result);
    }
    Ok(results)
}
