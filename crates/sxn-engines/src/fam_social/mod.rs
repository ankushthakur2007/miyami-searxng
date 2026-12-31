//! The engines of the family "social": social media (forums, fediverse, q&a, blogs).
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
//! Every module is one [`SocialEngine`]: [`SocialEngine::request`] builds the
//! request like the upstream module's `request()`, [`SocialEngine::parse`]
//! reads the answer like its `response()`.  The modules are grouped by what
//! they search: `fedi.rs` (fediverse, forums), `news.rs`, `stores.rs` (apps,
//! packages, movies, books, recipes), `reference.rs` (maps, wikis,
//! dictionaries, science) and `weather.rs`.

mod fedi;
mod news;
mod reference;
mod stores;
mod weather;

pub use fedi::boardreader_session_of;
pub use weather::place_of as open_meteo_place_of;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use sxd_xpath::nodeset::Node;
use sxn_core::engine::{
    Capabilities, Engine, EngineError, EngineResponse, EngineResult, SearchContext,
};
use sxn_core::settings::EngineSettings;

use crate::general::Base;
use crate::json_engine::setting;
use crate::xpath;

/// The upstream modules of this family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Module {
    Lemmy,
    Mastodon,
    Tootfinder,
    NineGag,
    Discourse,
    Boardreader,
    Reuters,
    Tagesschau,
    IlPost,
    Ansa,
    Bpb,
    Destatis,
    Pypi,
    Steam,
    AppleAppStore,
    GooglePlay,
    Fdroid,
    Apkmirror,
    Chefkoch,
    Imdb,
    Rottentomatoes,
    Moviepilot,
    Senscritique,
    Goodreads,
    Photon,
    Pdbe,
    Archlinux,
    Jisho,
    Duden,
    Wttr,
    OpenMeteo,
    DuckduckgoWeather,
}

/// The upstream module names.
const MODULES: &[(&str, Module)] = &[
    ("lemmy", Module::Lemmy),
    ("mastodon", Module::Mastodon),
    ("tootfinder", Module::Tootfinder),
    ("9gag", Module::NineGag),
    ("discourse", Module::Discourse),
    ("boardreader", Module::Boardreader),
    ("reuters", Module::Reuters),
    ("tagesschau", Module::Tagesschau),
    ("il_post", Module::IlPost),
    ("ansa", Module::Ansa),
    ("bpb", Module::Bpb),
    ("destatis", Module::Destatis),
    ("pypi", Module::Pypi),
    ("steam", Module::Steam),
    ("apple_app_store", Module::AppleAppStore),
    ("google_play", Module::GooglePlay),
    ("fdroid", Module::Fdroid),
    ("apkmirror", Module::Apkmirror),
    ("chefkoch", Module::Chefkoch),
    ("imdb", Module::Imdb),
    ("rottentomatoes", Module::Rottentomatoes),
    ("moviepilot", Module::Moviepilot),
    ("senscritique", Module::Senscritique),
    ("goodreads", Module::Goodreads),
    ("photon", Module::Photon),
    ("pdbe", Module::Pdbe),
    ("archlinux", Module::Archlinux),
    ("jisho", Module::Jisho),
    ("duden", Module::Duden),
    ("wttr", Module::Wttr),
    ("open_meteo", Module::OpenMeteo),
    ("duckduckgo_weather", Module::DuckduckgoWeather),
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
            Lemmy | Mastodon | Tootfinder | NineGag => &["social media"],
            Boardreader => &["general", "social media"],
            Reuters | Tagesschau | IlPost | Ansa => &["news"],
            Pypi => &["it", "packages"],
            AppleAppStore | Fdroid | Apkmirror => &["it", "apps"],
            Imdb | Rottentomatoes | Moviepilot | Senscritique => &["movies"],
            Photon => &["map"],
            Pdbe => &["science"],
            Archlinux => &["it", "software wikis"],
            Jisho | Duden => &["dictionaries"],
            Wttr | OpenMeteo | DuckduckgoWeather => &["weather"],
            // upstream: no category of their own (`other`)
            Steam | Chefkoch | Goodreads | Destatis => &[],
            // upstream: `general` (no `categories` attribute, or that one)
            Discourse | GooglePlay | Bpb => &["general"],
        }
    }

    /// The HTTP statuses that are an empty answer, not an error (upstream
    /// `raise_for_httperror = False`; reuters' DataDome answers 401/403).
    fn no_result(self) -> &'static [u16] {
        match self {
            Module::Wttr | Module::Duden => &[404],
            Module::Reuters => &[401, 403],
            _ => &[],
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
    Module::of(engine_type)?;
    let engine = SocialEngine::new(engine_type, settings.clone());
    Some(engine.map(|engine| Arc::new(engine) as Arc<dyn Engine>))
}

