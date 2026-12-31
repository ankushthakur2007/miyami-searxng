//! The audio modules of the family: music, lyrics, radio, podcasts.

use std::hash::{BuildHasher, Hasher};

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use sxn_core::engine::{EngineError, EngineResult, SearchContext};
use sxn_core::model::SearchResult;

use super::{
    array, date, duration, https, id, json, number, text, timestamp, urlencode, AvEngine, Request,
};
use crate::html;

/// A result of the default template with a player.
fn track(url: String, title: &str, content: &str, iframe_src: Option<String>) -> SearchResult {
    let mut result = SearchResult::new(url, title, content);
    result.iframe_src = iframe_src;
    result
}

// bandcamp

pub(super) fn bandcamp_request(ctx: &SearchContext) -> Request {
    let args = [("q", ctx.query.clone()), ("page", ctx.pageno.to_string())];
    Request::get(format!("https://bandcamp.com/search?{}", urlencode(&args)))
}

pub(super) fn bandcamp(body: &str) -> EngineResult<Vec<SearchResult>> {
    // a javascript challenge instead of the results
    if body.contains("<title>Client Challenge</title>") {
        return Err(EngineError::Captcha);
    }
    let document = html::parse(body);
    let mut results = Vec::new();
    for item in html::select_all(&document, r#"li[class*="searchresult"]"#) {
        let Some(link) = html::select_first_in(&item, "div.itemurl a") else {
            continue;
        };
        let first_text = |pattern: &str| html::first_text_in(&item, pattern).unwrap_or_default();
        let href = html::attr(&link, "href").unwrap_or_default();
        let id = url::Url::parse(&href).ok().and_then(|url| {
            let mut pairs = url.query_pairs();
            pairs
                .find(|(key, _)| key == "search_item_id")
                .map(|(_, id)| id.into_owned())
        });
        // the date of this result (upstream reads the first one of the page)
        let released = first_text("div.released");
        let released = released.trim_start_matches("released ");
        let kind = first_text("div.itemtype").to_lowercase();
        let iframe_src = id.filter(|_| kind == "album" || kind == "track").map(|id| {
            format!("https://bandcamp.com/EmbeddedPlayer/{kind}={id}/size=large/bgcol=000/linkcol=fff/artwork=small")
        });
        let mut result = track(
            html::text(&link),
            &first_text("div.heading a"),
            &first_text("div.subhead"),
            iframe_src,
        );
        result.published_date = ["%B %d, %Y", "%d %B %Y"].iter().find_map(|format| {
            let day = jiff::civil::Date::strptime(format, released).ok()?;
            Some(day.strftime("%Y-%m-%d").to_string())
        });
        result.thumbnail =
            html::select_first_in(&item, "div.art img").and_then(|img| html::attr(&img, "src"));
        results.push(result);
    }
    Ok(results)
}

// genius

pub(super) fn genius_request(ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
        ("per_page", "5".into()),
    ];
    Request::get(format!(
        "https://genius.com/api/search/multi?{}",
        urlencode(&args)
    ))
}

pub(super) fn genius(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for section in array(&data, "/response/sections") {
        for hit in array(section, "/hits") {
            let item = &hit["result"];
            let url = text(item, "/url");
            let mut result = match text(hit, "/type").as_str() {
                "lyric" | "song" => {
                    let highlight = text(hit, "/highlights/0/value");
                    let content = match highlight.is_empty() {
                        true => text(item, "/title_with_featured"),
                        false => highlight,
                    };
                    let api_path = text(item, "/api_path");
                    let player = (!api_path.is_empty())
                        .then(|| format!("https://genius.com{api_path}/apple_music_player"));
                    let mut result = track(url, &text(item, "/full_title"), &content, player);
                    result.thumbnail = date(text(item, "/song_art_image_thumbnail_url"));
                    result.published_date = number(item, "/lyrics_updated_at").and_then(timestamp);
                    result
                }
                "artist" => {
                    let mut result = track(url, &text(item, "/name"), "", None);
                    result.thumbnail = date(text(item, "/image_url"));
                    result
                }
                "album" => {
                    let mut content = text(item, "/name_with_artist");
                    if content.is_empty() {
                        content = text(item, "/name");
                    }
                    if let Some(year) = number(item, "/release_date_components/year") {
                        content = format!("{year} / {content}");
                    }
                    let mut result = track(url, &text(item, "/full_title"), content.trim(), None);
                    result.thumbnail = date(text(item, "/cover_art_url"));
                    result
                }
                _ => continue,
            };
            result.content = result.content.trim().to_string();
            results.push(result);
        }
    }
    Ok(results)
}

