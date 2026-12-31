//! The engines of the family "av": audio and video (music, videos, radio, podcasts, lyrics).
//!
//! Contract with [`crate::registry`] (the registry is not edited to add an
//! engine of this family):
//!
//! - [`build`] gets the upstream module name (`engine:` of the settings)
//!   and the settings of the engine; it returns `None` when this family does
//!   not implement the module, else the engine (or why the settings are
//!   wrong).  The module parameters (`ddg_category`, `wc_search_type`,
//!   ...) are read from `settings.extra` (`crate::json_engine::setting`).
//!   A module that the built-in engines implement only with some parameters
//!   (`brave` with `brave_category: search`) reaches this family with the
//!   other parameters.
//! - [`capabilities`]: what the module supports (upstream's module
//!   attributes `paging`, `max_page`, `time_range_support`,
//!   `safesearch`, `send_accept_language_header`); the settings override
//!   it.  `None`: the defaults (`Capabilities::default()`).
//! - [`categories`]: the module's `categories` attribute, used when the
//!   settings name none (upstream's settings.yml mostly does not).
//!   `None`: `["general"]`.
//!
//! The registry asks the families in the order av, images, social, misc.
//!
//! Every module is one [`AvEngine`]: [`AvEngine::request`] builds the request
//! like the upstream module's `request()`, [`AvEngine::parse`] reads the
//! answer like its `response()`.  The video modules are in `video.rs`, the
//! audio modules in `music.rs`.

mod music;
mod video;

pub use music::soundcloud_client_id_of;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::Value;
use sxn_core::engine::{
    Capabilities, Engine, EngineError, EngineResponse, EngineResult, SearchContext,
};
use sxn_core::model::{ResultKind, SearchResult, Video};
use sxn_core::settings::EngineSettings;

use crate::general::Base;

/// The upstream modules of this family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Module {
    BingVideos,
    GoogleVideos,
    Dailymotion,
    Vimeo,
    Peertube,
    Sepiasearch,
    Odysee,
    Rumble,
    Bitchute,
    CccMedia,
    Bilibili,
    Niconico,
    Acfun,
    Iqiyi,
    Mediathekviewweb,
    Ina,
    Bandcamp,
    Genius,
    Mixcloud,
    Soundcloud,
    RadioBrowser,
    Deezer,
    Fyyd,
    Podchaser,
    YandexMusic,
}

/// The upstream module names.
const MODULES: &[(&str, Module)] = &[
    ("bing_videos", Module::BingVideos),
    ("google_videos", Module::GoogleVideos),
    ("dailymotion", Module::Dailymotion),
    ("vimeo", Module::Vimeo),
    ("peertube", Module::Peertube),
    ("sepiasearch", Module::Sepiasearch),
    ("odysee", Module::Odysee),
    ("rumble", Module::Rumble),
    ("bitchute", Module::Bitchute),
    ("ccc_media", Module::CccMedia),
    ("bilibili", Module::Bilibili),
    ("niconico", Module::Niconico),
    ("acfun", Module::Acfun),
    ("iqiyi", Module::Iqiyi),
    ("mediathekviewweb", Module::Mediathekviewweb),
    ("ina", Module::Ina),
    ("bandcamp", Module::Bandcamp),
    ("genius", Module::Genius),
    ("mixcloud", Module::Mixcloud),
    ("soundcloud", Module::Soundcloud),
    ("radio_browser", Module::RadioBrowser),
    ("deezer", Module::Deezer),
    ("fyyd", Module::Fyyd),
    ("podchaser", Module::Podchaser),
    ("yandex_music", Module::YandexMusic),
];

impl Module {
    fn of(engine_type: &str) -> Option<Self> {
        let mut modules = MODULES.iter();
        modules
            .find(|(name, _)| *name == engine_type)
            .map(|(_, module)| *module)
    }

