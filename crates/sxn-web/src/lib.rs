//! The HTTP layer of searxng-rs.

pub mod answerers;
pub mod autocomplete;
pub mod botdetection;
pub mod clicks;
pub mod favicons;
pub mod format;
pub mod i18n;
pub mod limiter;
pub mod plugins;
pub mod ranking;
pub mod routes;
pub mod search;
pub mod state;

use tera::Tera;

pub use routes::router;
pub use search::{SearchOutcome, SearchRequest, SearchService};
pub use state::{AppState, EngineStats, SharedState, Stats};

/// Build the template engine with the embedded templates.
pub fn build_templates() -> anyhow::Result<Tera> {
    macro_rules! templates {
        ($($name:literal),* $(,)?) => {
            [$(($name, include_str!(concat!("../templates/", $name)))),*]
        };
    }
    let mut tera = Tera::default();
    // first: the templates that import them are checked when they are added
    tera.add_raw_template(
        "partials/macros.html",
        include_str!("../templates/partials/macros.html"),
    )?;
    tera.add_raw_template("base.html", include_str!("../templates/base.html"))?;
    tera.add_raw_template("index.html", include_str!("../templates/index.html"))?;
    tera.add_raw_template("results.html", include_str!("../templates/results.html"))?;
    tera.add_raw_template(
        "preferences.html",
        include_str!("../templates/preferences.html"),
    )?;
    tera.add_raw_template("stats.html", include_str!("../templates/stats.html"))?;
    tera.add_raw_template(
        "stats_errors.html",
        include_str!("../templates/stats_errors.html"),
    )?;
    tera.add_raw_template(
        "instances.html",
        include_str!("../templates/instances.html"),
    )?;
    tera.add_raw_template(
        "info/search-syntax.html",
        include_str!("../templates/info/search-syntax.html"),
    )?;
    // the translated texts of the search syntax (`routes::info_page`)
    tera.add_raw_templates(templates![
        "info/search-syntax.de.html",
        "info/search-syntax.fa-IR.html",
        "info/search-syntax.fr.html",
        "info/search-syntax.id.html",
        "info/search-syntax.it.html",
    ])?;
    tera.add_raw_template("error.html", include_str!("../templates/error.html"))?;
    tera.add_raw_template("limited.html", include_str!("../templates/limited.html"))?;
    // named .xml: the names that Tera escapes
    tera.add_raw_template("rss.xsl.xml", include_str!("../templates/rss.xsl"))?;
    tera.add_raw_template(
        "partials/searchbar.html",
        include_str!("../templates/partials/searchbar.html"),
    )?;
    tera.add_raw_template(
        "partials/related.html",
        include_str!("../templates/partials/related.html"),
    )?;
    tera.add_raw_template(
        "partials/results_images.html",
        include_str!("../templates/partials/results_images.html"),
    )?;
    tera.add_raw_template(
        "partials/results_videos.html",
        include_str!("../templates/partials/results_videos.html"),
    )?;
    // one partial per result template and answer template, named like upstream's
    tera.add_raw_templates(templates![
        "result_templates/default.html",
        "result_templates/paper.html",
        "result_templates/map.html",
        "result_templates/packages.html",
        "result_templates/code.html",
        "result_templates/torrent.html",
        "result_templates/file.html",
        "result_templates/keyvalue.html",
        "result_templates/products.html",
        "answer/legacy.html",
        "answer/translations.html",
        "answer/weather.html",
    ])?;
    tera.register_filter("urlencode", url_encode_filter);
    tera.register_filter("host", host_filter);
    tera.register_filter("wikipedia_url", wikipedia_url_filter);
    tera.register_filter("prettypath", pretty_path_filter);
    tera.register_filter("shortdate", short_date_filter);
    tera.register_filter("humandate", human_date_filter);
    tera.register_filter("aspect", aspect_filter);
    tera.register_filter("category_label", category_label_filter);
    tera.register_filter("meta_label", meta_label_filter);
    tera.register_filter("engine_error", engine_error_filter);
    tera.register_function("t", i18n::t_function);
    tera.register_function("asset_version", asset_version_function);
    Ok(tera)
}