/// What the module supports (`None`: not this family, or the defaults).
pub(crate) fn capabilities(engine_type: &str) -> Option<Capabilities> {
    use Module::*;
    let module = Module::of(engine_type)?;
    Some(Capabilities {
        paging: matches!(
            module,
            Lemmy
                | NineGag
                | Discourse
                | Boardreader
                | Reuters
                | Tagesschau
                | IlPost
                | Ansa
                | Bpb
                | Destatis
                | Fdroid
                | Apkmirror
                | Chefkoch
                | Moviepilot
                | Senscritique
                | Goodreads
                | Archlinux
                | Duden
        ),
        time_range_support: matches!(module, Discourse | Boardreader | Reuters | IlPost | Ansa),
        safesearch: module == AppleAppStore,
        ..Default::default()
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

    fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// An engine of the family (one upstream module).
pub struct SocialEngine {
    base: Base,
    module: Module,
    /// The boardreader session id and when it was fetched.
    session: Mutex<Option<(Instant, String)>>,
}

impl SocialEngine {
    /// The engine of an upstream module; settings the module refuses
    /// (upstream raises at the first search) are an error.
    pub fn new(engine_type: &str, settings: EngineSettings) -> Result<Self, String> {
        let module = Module::of(engine_type)
            .ok_or_else(|| format!("{engine_type}: not a module of the social family"))?;
        let engine = Self {
            base: Base::new(settings),
            module,
            session: Mutex::new(None),
        };
        let one_of = |key: &str, default: &str, allowed: &[&str]| {
            let value = engine.option(key, default);
            match allowed.contains(&value.as_str()) {
                true => Ok(()),
                false => Err(format!("{engine_type}: unsupported {key} '{value}'")),
            }
        };
        match module {
            Module::Lemmy => one_of(
                "lemmy_type",
                "Communities",
                &["Communities", "Users", "Posts", "Comments"],
            ),
            Module::Mastodon => one_of("mastodon_type", "accounts", &["accounts", "hashtags"]),
            Module::GooglePlay => one_of("play_categ", "", &["apps", "movies"]),
            Module::Discourse if engine.base.settings.base_url.is_none() => {
                Err("discourse: base_url is required".into())
            }
            _ => Ok(()),
        }?;
        Ok(engine)
    }

    /// A setting of the module (upstream's module globals), else its default.
    fn option(&self, key: &str, default: &str) -> String {
        setting(&self.base.settings, key).unwrap_or_else(|| default.to_string())
    }

    /// A boolean setting of the module, else its default.
    fn flag(&self, key: &str, default: bool) -> bool {
        let value = self.base.settings.extra.get(key);
        value
            .and_then(serde_yaml::Value::as_bool)
            .unwrap_or(default)
    }

    /// The `base_url` of the settings (without a trailing `/`), else the module's.
    fn base_url(&self, default: &str) -> String {
        let base_url = self.base.settings.base_url.as_deref();
        base_url
            .unwrap_or(default)
            .trim_end_matches('/')
            .to_string()
    }

    /// The request of a search (`None`: the module does not search this).
    /// `token` is what [`SocialEngine::token`] fetched.
    pub fn request(&self, ctx: &SearchContext, token: &str) -> Option<Request> {
        use Module::*;
        Some(match self.module {
            Lemmy => fedi::lemmy_request(self, ctx),
            Mastodon => fedi::mastodon_request(self, ctx),
            Tootfinder => fedi::tootfinder_request(ctx),
            NineGag => fedi::ninegag_request(ctx),
            Discourse => fedi::discourse_request(self, ctx)?,
            Boardreader => fedi::boardreader_request(self, ctx, token),
            Reuters => news::reuters_request(self, ctx),
            Tagesschau => news::tagesschau_request(ctx),
            IlPost => news::il_post_request(ctx)?,
            Ansa => news::ansa_request(ctx),
            Bpb => news::bpb_request(ctx),
            Destatis => news::destatis_request(ctx),
            Pypi => stores::pypi_request(ctx),
            Steam => stores::steam_request(ctx),
            AppleAppStore => stores::apple_app_store_request(ctx),
            GooglePlay => stores::google_play_request(self, ctx),
            Fdroid => stores::fdroid_request(ctx),
            Apkmirror => stores::apkmirror_request(ctx),
            Chefkoch => stores::chefkoch_request(ctx),
            Imdb => stores::imdb_request(ctx)?,
            Rottentomatoes => stores::rottentomatoes_request(ctx),
            Moviepilot => stores::moviepilot_request(ctx),
            Senscritique => stores::senscritique_request(ctx),
            Goodreads => stores::goodreads_request(ctx),
            Photon => reference::photon_request(self, ctx),
            Pdbe => reference::pdbe_request(ctx),
            Archlinux => reference::archlinux_request(self, ctx),
            Jisho => reference::jisho_request(ctx),
            Duden => reference::duden_request(ctx),
            Wttr => weather::wttr_request(ctx),
            OpenMeteo => weather::open_meteo_request(token)?,
            DuckduckgoWeather => weather::ddg_weather_request(self, ctx),
        })
    }

    /// What the engine answers to an answer of the site; `token` is what
    /// [`SocialEngine::token`] fetched.
    pub fn parse(
        &self,
        ctx: &SearchContext,
        body: &str,
        token: &str,
    ) -> EngineResult<EngineResponse> {
        use Module::*;
        let results = EngineResponse::with_results;
        let mut response = match self.module {
            Lemmy => results(fedi::lemmy(self, body)?),
            Mastodon => results(fedi::mastodon(self, body)?),
            Tootfinder => results(fedi::tootfinder(body)?),
            NineGag => fedi::ninegag(body)?,
            Discourse => results(fedi::discourse(self, body)?),
            Boardreader => results(fedi::boardreader(body)?),
            Reuters => results(news::reuters(body)?),
            Tagesschau => results(news::tagesschau(self, body)?),
            IlPost => results(news::il_post(body)?),
            Ansa => results(news::ansa(body)),
            Bpb => results(news::bpb(body)?),
            Destatis => results(news::destatis(ctx, body)),
            Pypi => results(stores::pypi(body)?),
            Steam => results(stores::steam(body)?),
            AppleAppStore => results(stores::apple_app_store(body)?),
            GooglePlay => stores::google_play(self, body),
            Fdroid => results(stores::fdroid(body)),
            Apkmirror => results(stores::apkmirror(body)),
            Chefkoch => results(stores::chefkoch(self, body)?),
            Imdb => results(stores::imdb(body)?),
            Rottentomatoes => results(stores::rottentomatoes(body)),
            Moviepilot => results(stores::moviepilot(ctx, body)?),
            Senscritique => results(stores::senscritique(body)?),
            Goodreads => results(stores::goodreads(body)),
            Photon => results(reference::photon(body)?),
            Pdbe => results(reference::pdbe(self, body)?),
            Archlinux => results(reference::archlinux(self, ctx, body)?),
            Jisho => reference::jisho(body)?,
            Duden => results(reference::duden(body)),
            Wttr => weather::wttr(body)?,
            OpenMeteo => weather::open_meteo(body, token)?,
            DuckduckgoWeather => weather::ddg_weather(body)?,
        };
        let category = self
            .base
            .categories()
            .first()
            .map_or("other", String::as_str);
        for result in &mut response.results {
            result.category = category.to_string();
        }
        for answer in &mut response.answers {
            answer.engine = self.base.name().to_string();
        }
        for infobox in &mut response.infoboxes {
            infobox.engine = self.base.name().to_string();
        }
        Ok(response)
    }

    /// What the module fetches before its search: boardreader's session id
    /// (kept for an hour, upstream's `EngineCache`), the place of an
    /// open-meteo query (a JSON object, empty: no place); empty for the
    /// other modules.
    async fn token(&self, ctx: &SearchContext) -> EngineResult<String> {
        match self.module {
            Module::Boardreader => {
                if let Some((fetched, session)) = &*self.session.lock().unwrap() {
                    if fetched.elapsed() < Duration::from_secs(3600) {
                        return Ok(session.clone());
                    }
                }
                let session = fedi::boardreader_session(ctx).await?;
                *self.session.lock().unwrap() = Some((Instant::now(), session.clone()));
                Ok(session)
            }
            Module::OpenMeteo => weather::geocode(ctx).await,
            _ => Ok(String::new()),
        }
    }
}

#[async_trait]
impl Engine for SocialEngine {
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
        let no_result = self.module.no_result();
        let body = match request.body {
            Some(body) => {
                let post = reqwest::Method::POST;
                let body = Some(body);
                ctx.http
                    .request(post, &request.url, &headers, body, no_result)
                    .await?
            }
            None if no_result.is_empty() => {
                ctx.http
                    .get_text_with_headers(&request.url, &headers)
                    .await?
            }
            None => {
                let get = reqwest::Method::GET;
                ctx.http
                    .request(get, &request.url, &headers, None, no_result)
                    .await?
            }
        };
        if self.module == Module::Boardreader && body.is_empty() {
            // upstream: HTTP 204, the session expired
            *self.session.lock().unwrap() = None;
            return Err(EngineError::Other("session expired".into()));
        }
        self.parse(ctx, &body, &token)
    }
}

// The helpers of the modules.

/// Python's `urlencode` (`quote_plus` of the keys and values).
fn urlencode(args: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.extend_pairs(args).finish()
}

/// Python's `quote` (a path: `/` is kept).
fn quote(text: &str) -> String {
    const PATH: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b'/');
    percent_encoding::utf8_percent_encode(text, PATH).to_string()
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

/// A string or a number at a JSON pointer, as a string (`""`: none).
fn scalar(value: &Value, pointer: &str) -> String {
    match value.pointer(pointer) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// A number (or a numeric string, like wttr's) at a JSON pointer.
fn number(value: &Value, pointer: &str) -> Option<f64> {
    match value.pointer(pointer)? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// The array at a JSON pointer (empty: none).
fn array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    let found = value.pointer(pointer).and_then(Value::as_array);
    found.map_or(&[], Vec::as_slice)
}

/// A non-empty string as an option.
fn some(text: String) -> Option<String> {
    Some(text).filter(|text| !text.is_empty())
}

/// The date of an ISO 8601 time (upstream `datetime.fromisoformat(text[:19])`):
/// `2026-12-05T20:41:20`, or the day alone.
fn iso_date(text: &str) -> Option<String> {
    let text = text.trim();
    let time = text.get(..19).unwrap_or(text).replacen(' ', "T", 1);
    if jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", &time).is_ok() {
        return Some(time);
    }
    let day = text.get(..10)?;
    jiff::civil::Date::strptime("%Y-%m-%d", day).ok()?;
    Some(day.to_string())
}

/// A unix time as a date of a result.
fn timestamp(seconds: i64) -> Option<String> {
    let time = jiff::Timestamp::from_second(seconds).ok()?;
    Some(time.strftime("%Y-%m-%dT%H:%M:%S").to_string())
}

/// Upstream `markdown_to_text`: the text of a markdown document (links and
/// images keep their text, the markup goes).
fn markdown_to_text(markdown: &str) -> String {
    static LINK: Lazy<Regex> = Lazy::new(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap());
    static LINE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"(?m)^\s*(#{1,6}|>|[-*+]|\d+\.)\s+").unwrap());
    static EMPHASIS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\*\*|__|~~|[*`]").unwrap());
    let text = LINK.replace_all(markdown, "$1");
    let text = LINE.replace_all(&text, "");
    let text = EMPHASIS.replace_all(&text, "");
    html_to_text(&text)
}

/// Upstream `html_to_text`: the inline tags join their text (a hashtag
/// `#<span>linux</span>` is `#linux`), the other tags are a space.
fn html_to_text(html: &str) -> String {
    static INLINE: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"(?i)</?(a|span|b|i|u|s|em|strong|code|small|mark|sub|sup)\b[^>]*>").unwrap()
    });
    sxn_core::util::html_to_text(&INLINE.replace_all(html, ""))
}