    fn name(self) -> &'static str {
        let mut modules = MODULES.iter();
        modules
            .find(|(_, module)| *module == self)
            .map_or("", |m| m.0)
    }

    fn categories(self) -> &'static [&'static str] {
        use Module::*;
        match self {
            BingVideos | GoogleVideos => &["videos", "web"],
            Bandcamp | Mixcloud | Soundcloud | Deezer | YandexMusic => &["music"],
            Genius => &["music", "lyrics"],
            RadioBrowser => &["music", "radio"],
            // upstream: no category of their own (`other`)
            Fyyd | Podchaser => &[],
            _ => &["videos"],
        }
    }
}

/// The upstream modules of this family (the fixture coverage guard).
pub(crate) fn modules() -> impl Iterator<Item = &'static str> {
    MODULES.iter().map(|(name, _)| *name)
}

/// The engine of an upstream module of this family (`None`: not this family).
pub(crate) fn build(
    engine_type: &str,
    settings: &EngineSettings,
) -> Option<Result<Arc<dyn Engine>, String>> {
    let engine = AvEngine::new(engine_type, settings.clone())?;
    Some(Ok(Arc::new(engine)))
}

/// What the module supports (`None`: not this family, or the defaults).
pub(crate) fn capabilities(engine_type: &str) -> Option<Capabilities> {
    use Module::*;
    let module = Module::of(engine_type)?;
    let (time_range_support, safesearch, max_page) = match module {
        BingVideos | Dailymotion | Peertube | Sepiasearch => (true, true, 0),
        GoogleVideos => (true, true, 50),
        Odysee | Bilibili | Niconico | Iqiyi => (true, false, 0),
        _ => (false, false, 0),
    };
    Some(Capabilities {
        // every module of the family pages
        paging: true,
        max_page,
        safesearch,
        time_range_support,
        // upstream's google engines drop the header (`google_request`)
        send_accept_language_header: module != GoogleVideos,
    })
}

/// The default categories of the module (`None`: not this family).
pub(crate) fn categories(engine_type: &str) -> Option<&'static [&'static str]> {
    Module::of(engine_type).map(Module::categories)
}

/// A request of an engine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    /// The body of a POST request (`None`: a GET request).
    pub body: Option<String>,
}

impl Request {
    fn get(url: String) -> Self {
        Self {
            url,
            ..Default::default()
        }
    }
}

/// An engine of the family (one upstream module).
pub struct AvEngine {
    base: Base,
    module: Module,
    /// What a module fetches before its search (vimeo's JWT, soundcloud's
    /// client id, the radio browser server) and when it was fetched.
    token: Mutex<Option<(Instant, String)>>,
}

impl AvEngine {
    /// The engine of an upstream module (`None`: not a module of this family).
    pub fn new(engine_type: &str, settings: EngineSettings) -> Option<Self> {
        Some(Self {
            module: Module::of(engine_type)?,
            base: Base::new(settings),
            token: Mutex::new(None),
        })
    }

    /// The `base_url` of the settings, else the module's.
    fn base_url(&self, default: &str) -> String {
        let base_url = self.base.settings.base_url.as_deref();
        base_url
            .unwrap_or(default)
            .trim_end_matches('/')
            .to_string()
    }

    /// The request of a search (`None`: the module does not search this).
    /// `token` is what [`AvEngine::token`] fetched.
    pub fn request(&self, ctx: &SearchContext, token: &str) -> Option<Request> {
        use Module::*;
        Some(match self.module {
            BingVideos => video::bing_request(self, ctx),
            GoogleVideos => video::google_request(self, ctx),
            Dailymotion => video::dailymotion_request(self, ctx)?,
            Vimeo => video::vimeo_request(self, ctx, token),
            Peertube | Sepiasearch => video::peertube_request(self, ctx)?,
            Odysee => video::odysee_request(self, ctx),
            Rumble => video::rumble_request(self, ctx),
            Bitchute => video::bitchute_request(ctx),
            CccMedia => video::ccc_request(ctx),
            Bilibili => video::bilibili_request(ctx),
            Niconico => video::niconico_request(ctx),
            Acfun => video::acfun_request(ctx),
            Iqiyi => video::iqiyi_request(ctx),
            Mediathekviewweb => video::mediathekviewweb_request(ctx),
            Ina => video::ina_request(ctx),
            Bandcamp => music::bandcamp_request(ctx),
            Genius => music::genius_request(ctx),
            Mixcloud => music::mixcloud_request(ctx),
            Soundcloud => music::soundcloud_request(ctx, token),
            RadioBrowser => music::radio_browser_request(self, ctx, token),
            Deezer => music::deezer_request(ctx),
            Fyyd => music::fyyd_request(ctx),
            Podchaser => music::podchaser_request(ctx),
            YandexMusic => music::yandex_music_request(ctx),
        })
    }