/// The static files the pages link with a cache key.
pub(crate) const STYLE_CSS: &str = include_str!("../static/style.css");
pub(crate) const APP_JS: &str = include_str!("../static/app.js");
pub(crate) const SW_JS: &str = include_str!("../static/sw.js");

/// The cache key of the static files: a hash of their content, so a deploy
/// that changes them is never answered from the browser's old copy.
pub fn asset_version() -> &'static str {
    static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (STYLE_CSS, APP_JS, SW_JS).hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    });
    &VERSION
}

/// Tera function `asset_version()`: see [`asset_version`].
fn asset_version_function(
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    Ok(asset_version().into())
}

/// The English label of a category tab: "social media" is "Social media",
/// "it" is "IT".
pub fn category_label(category: &str) -> String {
    match category {
        "it" => "IT".to_string(),
        "q&a" => "Q&A".to_string(),
        _ => {
            let mut chars = category.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

/// Tera filter: the label of a category in the language of the page
/// (upstream's msgid is the category, "social media"), else
/// [`category_label`].
fn category_label_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let category = value.as_str().unwrap_or("");
    // upstream's tab is "map"
    let msgid = if category == "maps" { "map" } else { category };
    let label = match i18n::lookup(i18n::current(), msgid) {
        Some(translated) => {
            let mut chars = translated.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
        None => category_label(category),
    };
    Ok(tera::Value::String(label))
}

/// Tera filter: the label of a result's metadata ("stars", "comments") in
/// the language of the page; upstream's msgids are "Views", but "comments".
fn meta_label_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let name = value.as_str().unwrap_or("");
    let locale = i18n::current();
    let label = i18n::lookup(locale, &category_label(name))
        .or_else(|| i18n::lookup(locale, name))
        .unwrap_or(name);
    Ok(label.into())
}

/// Tera filter: an engine error of the stats ("http error", "Suspended:
/// timeout") in the language of the page, through upstream's msgids ("HTTP
/// error"); the JSON keeps the ids.
fn engine_error_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let locale = i18n::current();
    let label = |id: &str| {
        let msgid = match id {
            "http error" => "HTTP error",
            "captcha" => "CAPTCHA",
            "parse error" => "parsing error",
            other => other,
        };
        i18n::tr(locale, msgid, msgid).to_string()
    };
    let error = value.as_str().unwrap_or("");
    let text = match error.strip_prefix("Suspended: ") {
        Some(reason) => format!(
            "{} ({})",
            i18n::tr(locale, "Suspended", "Suspended"),
            label(reason)
        ),
        None if error.is_empty() => String::new(),
        None => label(error),
    };
    Ok(tera::Value::String(text))
}

/// Tera filter that returns the host of an URL.
fn host_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let input = value.as_str().unwrap_or("");
    let host = url::Url::parse(input)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|host| host.to_string()))
        .unwrap_or_else(|| input.to_string());
    Ok(tera::Value::String(host))
}

/// Only article URLs on Wikipedia's domain are eligible for knowledge cards.
fn is_wikipedia_url(input: &str) -> bool {
    url::Url::parse(input).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url
                .domain()
                .is_some_and(|host| host == "wikipedia.org" || host.ends_with(".wikipedia.org"))
    })
}

fn wikipedia_url_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    Ok(tera::Value::Bool(is_wikipedia_url(
        value.as_str().unwrap_or(""),
    )))
}

/// Tera filter: the path of an URL as upstream's `pretty_url` shows it,
/// " › wiki › Rust" (decoded, without the query and the last slash).
fn pretty_path_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    Ok(tera::Value::String(pretty_path(
        value.as_str().unwrap_or(""),
    )))
}

/// See [`pretty_path_filter`].
pub fn pretty_path(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else {
        return String::new();
    };
    let path = parsed.path().trim_end_matches('/');
    percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .replace('/', " › ")
}

/// Tera filter: the aspect ratio of an image (width / height, kept between
/// 0.5 and 2.5, "1.333" when unknown) from its metadata (`width`, `height`)
/// or its resolution ("1920 x 1080"); a tile of the gallery grows with it.
fn aspect_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    Ok(tera::Value::String(format!("{:.3}", aspect(value))))
}