// mixcloud

pub(super) fn mixcloud_request(ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("type", "cloudcast".into()),
        ("limit", "10".into()),
        ("offset", ((ctx.pageno - 1) * 10).to_string()),
    ];
    Request::get(format!(
        "https://api.mixcloud.com/search/?{}",
        urlencode(&args)
    ))
}

pub(super) fn mixcloud(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/data") {
        let url = text(item, "/url");
        let player = format!("https://www.mixcloud.com/widget/iframe/?feed={url}");
        let mut result = track(
            url,
            &text(item, "/name"),
            &text(item, "/user/name"),
            Some(player),
        );
        result.thumbnail = date(text(item, "/pictures/medium"));
        result.published_date = date(text(item, "/created_time"));
        results.push(result);
    }
    Ok(results)
}

// soundcloud

/// The client id in a script of soundcloud's web site (not the
/// `google_client_id`).
pub fn soundcloud_client_id_of(script: &str) -> Option<String> {
    static CLIENT_ID: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"(?i)\bclient_id:"([^"]*)""#).unwrap());
    let found = CLIENT_ID.captures(script)?;
    Some(found[1].to_string()).filter(|id| !id.is_empty())
}

/// The guest client id of soundcloud's API: in one of the scripts of the
/// web site (upstream `get_client_id`).
pub(super) async fn soundcloud_client_id(ctx: &SearchContext) -> EngineResult<String> {
    let page = ctx.http.get_text("https://soundcloud.com").await?;
    let scripts: Vec<String> = {
        let document = html::parse(&page);
        let scripts = html::select_all(&document, r#"script[src*="/assets/"]"#);
        let sources = scripts
            .iter()
            .filter_map(|script| html::attr(script, "src"));
        sources.filter(|src| src.starts_with("https://")).collect()
    };
    // the last script has it
    for url in scripts.iter().rev() {
        let Ok(script) = ctx.http.get_text(url).await else {
            continue;
        };
        if let Some(id) = soundcloud_client_id_of(&script) {
            return Ok(id);
        }
    }
    Err(EngineError::Parse("soundcloud: no client_id".into()))
}

pub(super) fn soundcloud_request(ctx: &SearchContext, client_id: &str) -> Request {
    let language = ctx.searxng_locale().split('-').next().unwrap_or_default();
    let app_locale = match language {
        "de" | "en" | "es" | "fr" | "it" | "nl" | "pl" | "sv" => language,
        "oc" => "fr",
        "szl" => "pl",
        "pt" | "pap" => "pt_BR",
        _ => "en",
    };
    let args = [
        ("q", ctx.query.clone()),
        ("offset", ((ctx.pageno - 1) * 10).to_string()),
        ("limit", "10".into()),
        ("facet", "model".into()),
        ("client_id", client_id.into()),
        ("app_locale", app_locale.into()),
    ];
    Request::get(format!(
        "https://api-v2.soundcloud.com/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn soundcloud(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/collection") {
        let url = text(item, "/permalink_url");
        if !matches!(text(item, "/kind").as_str(), "track" | "playlist") || url.is_empty() {
            continue;
        }
        let content: Vec<String> = [text(item, "/description"), text(item, "/label_name")]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let uri: String =
            url::form_urlencoded::byte_serialize(text(item, "/uri").as_bytes()).collect();
        let player = format!("https://w.soundcloud.com/player/?url={uri}");
        let mut result = track(
            url,
            &text(item, "/title"),
            &content.join(" / "),
            Some(player),
        );
        result.published_date = date(text(item, "/last_modified"));
        result.thumbnail =
            date(text(item, "/artwork_url")).or(date(text(item, "/user/avatar_url")));
        // upstream's length, views and author (the default template's sub header)
        let mut metadata = Vec::new();
        let seconds = number(item, "/duration").unwrap_or_default() / 1000;
        if seconds > 0 {
            metadata.push(("length".to_string(), duration(seconds)));
        }
        if let Some(views) = number(item, "/playback_count").filter(|views| *views > 0) {
            metadata.push(("views".into(), views.to_string()));
        }
        if let Some(author) = date(text(item, "/user/full_name")) {
            metadata.push(("author".into(), author));
        }
        result.metadata = Some(metadata).filter(|metadata| !metadata.is_empty());
        results.push(result);
    }
    Ok(results)
}

// radio_browser

/// A server of the radio browser API, at random (upstream asks the DNS of
/// `all.api.radio-browser.info`; the API lists its servers too).
pub(super) async fn radio_browser_server(ctx: &SearchContext) -> EngineResult<String> {
    let url = "https://all.api.radio-browser.info/json/servers";
    let servers: Value = ctx.http.get_json(url).await?;
    let mut names: Vec<String> = array(&servers, "")
        .iter()
        .map(|server| text(server, "/name"))
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return Err(EngineError::Other("radio browser: no server".into()));
    }
    let random = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    Ok(format!("https://{}", names[random as usize % names.len()]))
}

pub(super) fn radio_browser_request(
    engine: &AvEngine,
    ctx: &SearchContext,
    server: &str,
) -> Request {
    let mut args = vec![
        ("name", ctx.query.clone()),
        ("order", "votes".into()),
        ("offset", ((ctx.pageno - 1) * 10).to_string()),
        ("limit", "10".into()),
        ("hidebroken", "true".into()),
        ("reverse", "true".into()),
    ];
    // the setting `station_filters`: `language`, `countrycode` (none by default)
    let filters = engine.base.settings.extra.get("station_filters");
    let filter = |name: &str| {
        let filters = filters.and_then(|filters| filters.as_sequence());
        filters.is_some_and(|filters| filters.iter().any(|f| f.as_str() == Some(name)))
    };
    let traits = &engine.base.traits;
    let locale = ctx.searxng_locale();
    if filter("language") {
        if let Some(language) = traits.get_language(locale, None) {
            args.push(("language", language));
        }
    }
    if filter("countrycode") && locale.contains('-') {
        let country = locale.rsplit('-').next().unwrap_or_default().to_uppercase();
        let known = array(&traits.custom, "/countrycodes");
        if known.iter().any(|code| code.as_str() == Some(&country)) {
            args.push(("countrycode", country));
        }
    }
    Request::get(format!(
        "{server}/json/stations/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn radio_browser(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for station in array(&data, "") {
        let stream = text(station, "/url_resolved");
        let mut url = text(station, "/homepage");
        if url.is_empty() {
            url = stream.clone();
        }
        let mut content = Vec::new();
        let tags = text(station, "/tags")
            .split(',')
            .collect::<Vec<_>>()
            .join(", ");
        content.extend([tags, text(station, "/state"), text(station, "/country")]);
        content.retain(|part| !part.trim().is_empty());
        let mut metadata = Vec::new();
        let codec = text(station, "/codec");
        if !codec.is_empty() && !codec.eq_ignore_ascii_case("unknown") {
            metadata.push(("codec".to_string(), codec));
        }
        for (key, pointer) in [
            ("bitrate", "/bitrate"),
            ("votes", "/votes"),
            ("clicks", "/clickcount"),
        ] {
            if let Some(value) = number(station, pointer).filter(|value| *value != 0) {
                metadata.push((key.to_string(), value.to_string()));
            }
        }
        let content: Vec<&str> = content.iter().map(|part| part.trim()).collect();
        let mut result = track(
            url,
            &text(station, "/name"),
            &content.join(" | "),
            Some(https(&stream)),
        );
        result.thumbnail = date(https(&text(station, "/favicon")));
        result.metadata = Some(metadata).filter(|metadata| !metadata.is_empty());
        results.push(result);
    }
    Ok(results)
}

// deezer

pub(super) fn deezer_request(ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("index", ((ctx.pageno - 1) * 25).to_string()),
    ];
    Request::get(format!(
        "https://api.deezer.com/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn deezer(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/data") {
        if text(item, "/type") != "track" {
            continue;
        }
        let title = text(item, "/title");
        let content = format!(
            "{} - {} - {title}",
            text(item, "/artist/name"),
            text(item, "/album/title")
        );
        let player = format!(
            "https://www.deezer.com/plugins/player?type=tracks&id={}",
            id(item, "/id")
        );
        results.push(track(
            https(&text(item, "/link")),
            &title,
            &content,
            Some(player),
        ));
    }
    Ok(results)
}

// fyyd (podcasts)

pub(super) fn fyyd_request(ctx: &SearchContext) -> Request {
    let args = [
        ("term", ctx.query.clone()),
        ("count", "10".into()),
        ("page", (ctx.pageno - 1).to_string()),
    ];
    Request::get(format!(
        "https://api.fyyd.de/0.2/search/podcast?{}",
        urlencode(&args)
    ))
}

pub(super) fn fyyd(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/data") {
        let mut result = track(
            text(item, "/htmlURL"),
            &text(item, "/title"),
            &text(item, "/description"),
            None,
        );
        result.thumbnail = date(text(item, "/smallImageURL"));
        result.published_date = date(text(item, "/status_since"));
        let rank = number(item, "/rank").unwrap_or_default();
        let episodes = number(item, "/episode_count").unwrap_or_default();
        result.metadata = Some(vec![
            ("rank".into(), rank.to_string()),
            ("episodes".into(), episodes.to_string()),
        ]);
        results.push(result);
    }
    Ok(results)
}

// podchaser (podcasts)

pub(super) fn podchaser_request(ctx: &SearchContext) -> Request {
    let args = [
        ("filters[term]", ctx.query.clone()),
        ("limit", "25".into()),
        ("offset", ((ctx.pageno - 1) * 25).to_string()),
        ("sort_direction", "desc".into()),
        ("sort_order", "SORT_ORDER_RELEVANCE".into()),
    ];
    Request {
        url: format!("https://api.podchaser.com/podcasts?{}", urlencode(&args)),
        headers: vec![("Accept", "application/prs.podchaser.v2+json".into())],
        body: None,
    }
}

pub(super) fn podchaser(body: &str) -> EngineResult<Vec<SearchResult>> {
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/entities") {
        let mut result = track(
            text(item, "/feed_url"),
            &text(item, "/title"),
            &text(item, "/description"),
            None,
        );
        result.thumbnail = date(text(item, "/image_url"));
        result.published_date = date(text(item, "/created_at"));
        let episodes = number(item, "/number_of_episodes").unwrap_or_default();
        let mut metadata = vec![("episodes".to_string(), episodes.to_string())];
        let categories: Vec<String> = array(item, "/categories")
            .iter()
            .map(|category| text(category, "/text"))
            .collect();
        if !categories.is_empty() {
            metadata.push(("categories".into(), categories.join(", ")));
        }
        result.metadata = Some(metadata);
        results.push(result);
    }
    Ok(results)
}

// yandex_music

pub(super) fn yandex_music_request(ctx: &SearchContext) -> Request {
    let args = [
        ("text", ctx.query.clone()),
        ("page", (ctx.pageno - 1).to_string()),
    ];
    Request::get(format!(
        "https://music.yandex.ru/handlers/music-search.jsx?{}",
        urlencode(&args)
    ))
}

pub(super) fn yandex_music(body: &str) -> EngineResult<Vec<SearchResult>> {
    if body.contains("showcaptcha") || body.contains("SmartCaptcha") {
        return Err(EngineError::Captcha);
    }
    let data = json(body)?;
    let mut results = Vec::new();
    for item in array(&data, "/tracks/items") {
        if text(item, "/type") != "music" {
            continue;
        }
        let (track_id, album_id) = (id(item, "/id"), id(item, "/albums/0/id"));
        let title = text(item, "/title");
        let content = format!(
            "[{}] {} - {title}",
            text(item, "/albums/0/title"),
            text(item, "/artists/0/name")
        );
        let url = "https://music.yandex.ru";
        results.push(track(
            format!("{url}/album/{album_id}/track/{track_id}"),
            &title,
            &content,
            Some(format!("{url}/iframe/track/{track_id}/{album_id}")),
        ));
    }
    Ok(results)
}