    /// The results of an answer of the engine.
    pub fn parse(&self, body: &str) -> EngineResult<Vec<SearchResult>> {
        use Module::*;
        let mut results = match self.module {
            BingVideos => video::bing(body),
            GoogleVideos => video::google(body)?,
            Dailymotion => video::dailymotion(body)?,
            Vimeo => video::vimeo(body)?,
            Peertube | Sepiasearch => video::peertube(body, &video::peertube_url(self))?,
            Odysee => video::odysee(body)?,
            Rumble => video::rumble(body, &self.base_url("https://rumble.com")),
            Bitchute => video::bitchute(body)?,
            CccMedia => video::ccc(body)?,
            Bilibili => video::bilibili(body)?,
            Niconico => video::niconico(body)?,
            Acfun => video::acfun(body),
            Iqiyi => video::iqiyi(body)?,
            Mediathekviewweb => video::mediathekviewweb(body)?,
            Ina => video::ina(body),
            Bandcamp => music::bandcamp(body)?,
            Genius => music::genius(body)?,
            Mixcloud => music::mixcloud(body)?,
            Soundcloud => music::soundcloud(body)?,
            RadioBrowser => music::radio_browser(body)?,
            Deezer => music::deezer(body)?,
            Fyyd => music::fyyd(body)?,
            Podchaser => music::podchaser(body)?,
            YandexMusic => music::yandex_music(body)?,
        };
        let category = self.module.categories().first().unwrap_or(&"other");
        for result in &mut results {
            result.category = category.to_string();
        }
        Ok(results)
    }

    /// What the module fetches before its search, kept for a while
    /// (upstream's `EngineCache`); empty for the other modules.
    async fn token(&self, ctx: &SearchContext) -> EngineResult<String> {
        let keep = match self.module {
            Module::Vimeo => Duration::from_secs(300),
            Module::Soundcloud | Module::RadioBrowser => Duration::from_secs(24 * 3600),
            _ => return Ok(String::new()),
        };
        if let Some((fetched, token)) = &*self.token.lock().unwrap() {
            if fetched.elapsed() < keep {
                return Ok(token.clone());
            }
        }
        let token = match self.module {
            Module::Vimeo => video::vimeo_token(ctx).await?,
            Module::Soundcloud => music::soundcloud_client_id(ctx).await?,
            _ => music::radio_browser_server(ctx).await?,
        };
        *self.token.lock().unwrap() = Some((Instant::now(), token.clone()));
        Ok(token)
    }
}

#[async_trait]
impl Engine for AvEngine {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        self.module.name()
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let token = self.token(ctx).await?;
        let Some(request) = self.request(ctx, &token) else {
            return Ok(EngineResponse::default());
        };
        let headers: Vec<(&str, &str)> = request
            .headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let body = match request.body {
            Some(body) => {
                let post = reqwest::Method::POST;
                ctx.http
                    .request(post, &request.url, &headers, Some(body), &[])
                    .await
            }
            None => ctx.http.get_text_with_headers(&request.url, &headers).await,
        };
        // a token that expired early (vimeo, soundcloud) is fetched again
        let body = body.inspect_err(|_| *self.token.lock().unwrap() = None)?;
        Ok(EngineResponse::with_results(self.parse(&body)?))
    }
}

// The helpers of the modules.

/// Python's `urlencode` (`quote_plus` of the keys and values).
fn urlencode(args: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.extend_pairs(args).finish()
}

/// The JSON of an answer.
fn json(body: &str) -> EngineResult<Value> {
    serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))
}

/// The string at a JSON pointer (`""`: none).
fn text(value: &Value, pointer: &str) -> String {
    let found = value.pointer(pointer).and_then(Value::as_str);
    found.unwrap_or_default().to_string()
}