/// See [`aspect_filter`].
fn aspect(value: &tera::Value) -> f64 {
    let number = |text: &str| text.trim().parse::<f64>().ok();
    let (width, height) = match value {
        tera::Value::String(resolution) => {
            let mut parts = resolution.split(['x', 'X', '×']);
            (parts.next().and_then(number), parts.next().and_then(number))
        }
        tera::Value::Array(items) => {
            let field = |name: &str| {
                items.iter().find_map(|item| {
                    let pair = item.as_array()?;
                    (pair.first()?.as_str()? == name).then(|| number(pair.get(1)?.as_str()?))?
                })
            };
            (field("width"), field("height"))
        }
        _ => (None, None),
    };
    match (width, height) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => (w / h).clamp(0.5, 2.5),
        _ => 4.0 / 3.0,
    }
}

/// Tera filter: a date, or a date and its "HH:MM", in the notation of the
/// page's language; a value it cannot read stays as it is.
fn short_date_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let input = value.as_str().unwrap_or("");
    let (date, time) = input.split_once('T').unwrap_or((input, ""));
    let short = match jiff::civil::Date::strptime("%Y-%m-%d", date) {
        Ok(date) => {
            let day = i18n::format_day(date, i18n::current());
            format!("{day} {}", time.get(..5).unwrap_or(""))
        }
        Err(_) => input.to_string(),
    };
    Ok(tera::Value::String(short.trim_end().to_string()))
}

/// Tera filter: a date as "5 min ago", "3 h ago", "2 days ago" (under a
/// week) or "12 Mar 2026" in the language of the page; a value it cannot
/// read stays as it is, without its time.
fn human_date_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let input = value.as_str().unwrap_or("");
    Ok(tera::Value::String(human_date(
        input,
        jiff::Timestamp::now(),
        i18n::current(),
    )))
}

/// See [`human_date_filter`]: upstream's "{minutes} minute(s) ago" and
/// "{hours} hour(s), {minutes} minute(s) ago" where `locale` translates
/// them, miyami's short English otherwise; an older date is a day
/// ([`i18n::format_day`]).
pub fn human_date(input: &str, now: jiff::Timestamp, locale: &str) -> String {
    use jiff::{
        civil::{Date, DateTime},
        tz::TimeZone,
        Timestamp,
    };
    let english = i18n::catalog(locale).is_none();
    let day = |date: Date| i18n::format_day(date, locale);
    let input = input.trim();
    let naive = |format: &str| {
        DateTime::strptime(format, input.trim_end_matches(" UTC"))
            .ok()
            .and_then(|date| TimeZone::UTC.to_timestamp(date).ok())
    };
    let moment = input
        .parse::<Timestamp>()
        .ok()
        .or_else(|| {
            jiff::fmt::rfc2822::parse(input)
                .ok()
                .map(|date| date.timestamp())
        })
        .or_else(|| naive("%Y-%m-%d %H:%M:%S"))
        .or_else(|| naive("%Y-%m-%dT%H:%M:%S"))
        .or_else(|| naive("%Y-%m-%dT%H:%M:%S%.f"));
    let Some(moment) = moment else {
        // a day without a time is never "3 h ago"
        return match input
            .get(..10)
            .and_then(|day| Date::strptime("%Y-%m-%d", day).ok())
        {
            Some(date) => day(date),
            None => input.split('T').next().unwrap_or(input).to_string(),
        };
    };
    let age = now.duration_since(moment).as_secs();
    let days = age / 86_400;
    let date = TimeZone::UTC.to_datetime(moment).date();
    match age / 60 {
        minutes if minutes < 0 || days >= 7 => day(date),
        minutes if minutes < 60 => i18n::tr(locale, "{minutes} minute(s) ago", "{minutes} min ago")
            .replace("{minutes}", &minutes.max(1).to_string()),
        minutes if minutes < 24 * 60 => {
            match i18n::lookup(locale, "{hours} hour(s), {minutes} minute(s) ago") {
                Some(text) => text
                    .replace("{hours}", &(minutes / 60).to_string())
                    .replace("{minutes}", &(minutes % 60).to_string()),
                None => format!("{} h ago", minutes / 60),
            }
        }
        _ if !english => day(date),
        _ if days == 1 => "1 day ago".to_string(),
        _ => format!("{} days ago", days),
    }
}

