//! The answers of the sites: upstream's `response()` of each module.

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use sxn_core::engine::{EngineError, EngineResult};
use sxn_core::model::{Image, ResultKind, SearchResult, Video};
use sxn_core::util::html_to_text;

use super::{
    qs, DEVICONS, FRINKIAC, ICONIFY, IMGUR, IPERNITY, LUCIDE, PEXELS, PINTEREST, PIXABAY, SELFHST,
    SHOPIFY, STOCKSNAP,
};
use crate::html;

/// An image result (upstream's `Image`).
#[derive(Default)]
struct Img {
    url: String,
    title: String,
    content: String,
    img_src: String,
    thumbnail: String,
    width: String,
    height: String,
    img_format: String,
    source: String,
    filesize: String,
    author: String,
    published: Option<String>,
}

impl Img {
    fn result(self) -> SearchResult {
        let mut result = SearchResult::new(self.url, self.title, self.content);
        result.category = "images".into();
        result.img_src = Some(self.img_src).filter(|url| !url.is_empty());
        result.thumbnail = Some(self.thumbnail).filter(|url| !url.is_empty());
        result.published_date = self.published;
        let mut metadata = Vec::new();
        let mut resolution = String::new();
        if !self.width.is_empty() && !self.height.is_empty() {
            resolution = format!("{}x{}", self.width, self.height);
            metadata.push(("width".to_string(), self.width));
            metadata.push(("height".to_string(), self.height));
        }
        result.metadata = Some(metadata).filter(|metadata| !metadata.is_empty());
        result.kind = ResultKind::Image(Image {
            resolution,
            img_format: self.img_format,
            source: self.source,
            filesize: self.filesize,
            author: self.author,
        });
        result
    }
}

pub(super) fn json(body: &str) -> EngineResult<Value> {
    serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))
}

/// A string or a number of a JSON answer as text ("" for anything else).
pub(super) fn str_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A protocol relative URL (`//host/path`) with https.
fn https(url: &str) -> String {
    match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    }
}

/// The words of the query (the icon sets that are searched locally).
fn query_parts(query: &str) -> Vec<String> {
    let query = query.to_lowercase();
    query
        .split(' ')
        .filter(|part| !part.is_empty())
        .map(String::from)
        .collect()
}

/// Python's `str.title()`.
fn title_case(text: &str) -> String {
    let mut title = String::with_capacity(text.len());
    let mut in_word = false;
    for c in text.chars() {
        if in_word {
            title.extend(c.to_lowercase());
        } else {
            title.extend(c.to_uppercase());
        }
        in_word = c.is_alphabetic();
    }
    title
}

/// A size in bytes for humans ("1.50 MB"), upstream's `humanize_bytes`.
fn humanize_bytes(size: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = size as f64;
    let mut unit = 0;
    while size > 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.2} {}", UNITS[unit])
}

/// A date of the site as `YYYY-MM-DDTHH:MM:SS` (the fraction and the zone
/// are left out).
fn iso_date(date: &str) -> Option<String> {
    let date = date.trim().replacen(' ', "T", 1);
    (date.len() >= 10).then(|| date.chars().take(19).collect())
}

