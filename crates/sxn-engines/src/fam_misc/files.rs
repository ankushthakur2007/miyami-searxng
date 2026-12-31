//! Anna's Archive (upstream `annas_archive.py`: books and documents of the
//! paper template) and findfiles (`findfiles.py`: files, images, videos
//! and audio of findfiles.net).

use sxn_core::engine::SearchContext;
use sxn_core::model::{File, Image, Paper, ResultKind, SafeSearch, SearchResult, Video};

use super::{select, select_first, select_text, urlencode, MiscEngine, Request};
use crate::xpath::{self, node_text};

// anna's archive

/// The value of the search form field `key` the traits know (`content`,
/// `ext`, `sort`): those of `annas archive`, whatever the engine is called
/// (upstream `setup()`).
fn annas_values(key: &str) -> Vec<&'static str> {
    let values = crate::traits::ENGINE_TRAITS
        .get("annas archive")
        .and_then(|traits| traits.custom.get(key))
        .and_then(|v| v.as_array());
    let values = values
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str());
    values.collect()
}

/// Upstream `setup()`: the content, sort and file type settings are values
/// of Anna's search form.
pub(super) fn check_annas_archive(engine: &MiscEngine) -> Result<(), String> {
    for (setting, field) in [
        ("aa_content", "content"),
        ("aa_sort", "sort"),
        ("aa_ext", "ext"),
    ] {
        let value = engine.setting(setting, "");
        if !value.is_empty() && !annas_values(field).contains(&value.as_str()) {
            return Err(format!("invalid setting {field}: {value}"));
        }
    }
    Ok(())
}

pub(super) fn annas_archive_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let traits = &engine.base.traits;
    let language = traits.get_language(ctx.searxng_locale(), traits.all_locale.as_deref());
    let args = [
        ("lang", language.unwrap_or_default()),
        ("content", engine.setting("aa_content", "")),
        ("ext", engine.setting("aa_ext", "")),
        ("sort", engine.setting("aa_sort", "")),
        ("q", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
    ];
    // the empty values are left out
    let args: Vec<(&str, String)> = args.into_iter().filter(|(_, v)| !v.is_empty()).collect();
    let base_url = engine.base_url("");
    Request::get(format!("{base_url}/search?{}", urlencode(&args)))
}

pub(super) fn annas_archive(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let base_url = engine.base_url("");
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let items =
        "//main//div[contains(@class, 'js-aarecord-list-outer')]/div[contains(@class, 'flex')]";
    let mut results = Vec::new();
    for item in select(root, items) {
        // the first link is the page of the record, the title is the
        // `js-vim-focus` link
        let href = select_first(item, "./a/@href");
        let title = select_text(item, ".//a[contains(@class, 'js-vim-focus')]");
        if href.is_empty() || title.is_empty() {
            continue;
        }
        let content = ".//div[@class='relative']/div[contains(@class, 'line-clamp')]";
        let mut result = SearchResult::new(
            format!("{base_url}{href}"),
            title,
            select_first(item, content),
        );
        let thumbnail = select_first(item, ".//img/@src");
        result.thumbnail = Some(thumbnail).filter(|src| !src.is_empty());
        // the author and the publisher are the links with their icon
        let link = |icon: &str| {
            let span = format!(".//span[contains(@class, 'icon-[mdi--{icon}]')]");
            select_first(item, &format!(".//a[{span}]"))
        };
        let tags = select_first(item, ".//div[contains(@class, 'font-semibold')]");
        let tags = tags.split("Save").next().unwrap_or_default().split('·');
        let author = link("user-edit");
        result.kind = ResultKind::Paper(Paper {
            authors: [author].into_iter().filter(|a| !a.is_empty()).collect(),
            publisher: link("company"),
            tags: tags
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(String::from)
                .collect(),
            ..Default::default()
        });
        results.push(result);
    }
    results
}

// findfiles

/// The categories of findfiles.net.
const FINDFILES_CATEGORIES: [&str; 6] = ["all", "document", "text", "image", "audio", "video"];

pub(super) fn check_findfiles(engine: &MiscEngine) -> Result<(), String> {
    let category = engine.setting("findfiles_categ", "all");
    if FINDFILES_CATEGORIES.contains(&category.as_str()) {
        Ok(())
    } else {
        Err(format!("invalid category: {category}"))
    }
}

pub(super) fn findfiles_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let contentguard = match ctx.safesearch {
        SafeSearch::Off => "contentguard.off",
        SafeSearch::Moderate => "contentguard.moderate",
        SafeSearch::Strict => "contentguard.strict",
    };
    let args = [
        ("query", ctx.query.clone()),
        ("contentguard", contentguard.to_string()),
        ("page", ctx.pageno.to_string()),
    ];
    let category = engine.setting("findfiles_categ", "all");
    Request::get(format!(
        "https://findfiles.net/en/serp/{category}/?{}",
        urlencode(&args)
    ))
}

pub(super) fn findfiles(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let package = xpath::parse_html(body);
    let root = xpath::html_element(package.as_document());
    let mut results = Vec::new();
    match engine.setting("findfiles_categ", "all").as_str() {
        "image" => {
            let items =
                "//div[contains(@class, 'image-mosaic')]/div[contains(@class, 'image-item')]";
            for item in select(root, items) {
                let mut result = SearchResult::new(
                    select_text(item, ".//figcaption/a/@href"),
                    select_text(item, ".//figcaption/a"),
                    "",
                );
                let thumbnail = select_text(item, ".//img/@src");
                result.thumbnail = Some(thumbnail).filter(|src| !src.is_empty());
                result.kind = ResultKind::Image(Image::default());
                results.push(result);
            }
        }
        "video" => {
            let items =
                "//div[contains(@class, 'video-mosaic')]/div[contains(@class, 'video-item')]";
            for item in select(root, items) {
                let video = select_text(item, ".//video/@src");
                let title = select_text(item, ".//div[contains(@class, 'caption')]/span");
                let mut result = SearchResult::new(video.clone(), title, "");
                result.iframe_src = Some(video).filter(|src| !src.is_empty());
                result.kind = ResultKind::Video(Video::default());
                results.push(result);
            }
        }
        _ => {
            for item in select(root, "//ol/li[contains(@class, 'result-item')]/article") {
                let path = select_text(item, ".//h3");
                let filename = path.rsplit('/').next().unwrap_or_default().to_string();
                let spans = select(item, "./div/span");
                let content: Vec<String> = spans.iter().map(node_text).collect();
                let url = select_text(item, ".//h3/a/@href");
                let mut result = SearchResult::new(url, filename.clone(), content.join(" "));
                result.kind = ResultKind::File(File {
                    filename,
                    size: select_text(item, "(.//span[@id])[1]"),
                    embedded: select_text(item, ".//audio/@src"),
                    ..Default::default()
                });
                results.push(result);
            }
        }
    }
    results
}