/// Tera filter that percent-encodes a value.
fn url_encode_filter(
    value: &tera::Value,
    _args: &std::collections::HashMap<String, tera::Value>,
) -> tera::Result<tera::Value> {
    let input = value.as_str().unwrap_or("");
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    Ok(tera::Value::String(
        percent_encoding::utf8_percent_encode(input, SET).to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{aspect, category_label, engine_error_filter, human_date, pretty_path};

    #[test]
    fn category_labels_are_sentence_case() {
        assert_eq!(category_label("general"), "General");
        assert_eq!(category_label("social media"), "Social media");
        assert_eq!(category_label("it"), "IT");
        assert_eq!(category_label(""), "");
    }

    #[test]
    fn a_path_is_shown_like_upstream_pretty_url() {
        assert_eq!(
            pretty_path("https://en.wikipedia.org/wiki/Caf%C3%A9?x=1"),
            " › wiki › Café"
        );
        assert_eq!(pretty_path("https://rust-lang.org/"), "");
        assert_eq!(pretty_path("not a url"), "");
    }

    #[test]
    fn dates_are_relative_under_a_week() {
        let now = "2026-12-07T12:00:00Z".parse::<jiff::Timestamp>().unwrap();
        let human_date = |input: &str| human_date(input, now, "en");
        assert_eq!(human_date("2026-12-07T11:58:00Z"), "2 min ago");
        assert_eq!(human_date("2026-12-07T17:28:00+05:30"), "2 min ago");
        assert_eq!(human_date("2026-12-07T11:58:00.000000"), "2 min ago");
        assert_eq!(human_date("2026-12-07 08:30:00 UTC"), "3 h ago");
        assert_eq!(human_date("Sat, 05 Dec 2026 10:00:00 +0000"), "2 days ago");
        assert_eq!(human_date("2026-03-12T10:00:00"), "12 Mar 2026");
        // a day without a time, a future date, something else
        assert_eq!(human_date("2026-12-07"), "7 Dec 2026");
        assert_eq!(human_date("2027-01-01T00:00:00Z"), "1 Jan 2027");
        assert_eq!(human_date("March 2026"), "March 2026");
    }

    #[test]
    fn dates_follow_the_locale_of_the_page() {
        let now = "2026-12-07T12:00:00Z".parse::<jiff::Timestamp>().unwrap();
        // upstream's msgids, translated
        assert_eq!(
            human_date("2026-12-07T11:58:00Z", now, "de"),
            "vor 2 Minute(n)"
        );
        assert_eq!(
            human_date("2026-12-07 08:30:00 UTC", now, "de"),
            "vor 3 Stunde(n), 30 Minute(n)"
        );
        assert_eq!(human_date("2026-12-07T11:58:00Z", now, "ar"), "منذ 2 دقيقة");
        // no translated "days ago": the day
        assert_eq!(
            human_date("Sat, 05 Dec 2026 10:00:00 +0000", now, "de"),
            "05.12.2026"
        );
        assert_eq!(human_date("2026-03-12T10:00:00", now, "fr"), "12/03/2026");
        assert_eq!(human_date("2026-03-12", now, "zh-Hans-CN"), "2026年3月12日");
    }

    #[test]
    fn an_engine_error_is_shown_with_upstreams_msgid() {
        let label = |error: &str| {
            let value = engine_error_filter(&tera::Value::from(error), &Default::default());
            value.unwrap().as_str().unwrap().to_string()
        };
        assert_eq!(label("http error"), "HTTP error");
        assert_eq!(label("Suspended: captcha"), "Suspended (CAPTCHA)");
        assert_eq!(label("timeout"), "timeout");
        assert_eq!(label(""), "");
    }

    #[test]
    fn the_aspect_of_an_image_is_kept_in_a_range() {
        let json = |text: &str| serde_json::from_str::<tera::Value>(text).unwrap();
        assert_eq!(
            aspect(&json(r#"[["width","1600"],["height","900"]]"#)),
            1600.0 / 900.0
        );
        assert_eq!(aspect(&json(r#""1000 x 100""#)), 2.5);
        assert_eq!(aspect(&json(r#""100×1000""#)), 0.5);
        assert_eq!(aspect(&json("null")), 4.0 / 3.0);
    }
}