/// The number at a JSON pointer (a float is cut).
fn number(value: &Value, pointer: &str) -> Option<i64> {
    let found = value.pointer(pointer)?;
    found.as_i64().or_else(|| found.as_f64().map(|n| n as i64))
}

/// A number or a string at a JSON pointer, as a string (`""`: none).
fn id(value: &Value, pointer: &str) -> String {
    match value.pointer(pointer) {
        Some(Value::String(id)) => id.clone(),
        Some(Value::Number(id)) => id.to_string(),
        _ => String::new(),
    }
}

/// The array at a JSON pointer (empty: none).
fn array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    let found = value.pointer(pointer).and_then(Value::as_array);
    found.map_or(&[], Vec::as_slice)
}

/// A unix time as a date of a result.
fn timestamp(seconds: i64) -> Option<String> {
    let time = jiff::Timestamp::from_second(seconds).ok()?;
    Some(time.strftime("%Y-%m-%dT%H:%M:%S").to_string())
}

/// A non-empty date of a result.
fn date(text: String) -> Option<String> {
    Some(text).filter(|text| !text.is_empty())
}

/// A playing time: `4:05`, `1:02:03`.
fn duration(seconds: i64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

/// The seconds of `MM:SS` or `HH:MM:SS` (upstream `parse_duration_string`).
fn parse_duration(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 || parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    let mut seconds = 0;
    for part in parts {
        seconds = seconds * 60 + part.parse::<i64>().ok()?;
    }
    Some(seconds)
}

/// A number for humans: `1K`, `12M` (upstream `humanize_number`).
fn humanize(number: i64) -> String {
    let mut size = number as f64;
    let mut unit = 0;
    while size > 1000.0 && unit < 4 {
        unit += 1;
        size /= 1000.0;
    }
    format!("{size:.0}{}", ["", "K", "M", "B", "T"][unit])
}

/// `http://` -> `https://` (upstream does this to the images of some engines).
fn https(url: &str) -> String {
    match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    }
}

/// A result of the videos template; `seconds` is the playing time.  The
/// videos tab shows the `duration` and the `source` of the metadata.
fn video(
    url: String,
    title: &str,
    content: &str,
    seconds: Option<i64>,
    author: &str,
    views: String,
) -> SearchResult {
    let mut result = SearchResult::new(url, title, content);
    let length = seconds.filter(|s| *s > 0).map(duration).unwrap_or_default();
    let mut metadata = Vec::new();
    if !length.is_empty() {
        metadata.push(("duration".to_string(), length.clone()));
    }
    if !author.is_empty() {
        metadata.push(("source".to_string(), author.to_string()));
    }
    result.metadata = Some(metadata).filter(|metadata| !metadata.is_empty());
    result.kind = ResultKind::Video(Video {
        length,
        views,
        author: author.to_string(),
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_durations_follow_upstream() {
        assert_eq!(parse_duration("7:49:51"), Some(28191));
        assert_eq!(parse_duration(" 4:05 "), Some(245));
        // bilibili counts the minutes past the hour
        assert_eq!(parse_duration("801:43"), Some(48103));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("1:2:3:4"), None);
        assert_eq!(parse_duration("live"), None);
        assert_eq!(duration(245), "4:05");
        assert_eq!(duration(28191), "7:49:51");
        assert_eq!(humanize(999), "999");
        assert_eq!(humanize(1086), "1K");
        assert_eq!(humanize(1_401_390), "1M");
    }

    #[test]
    fn every_module_has_its_categories_and_capabilities() {
        for (name, module) in MODULES {
            assert_eq!(module.name(), *name);
            assert_eq!(categories(name), Some(module.categories()));
            assert!(capabilities(name).unwrap().paging, "{name}");
        }
        assert_eq!(capabilities("google_videos").unwrap().max_page, 50);
        assert!(
            !capabilities("google_videos")
                .unwrap()
                .send_accept_language_header
        );
        assert!(capabilities("dailymotion").unwrap().safesearch);
        assert!(capabilities("odysee").unwrap().time_range_support);
        assert!(!capabilities("vimeo").unwrap().time_range_support);
        assert!(capabilities("no_such_module").is_none());
    }
}