/// An HTML page for XPath (upstream `resp.html()`).
fn page(body: &str) -> sxd_document::Package {
    xpath::parse_html(body)
}

/// The nodes an XPath expression selects (none: the expression fails).
fn nodes<'d>(node: Node<'d>, expression: &str) -> Vec<Node<'d>> {
    xpath::evaluate_list(expression, node).unwrap_or_default()
}

/// Upstream `extract_text(eval_xpath(node, expression))`.
fn xtext(node: Node<'_>, expression: &str) -> String {
    let value = xpath::evaluate(expression, node);
    value.map_or_else(|_| String::new(), |value| xpath::extract_text(&value))
}

/// A relative URL of a page joined with the page's URL (upstream `urljoin`).
fn join(base: &str, href: &str) -> Option<String> {
    xpath::extract_url(href, base).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helpers_follow_upstream() {
        assert_eq!(
            iso_date("2026-12-05T20:41:20.123Z").as_deref(),
            Some("2026-12-05T20:41:20")
        );
        assert_eq!(
            iso_date("2026-12-05 21:48:00").as_deref(),
            Some("2026-12-05T21:48:00")
        );
        assert_eq!(iso_date("2017-05-05").as_deref(), Some("2017-05-05"));
        assert_eq!(iso_date("yesterday"), None);
        assert_eq!(quote("a b/ü"), "a%20b/%C3%BC");
        assert_eq!(
            markdown_to_text("# Title\n* **bold** [link](https://x.org) `code` snake_case"),
            "Title bold link code snake_case"
        );
    }

    #[test]
    fn every_module_has_its_categories_and_capabilities() {
        for (name, module) in MODULES {
            assert_eq!(module.name(), *name);
            assert_eq!(categories(name), Some(module.categories()));
            assert!(capabilities(name).is_some(), "{name}");
        }
        let lemmy = capabilities("lemmy").unwrap();
        assert!(lemmy.paging && !lemmy.time_range_support && !lemmy.safesearch);
        assert!(capabilities("reuters").unwrap().time_range_support);
        assert!(capabilities("apple_app_store").unwrap().safesearch);
        assert!(!capabilities("pypi").unwrap().paging);
        assert!(capabilities("no_such_module").is_none());
    }
}