pub(super) fn px500(data: &Value) -> Vec<SearchResult> {
    items(&data["data"]["searchResource"]["edges"])
        .iter()
        .map(|edge| {
            let node = &edge["node"];
            let urls: Vec<String> = ["size_600", "size_1024", "size_2048", "size_4k"]
                .iter()
                .map(|size| str_of(&node["urls"][size]))
                .filter(|url| !url.is_empty())
                .collect();
            Img {
                url: format!("https://500px.com/photo/{}", str_of(&node["id"])),
                thumbnail: urls.first().cloned().unwrap_or_default(),
                img_src: urls.last().cloned().unwrap_or_default(),
                title: str_of(&node["title"]),
                content: str_of(&node["description"]),
                author: str_of(&node["uploader"]["displayName"]),
                width: str_of(&node["width"]),
                height: str_of(&node["height"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn www1x(body: &str) -> Vec<SearchResult> {
    // the HTML of the results is the CDATA of `<data>`
    let data = body
        .split_once("<data>")
        .and_then(|(_, data)| data.split_once("</data>"))
        .map_or("", |(data, _)| data);
    let data = data
        .trim()
        .trim_start_matches("<![CDATA[")
        .trim_end_matches("]]>");
    let document = html::parse(data);
    html::select_all(&document, "a")
        .iter()
        .map(|link| {
            let thumbnail = html::select_first_in(link, "img")
                .and_then(|img| html::attr(&img, "src"))
                .unwrap_or_default();
            let thumbnail = html::absolute(
                "https://gallery.1x.com/",
                &thumbnail.replace("https://1x.com", ""),
            );
            // the links have no text: the title of a profile is its attribute
            let mut title = html::text(link);
            if title.is_empty() {
                title = html::attr(link, "title").unwrap_or_default();
            }
            Img {
                url: html::absolute(
                    "https://1x.com",
                    &html::attr(link, "href").unwrap_or_default(),
                ),
                title,
                img_src: thumbnail.clone(),
                thumbnail,
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn pexels(data: &Value) -> Vec<SearchResult> {
    items(&data["data"])
        .iter()
        .map(|item| {
            let attrs = &item["attributes"];
            Img {
                url: format!(
                    "{PEXELS}/photo/{}-{}/",
                    str_of(&attrs["slug"]),
                    str_of(&attrs["id"])
                ),
                title: str_of(&attrs["title"]),
                content: str_of(&attrs["description"]),
                thumbnail: str_of(&attrs["image"]["small"]),
                img_src: str_of(&attrs["image"]["download_link"]),
                width: str_of(&attrs["width"]),
                height: str_of(&attrs["height"]),
                author: str_of(&attrs["user"]["username"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn picjumbo(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    html::select_all(
        &document,
        "div[class*='photo_query'] > div[class*='photo_item']",
    )
    .iter()
    .map(|item| {
        let attr = |pattern: &str, name: &str| {
            html::select_first_in(item, pattern)
                .and_then(|element| html::attr(&element, name))
                .unwrap_or_default()
        };
        let thumbnail = attr("img[class*='image']", "src");
        // the largest image: the thumbnail with other parameters
        let img_src = match url::Url::parse(&thumbnail) {
            Ok(mut url) => {
                url.set_query(Some("w=10000&quality=100"));
                url.to_string()
            }
            Err(_) => thumbnail.clone(),
        };
        Img {
            url: attr("a[class*='image']", "href"),
            title: html::first_text_in(item, "h3").unwrap_or_default(),
            content: attr("meta[itemprop='keywords']", "content"),
            thumbnail,
            img_src,
            ..Default::default()
        }
        .result()
    })
    .collect()
}

pub(super) fn pinterest(data: &Value) -> Vec<SearchResult> {
    items(&data["resource_response"]["data"]["results"])
        .iter()
        .filter(|item| item["type"] != "story")
        .map(|item| {
            let original = &item["images"]["orig"];
            let mut title = [&item["title"], &item["grid_title"]]
                .iter()
                .map(|title| str_of(title))
                .find(|title| !title.is_empty())
                .unwrap_or_default();
            if title.chars().count() < 5 {
                title = match items(&item["pin_join"]["visual_annotation"]).first() {
                    Some(annotation) => str_of(annotation),
                    None => [&item["name"], &item["auto_alt_text"]]
                        .iter()
                        .map(|title| str_of(title))
                        .find(|title| !title.is_empty())
                        .unwrap_or_default(),
                };
            }
            let link = str_of(&item["link"]);
            let pinner = &item["pinner"];
            let username = str_of(&pinner["username"]);
            let author = match str_of(&pinner["full_name"]) {
                name if name.is_empty() => username,
                name => format!("{name} ({username})"),
            };
            Img {
                url: if link.is_empty() {
                    format!("{PINTEREST}/pin/{}/", str_of(&item["id"]))
                } else {
                    link
                },
                title,
                content: str_of(&item["rich_summary"]["display_description"]),
                img_src: str_of(&original["url"]),
                thumbnail: str_of(&item["images"]["236x"]["url"]),
                source: str_of(&item["rich_summary"]["site_name"]),
                width: str_of(&original["width"]),
                height: str_of(&original["height"]),
                author,
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn shopify_stock(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    html::select_all(&document, "div[class*='js-masonry-grid'] > div")
        .iter()
        .map(|item| {
            let href = html::select_first_in(item, "a[class*='photo-tile']")
                .and_then(|link| html::attr(&link, "href"))
                .unwrap_or_default();
            let url = format!("{SHOPIFY}{href}");
            // the full quality image: the photo page without its query
            let img_src = format!(
                "{}/download?quality=premium",
                url.split('?').next().unwrap_or_default()
            );
            Img {
                title: html::first_text_in(item, "p[class*='photo-tile__title']")
                    .unwrap_or_default(),
                thumbnail: html::select_first_in(item, "img[class*='photo-card__image']")
                    .and_then(|img| html::attr(&img, "src"))
                    .unwrap_or_default(),
                url,
                img_src,
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn stocksnap(data: &Value) -> Vec<SearchResult> {
    items(&data["results"])
        .iter()
        .map(|item| {
            let id = str_of(&item["img_id"]);
            let keyword = items(&item["keywords"])
                .first()
                .map(str_of)
                .unwrap_or_default();
            Img {
                title: str_of(&item["tags"]),
                url: format!("{STOCKSNAP}/photo/{keyword}-{id}"),
                thumbnail: format!("https://cdn.stocksnap.io/img-thumbs/280h/{id}.jpg"),
                img_src: format!("https://cdn.stocksnap.io/img-thumbs/960w/{id}.jpg"),
                img_format: "JPEG".into(),
                width: str_of(&item["img_width"]),
                height: str_of(&item["img_height"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

/// unsplash: the URL without the tracking parameter `ixid`.
fn clean_url(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_string();
    };
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, value)| key != "ixid" && !value.is_empty())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    if pairs.is_empty() {
        parsed.set_query(None);
    } else {
        parsed.query_pairs_mut().clear().extend_pairs(pairs);
    }
    parsed.to_string()
}

pub(super) fn unsplash(data: &Value) -> Vec<SearchResult> {
    items(&data["results"])
        .iter()
        .map(|item| {
            let title = str_of(&item["alt_description"]);
            Img {
                url: clean_url(&str_of(&item["links"]["html"])),
                thumbnail: clean_url(&str_of(&item["urls"]["thumb"])),
                img_src: clean_url(&str_of(&item["urls"]["regular"])),
                title: if title.is_empty() {
                    "unknown".into()
                } else {
                    title
                },
                content: str_of(&item["description"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn google_cse(body: &str, images: bool) -> EngineResult<Vec<SearchResult>> {
    // JSONP: `_({...});`
    let (Some(start), Some(end)) = (body.find('{'), body.rfind('}')) else {
        return Err(EngineError::Parse("no JSON in the answer".into()));
    };
    let data = json(body.get(start..=end).unwrap_or_default())?;
    if let Some(error) = data.get("error").filter(|error| !error.is_null()) {
        let message = match str_of(&error["message"]) {
            message if message.is_empty() => "unknown error".to_string(),
            message => message,
        };
        if error["code"] == 429 {
            return Err(EngineError::TooManyRequests);
        }
        return Err(EngineError::Other(format!("google cse: {message}")));
    }
    let mut results = Vec::new();
    for item in items(&data["results"]) {
        let title = str_of(&item["titleNoFormatting"]);
        let content = str_of(&item["contentNoFormatting"]);
        if images {
            results.push(
                Img {
                    url: str_of(&item["originalContextUrl"]),
                    title,
                    content,
                    img_src: str_of(&item["unescapedUrl"]),
                    thumbnail: str_of(&item["tbUrl"]),
                    width: str_of(&item["width"]),
                    height: str_of(&item["height"]),
                    img_format: str_of(&item["fileFormat"])
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                    ..Default::default()
                }
                .result(),
            );
            continue;
        }
        let url = str_of(&item["unescapedUrl"]);
        if url.is_empty() {
            continue;
        }
        let (date, content) = cse_snippet(&content);
        let mut result = SearchResult::new(url, title, content);
        result.category = "general".into();
        result.published_date = date;
        result.thumbnail =
            Some(str_of(&item["richSnippet"]["cseThumbnail"]["src"])).filter(|url| !url.is_empty());
        results.push(result);
    }
    Ok(results)
}

/// Google's snippet starts with the date of the page ("May 3, 1999 - ...")
/// and ends with an ellipsis: the date is the result's, the text the rest.
pub(crate) fn cse_snippet(content: &str) -> (Option<String>, String) {
    static DATED: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^([A-Z][a-z]{2} \d{1,2}, \d{4}) (?:-|\.\.\.|…) ").unwrap());
    let mut date = None;
    let mut text = content;
    if let Some(found) = DATED.captures(content) {
        date = jiff::civil::Date::strptime("%b %d, %Y", &found[1])
            .ok()
            .map(|day| day.strftime("%Y-%m-%d").to_string());
        text = &content[found[0].len()..];
    }
    let text = text.trim_end_matches(|c: char| c == '\u{200b}' || c.is_whitespace());
    let text = text
        .strip_suffix("...")
        .or_else(|| text.strip_suffix('…'))
        .unwrap_or(text);
    let text = text.trim_end_matches(|c: char| c == '\u{200b}' || c.is_whitespace());
    (date, text.to_string())
}

/// Javascript's `unescape` (`%uXXXX`, `%XX`).
fn ecma_unescape(text: &str) -> String {
    static ESCAPE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"%u([0-9A-Fa-f]{4})|%([0-9A-Fa-f]{2})").unwrap());
    ESCAPE
        .replace_all(text, |captures: &regex::Captures<'_>| {
            let hex = captures
                .get(1)
                .or(captures.get(2))
                .map_or("", |m| m.as_str());
            u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .map_or_else(|| captures[0].to_string(), String::from)
        })
        .into_owned()
}

pub(super) fn flickr(body: &str) -> Vec<SearchResult> {
    static MODEL_EXPORT: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"(?m)^\s*modelExport:\s*(\{.*\}),$").unwrap());
    const SIZES: [&str; 11] = ["o", "k", "h", "b", "c", "z", "m", "n", "t", "q", "s"];
    let Some(model) = MODEL_EXPORT
        .captures(body)
        .and_then(|captures| serde_json::from_str::<Value>(&captures[1]).ok())
    else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for index in items(&model["legend"]) {
        let path = items(index);
        if path.len() != 8 {
            continue;
        }
        let mut photo = &model["main"];
        for key in path {
            let key = str_of(key);
            photo = match photo {
                Value::Array(list) => key.parse::<usize>().ok().and_then(|i| list.get(i)),
                value => value.get(&key),
            }
            .unwrap_or(&Value::Null);
        }
        let sizes = &photo["sizes"]["data"];
        let Some(size) = SIZES
            .iter()
            .map(|size| &sizes[size]["data"])
            .find(|size| !size.is_null())
        else {
            continue;
        };
        let img_src = https(&str_of(&size["url"]));
        let thumbnail = ["n", "z"]
            .iter()
            .map(|size| str_of(&sizes[size]["data"]["url"]))
            .find(|url| !url.is_empty())
            .map_or_else(|| img_src.clone(), |url| https(&url));
        let owner = str_of(&photo["ownerNsid"]);
        let mut source = ecma_unescape(&str_of(&photo["username"]));
        if !source.is_empty() {
            source.push_str(" @ Flickr");
        }
        results.push(
            Img {
                url: if owner.is_empty() {
                    img_src.clone()
                } else {
                    format!(
                        "https://www.flickr.com/photos/{owner}/{}",
                        str_of(&photo["id"])
                    )
                },
                title: ecma_unescape(&str_of(&photo["title"])),
                content: html_to_text(&ecma_unescape(&str_of(&photo["description"]))),
                author: ecma_unescape(&str_of(&photo["realname"])),
                source,
                width: str_of(&size["width"]),
                height: str_of(&size["height"]),
                img_src,
                thumbnail,
                ..Default::default()
            }
            .result(),
        );
    }
    results
}

pub(super) fn artic(data: &Value) -> Vec<SearchResult> {
    items(&data["data"])
        .iter()
        .filter(|item| !str_of(&item["image_id"]).is_empty())
        .map(|item| {
            let field = |key: &str| str_of(&item[key]);
            let artists: Vec<String> = items(&item["artist_titles"]).iter().map(str_of).collect();
            Img {
                url: format!("https://artic.edu/artworks/{}", field("id")),
                title: format!(
                    "{} ({}) // {}",
                    field("title"),
                    field("date_display"),
                    field("artist_display")
                ),
                content: format!("{} // {}", field("medium_display"), field("dimensions")),
                author: artists.join(", "),
                img_src: format!(
                    "https://www.artic.edu/iiif/2/{}/full/843,/0/default.jpg",
                    field("image_id")
                ),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn artstation(data: &Value) -> Vec<SearchResult> {
    static TIMESTAMP: Lazy<Regex> = Lazy::new(|| Regex::new(r"/\d{6,}/").unwrap());
    items(&data["data"])
        .iter()
        .map(|item| {
            let thumbnail = str_of(&item["smaller_square_cover_url"]);
            let user = &item["user"];
            Img {
                title: str_of(&item["title"]),
                url: str_of(&item["url"]),
                author: format!(
                    "{} ({})",
                    str_of(&user["username"]),
                    str_of(&user["full_name"])
                ),
                img_src: TIMESTAMP
                    .replace_all(&thumbnail, "/")
                    .replace("smaller_square", "large"),
                thumbnail,
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn imgur(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    html::select_all(&document, "div[class*='cards'] > div[class*='post']")
        .iter()
        .filter_map(|post| {
            let img = html::select_first_in(post, "a > img")?;
            let thumbnail = html::attr(&img, "src").unwrap_or_default();
            if thumbnail.len() < 25 {
                return None;
            }
            let href = html::select_first_in(post, "a")
                .and_then(|link| html::attr(&link, "href"))
                .unwrap_or_default();
            Some(
                Img {
                    url: format!("{IMGUR}{href}"),
                    title: html::attr(&img, "alt").unwrap_or_default(),
                    img_src: https(&thumbnail.replace("b.", ".")),
                    thumbnail: https(&thumbnail),
                    ..Default::default()
                }
                .result(),
            )
        })
        .collect()
}

pub(super) fn ipernity(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    let images = html::select_all(&document, "a[href^='/doc'] img");
    let mut results = Vec::new();
    for script in html::select_all(&document, "script[type='text/javascript']") {
        // `Data["doc"][123] = {...};`
        let text: String = script.text().collect();
        let Some(info) = text
            .split_once("] = ")
            .and_then(|(_, rest)| rest.split_once("};"))
            .and_then(|(info, _)| serde_json::from_str::<Value>(&format!("{info}}}")).ok())
        else {
            continue;
        };
        if str_of(&info["mediakey"]).is_empty() {
            continue;
        }
        let Some(image) = images.get(results.len()) else {
            break;
        };
        let thumbnail = html::attr(image, "src").unwrap_or_default();
        results.push(
            Img {
                url: format!(
                    "{IPERNITY}/doc/{}/{}",
                    str_of(&info["user_id"]),
                    str_of(&info["doc_id"])
                ),
                title: str_of(&info["title"]),
                content: html_to_text(&str_of(&info["content"])),
                width: str_of(&info["width"]),
                height: str_of(&info["height"]),
                published: str_of(&info["posted_at"])
                    .parse::<i64>()
                    .ok()
                    .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
                    .map(|date| date.strftime("%Y-%m-%dT%H:%M:%S").to_string()),
                img_src: thumbnail.replace("240.jpg", "640.jpg"),
                thumbnail,
                ..Default::default()
            }
            .result(),
        );
    }
    results
}

pub(super) fn giphy(data: &Value) -> Vec<SearchResult> {
    items(&data["data"])
        .iter()
        .map(|item| {
            let images = &item["images"];
            let original = &images["original"];
            let thumbnail = [
                "downsized",
                "downsized_medium",
                "downsized_small",
                "downsized_large",
            ]
            .iter()
            .map(|size| str_of(&images[size]["url"]))
            .find(|url| !url.is_empty())
            .unwrap_or_else(|| str_of(&original["url"]));
            let tags: Vec<String> = items(&item["tags"]).iter().map(str_of).collect();
            Img {
                title: str_of(&item["title"]),
                content: tags.join(", "),
                url: str_of(&item["url"]),
                thumbnail,
                img_src: str_of(&original["url"]),
                width: str_of(&original["width"]),
                height: str_of(&original["height"]),
                img_format: "GIF".into(),
                author: str_of(&item["username"]),
                filesize: str_of(&original["size"])
                    .parse()
                    .map(humanize_bytes)
                    .unwrap_or_default(),
                source: str_of(&item["source_tld"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn pixabay(data: &Value) -> Vec<SearchResult> {
    let mut results = Vec::new();
    for item in items(&data["page"]["results"]) {
        let url = format!("{PIXABAY}{}", str_of(&item["href"]));
        let title = str_of(&item["name"]);
        let content = str_of(&item["description"]);
        let sources = &item["sources"];
        match item["mediaType"].as_str() {
            Some("photo" | "illustration" | "vector") => {
                // upstream takes the last source: now a relative download link
                let urls: Vec<String> = sources
                    .as_object()
                    .map(|sources| sources.values().map(str_of).collect())
                    .unwrap_or_default();
                let thumbnail = urls.first().cloned().unwrap_or_default();
                let img_src = urls
                    .iter()
                    .rev()
                    .find(|url| url.starts_with("http"))
                    .cloned()
                    .unwrap_or_else(|| thumbnail.clone());
                results.push(
                    Img {
                        url,
                        title,
                        content,
                        thumbnail,
                        img_src,
                        width: str_of(&item["width"]),
                        height: str_of(&item["height"]),
                        ..Default::default()
                    }
                    .result(),
                );
            }
            Some("video") => {
                let mut result = SearchResult::new(url, title, content);
                result.category = "videos".into();
                result.thumbnail = Some(str_of(&sources["thumbnail"])).filter(|u| !u.is_empty());
                result.iframe_src = Some(str_of(&sources["embed"])).filter(|u| !u.is_empty());
                result.published_date = iso_date(&str_of(&item["uploadDate"]));
                let seconds = item["duration"].as_u64().unwrap_or_default();
                result.kind = ResultKind::Video(Video {
                    length: format!("{}:{:02}", seconds / 60, seconds % 60),
                    ..Default::default()
                });
                results.push(result);
            }
            _ => {}
        }
    }
    results
}

pub(super) fn findthatmeme(data: &Value) -> Vec<SearchResult> {
    const S3: &str = "https://s3.thehackerblog.com/findthatmeme/";
    items(data)
        .iter()
        .map(|item| {
            let img_src = if item["type"] == "IMAGE" {
                format!("{S3}{}", str_of(&item["image_path"]))
            } else {
                format!("{S3}thumb/{}", str_of(&item["thumbnail"]))
            };
            Img {
                url: str_of(&item["source_page_url"]),
                title: str_of(&item["source_site"]),
                img_src,
                filesize: item["meme_file_size"]
                    .as_u64()
                    .map(humanize_bytes)
                    .unwrap_or_default(),
                published: str_of(&item["updated_at"])
                    .split('T')
                    .next()
                    .filter(|date| !date.is_empty())
                    .map(String::from),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn frinkiac(data: &Value) -> Vec<SearchResult> {
    items(data)
        .iter()
        .map(|item| {
            let episode = str_of(&item["Episode"]);
            let timestamp = str_of(&item["Timestamp"]);
            Img {
                url: format!(
                    "{FRINKIAC}?{}",
                    qs(&[("p", "caption"), ("e", &episode), ("t", &timestamp)])
                ),
                thumbnail: format!("{FRINKIAC}img/{episode}/{timestamp}/medium.jpg"),
                img_src: format!("{FRINKIAC}img/{episode}/{timestamp}.jpg"),
                title: episode,
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn flaticon(data: &Value) -> Vec<SearchResult> {
    let fix = |value: &Value| str_of(value).replace(r"\/", "/");
    items(&data["items"])
        .iter()
        .map(|item| {
            let tags: Vec<String> = items(&item["tags"])
                .iter()
                .map(|tag| str_of(&tag["tag"]))
                .filter(|tag| !tag.is_empty())
                .collect();
            Img {
                title: str_of(&item["name"]),
                content: tags.join(", "),
                url: fix(&item["slug"]),
                thumbnail: fix(&item["png"]),
                img_src: fix(&item["png512"]),
                img_format: "PNG".into(),
                author: str_of(&item["team_name"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn iconify(data: &Value) -> Vec<SearchResult> {
    items(&data["icons"])
        .iter()
        .filter_map(|icon| {
            let icon = str_of(icon);
            let (set, name) = icon.split_once(':')?;
            let url = format!("{ICONIFY}/{set}/{name}.svg");
            Some(
                Img {
                    title: name.to_string(),
                    img_src: url.clone(),
                    url,
                    ..Default::default()
                }
                .result(),
            )
        })
        .collect()
}

pub(super) fn lucide(data: &Value, query: &str) -> Vec<SearchResult> {
    let parts = query_parts(query);
    let Some(icons) = data.as_object() else {
        return Vec::new();
    };
    icons
        .iter()
        .filter_map(|(name, tags)| {
            let tags: Vec<String> = items(tags).iter().map(str_of).collect();
            let matches = parts
                .iter()
                .any(|part| name.contains(part) || tags.iter().any(|tag| tag.contains(part)));
            let url = format!("{LUCIDE}/icons/{name}.svg");
            matches.then(|| {
                Img {
                    title: name.clone(),
                    content: tags.join(", "),
                    img_src: url.clone(),
                    url,
                    img_format: "SVG".into(),
                    ..Default::default()
                }
                .result()
            })
        })
        .collect()
}

pub(super) fn material_icons(data: &Value, query: &str) -> Vec<SearchResult> {
    static FILLED: Lazy<Regex> = Lazy::new(|| Regex::new(r"(fill)(ed)?").unwrap());
    let query = query.to_lowercase();
    let outlined = !FILLED.is_match(&query);
    let query = FILLED.replace_all(&query, "").trim().to_string();
    let (svg_type, fill) = if outlined {
        ("default", 0)
    } else {
        ("fill1", 1)
    };
    let parts: Vec<&str> = query.split(' ').collect();
    items(&data["icons"])
        .iter()
        .filter_map(|icon| {
            let name = str_of(&icon["name"]);
            let tags: Vec<String> = items(&icon["tags"]).iter().map(str_of).collect();
            let categories: Vec<String> = items(&icon["categories"]).iter().map(str_of).collect();
            let matches = parts.iter().any(|part| {
                name.contains(part)
                    || tags.iter().any(|tag| tag == part)
                    || categories.iter().any(|category| category == part)
            });
            if !matches {
                return None;
            }
            let tags: Vec<String> = tags.iter().map(|tag| title_case(tag)).collect();
            let categories: Vec<String> = categories.iter().map(|c| title_case(c)).collect();
            Some(
                Img {
                    url: format!(
                        "https://fonts.google.com/icons?icon.query={name}&selected=Material+Symbols+Outlined:{name}:FILL@0{fill};wght@400;GRAD@0;opsz@24"
                    ),
                    img_src: format!(
                        "https://fonts.gstatic.com/s/i/short-term/release/materialsymbolsoutlined/{name}/{svg_type}/24px.svg"
                    ),
                    title: title_case(&name.replace('_', "")),
                    content: format!("{} / {}", tags.join(", "), categories.join(", ")),
                    ..Default::default()
                }
                .result(),
            )
        })
        .collect()
}

pub(super) fn uxwing(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    html::select_all(&document, "article[id^='post']")
        .iter()
        .map(|article| {
            let class = html::attr(article, "class").unwrap_or_default();
            let tags: Vec<String> = class
                .split(' ')
                .filter_map(|class| {
                    let tag = class
                        .strip_prefix("category")
                        .or_else(|| class.strip_prefix("tag"))?;
                    Some(title_case(tag.replace('-', " ").trim()))
                })
                .collect();
            let img = html::select_first_in(article, "img");
            let img_attr = |name: &str| {
                img.as_ref()
                    .and_then(|img| html::attr(img, name))
                    .unwrap_or_default()
            };
            Img {
                url: html::select_first_in(article, "a")
                    .and_then(|link| html::attr(&link, "href"))
                    .unwrap_or_default(),
                img_src: img_attr("src"),
                title: img_attr("alt"),
                content: tags.join(", "),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn selfhst(data: &Value, query: &str) -> Vec<SearchResult> {
    let parts = query_parts(query);
    items(data)
        .iter()
        .filter_map(|item| {
            let reference = str_of(&item["Reference"]);
            let keyword = reference.to_lowercase();
            if !parts.iter().any(|part| keyword.contains(part)) {
                return None;
            }
            let format = ["SVG", "PNG", "WebP"]
                .iter()
                .find(|format| item[**format] == "Yes")?
                .to_lowercase();
            let url = format!("{SELFHST}/{format}/{reference}.{format}");
            Some(
                Img {
                    title: str_of(&item["Name"]),
                    img_src: url.clone(),
                    url,
                    img_format: format,
                    published: iso_date(&str_of(&item["CreatedAt"])),
                    ..Default::default()
                }
                .result(),
            )
        })
        .collect()
}

pub(super) fn devicons(data: &Value, query: &str) -> Vec<SearchResult> {
    let parts = query_parts(query);
    let mut results = Vec::new();
    for icon in items(data) {
        let name = str_of(&icon["name"]);
        let words: Vec<String> = items(&icon["altnames"])
            .iter()
            .chain(items(&icon["tags"]))
            .map(str_of)
            .collect();
        let matches = parts
            .iter()
            .any(|part| name.contains(part) || words.iter().any(|word| word.contains(part)));
        if !matches {
            continue;
        }
        for version in items(&icon["versions"]["svg"]) {
            let url = format!("{DEVICONS}/icons/{name}/{name}-{}.svg", str_of(version));
            results.push(
                Img {
                    title: name.clone(),
                    content: format!("Base color: {}", str_of(&icon["color"])),
                    img_src: url.clone(),
                    url,
                    img_format: "SVG".into(),
                    ..Default::default()
                }
                .result(),
            );
        }
    }
    results
}

pub(super) fn magnific(data: &Value) -> Vec<SearchResult> {
    items(&data["items"])
        .iter()
        .map(|item| {
            let preview = &item["preview"];
            Img {
                title: str_of(&item["name"]),
                url: str_of(&item["url"]),
                thumbnail: str_of(&preview["url"]),
                img_src: str_of(&preview["url"]),
                width: str_of(&preview["width"]),
                height: str_of(&preview["height"]),
                ..Default::default()
            }
            .result()
        })
        .collect()
}

pub(super) fn emojipedia(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    html::select_all(&document, "div[class^='EmojisList'] > a")
        .iter()
        .map(|link| {
            let href = html::attr(link, "href").unwrap_or_default();
            let mut result = SearchResult::new(
                format!("https://emojipedia.org{href}"),
                html::text(link),
                "",
            );
            result.category = "general".into();
            result
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::cse_snippet;

    #[test]
    fn a_cse_snippet_gives_its_date_to_the_result() {
        assert_eq!(
            cse_snippet("May 3, 1999 - Nikola Tesla was an inventor ..."),
            (
                Some("1999-05-03".to_string()),
                "Nikola Tesla was an inventor".to_string()
            )
        );
        assert_eq!(
            cse_snippet("Rust is fast.\u{200b}..."),
            (None, "Rust is fast.".to_string())
        );
        assert_eq!(cse_snippet("May the force"), (None, "May the force".into()));
    }
}
