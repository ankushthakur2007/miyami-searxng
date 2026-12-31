//! The engines of the family "misc": everything else (files, packages, repos, maps, shopping, news, science, weather, ...).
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
//! Every module is one [`MiscEngine`]: [`MiscEngine::request`] builds the
//! request like the upstream module's `request()`, [`MiscEngine::parse`]
//! reads the answer like its `response()`.  The MediaWiki module is in
//! `wiki.rs`, the torrent modules in `torrent.rs`, the software modules
//! (repositories, packages, documentation) in `it.rs`, Anna's Archive and
//! findfiles in `files.rs`.

mod files;
mod it;
mod torrent;
mod wiki;

use std::sync::Arc;

use async_trait::async_trait;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::Value;
use sxd_xpath::nodeset::Node;
use sxn_core::engine::{
    Capabilities, Engine, EngineError, EngineResponse, EngineResult, SearchContext,
};
use sxn_core::model::{Package, ResultKind, SearchResult, Torrent};
use sxn_core::settings::EngineSettings;

use crate::general::Base;
use crate::json_engine::setting;
use crate::xpath;

/// The upstream modules of this family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Module {
    Mediawiki,
    Kickass,
    Piratebay,
    Solidtorrents,
    Bt4g,
    X1337,
    Nyaa,
    Tokyotoshokan,
    Btdigg,
    Gitea,
    Gitlab,
    Sourcehut,
    Npm,
    PkgGoDev,
    LibRs,
    Metacpan,
    Alpinelinux,
    Voidlinux,
    CachyOs,
    Huggingface,
    Ollama,
    MicrosoftLearn,
    Nvd,
    AnnasArchive,
    Findfiles,
}

/// The upstream module names.
const MODULES: &[(&str, Module)] = &[
    ("mediawiki", Module::Mediawiki),
    ("kickass", Module::Kickass),
    ("piratebay", Module::Piratebay),
    ("solidtorrents", Module::Solidtorrents),
    ("bt4g", Module::Bt4g),
    ("1337x", Module::X1337),
    ("nyaa", Module::Nyaa),
    ("tokyotoshokan", Module::Tokyotoshokan),
    ("btdigg", Module::Btdigg),
    ("gitea", Module::Gitea),
    ("gitlab", Module::Gitlab),
    ("sourcehut", Module::Sourcehut),
    ("npm", Module::Npm),
    ("pkg_go_dev", Module::PkgGoDev),
    ("lib_rs", Module::LibRs),
    ("metacpan", Module::Metacpan),
    ("alpinelinux", Module::Alpinelinux),
    ("voidlinux", Module::Voidlinux),
    ("cachy_os", Module::CachyOs),
    ("huggingface", Module::Huggingface),
    ("ollama", Module::Ollama),
    ("microsoft_learn", Module::MicrosoftLearn),
    ("nvd", Module::Nvd),
    ("annas_archive", Module::AnnasArchive),
    ("findfiles", Module::Findfiles),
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
            Mediawiki => &["general"],
            Gitea | Gitlab | Sourcehut | Huggingface | Ollama => &["it", "repos"],
            Npm | LibRs | Metacpan => &["it", "packages"],
            PkgGoDev | Alpinelinux | Voidlinux | CachyOs => &["packages", "it"],
            MicrosoftLearn | Nvd => &["it"],
            AnnasArchive => &["files", "books"],
            _ => &["files"],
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
    let engine = MiscEngine::new(engine_type, settings.clone())?;
    Some(engine.map(|engine| Arc::new(engine) as Arc<dyn Engine>))
}

/// What the module supports (`None`: not this family, or the defaults).
pub(crate) fn capabilities(engine_type: &str) -> Option<Capabilities> {
    use Module::*;
    let module = Module::of(engine_type)?;
    Some(Capabilities {
        paging: !matches!(
            module,
            Piratebay | PkgGoDev | LibRs | Voidlinux | Huggingface | Ollama
        ),
        time_range_support: module == Bt4g,
        // upstream's findfiles misspells the attribute (`safeserach`) but
        // filters by the safe search level
        safesearch: module == Findfiles,
        ..Capabilities::default()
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
    /// The JSON body of a POST request (`None`: a GET request).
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
#[derive(Clone)]
pub struct MiscEngine {
    base: Base,
    module: Module,
}

impl MiscEngine {
    /// The engine of an upstream module (`None`: not a module of this
    /// family; an error: the settings do not fit the module, upstream's
    /// `setup()`).
    pub fn new(engine_type: &str, settings: EngineSettings) -> Option<Result<Self, String>> {
        let engine = Self {
            module: Module::of(engine_type)?,
            base: Base::new(settings),
        };
        Some(engine.check().map(|_| engine))
    }

    /// Upstream's `setup()`: the settings the module cannot work without.
    fn check(&self) -> Result<(), String> {
        let name = self.module.name();
        match self.module {
            Module::Gitea | Module::Gitlab | Module::AnnasArchive
                if self.base.settings.base_url.is_none() =>
            {
                Err(format!("{name} engine: base_url is unset"))
            }
            Module::Huggingface => {
                let endpoint = self.setting("huggingface_endpoint", "models");
                match endpoint.as_str() {
                    "datasets" | "models" | "spaces" => Ok(()),
                    _ => Err(format!("Unsupported Hugging Face endpoint: {endpoint}")),
                }
            }
            Module::Findfiles => files::check_findfiles(self),
            Module::AnnasArchive => files::check_annas_archive(self),
            _ => Ok(()),
        }
    }

    /// A setting of the module (`default` when unset or empty).
    fn setting(&self, key: &str, default: &str) -> String {
        let value = setting(&self.base.settings, key).filter(|value| !value.is_empty());
        value.unwrap_or_else(|| default.to_string())
    }

    /// The `base_url` of the settings (the mirror picked for the search), else
    /// the module's, without the trailing `/`.
    fn base_url(&self, default: &str) -> String {
        let base_url = self.base.settings.base_url.as_deref();
        base_url
            .unwrap_or(default)
            .trim_end_matches('/')
            .to_string()
    }

    /// The request of a search.
    pub fn request(&self, ctx: &SearchContext) -> Request {
        use Module::*;
        match self.module {
            Mediawiki => wiki::request(self, ctx),
            Kickass => torrent::kickass_request(self, ctx),
            Piratebay => torrent::piratebay_request(self, ctx),
            Solidtorrents => torrent::solidtorrents_request(self, ctx),
            Bt4g => torrent::bt4g_request(self, ctx),
            X1337 => torrent::x1337_request(ctx),
            Nyaa => torrent::nyaa_request(self, ctx),
            Tokyotoshokan => torrent::tokyotoshokan_request(ctx),
            Btdigg => torrent::btdigg_request(ctx),
            Gitea => it::gitea_request(self, ctx),
            Gitlab => it::gitlab_request(self, ctx),
            Sourcehut => it::sourcehut_request(self, ctx),
            Npm => it::npm_request(ctx),
            PkgGoDev => it::pkg_go_dev_request(ctx),
            LibRs => it::lib_rs_request(ctx),
            Metacpan => it::metacpan_request(ctx),
            Alpinelinux => it::alpinelinux_request(self, ctx),
            Voidlinux => it::voidlinux_request(self, ctx),
            CachyOs => it::cachy_os_request(ctx),
            Huggingface => it::huggingface_request(self, ctx),
            Ollama => it::ollama_request(ctx),
            MicrosoftLearn => it::microsoft_learn_request(ctx),
            Nvd => it::nvd_request(ctx),
            AnnasArchive => files::annas_archive_request(self, ctx),
            Findfiles => files::findfiles_request(self, ctx),
        }
    }

    /// The results of an answer of the engine to the search of `ctx`.
    pub fn parse(&self, ctx: &SearchContext, body: &str) -> EngineResult<Vec<SearchResult>> {
        use Module::*;
        let mut results = match self.module {
            Mediawiki => wiki::parse(self, ctx, body)?,
            Kickass => torrent::kickass(self, body),
            Piratebay => torrent::piratebay(self, body)?,
            Solidtorrents => torrent::solidtorrents(self, body),
            Bt4g => torrent::bt4g(body)?,
            X1337 => torrent::x1337(body),
            Nyaa => torrent::nyaa(self, body),
            Tokyotoshokan => torrent::tokyotoshokan(body),
            Btdigg => torrent::btdigg(body),
            Gitea => it::gitea(body)?,
            Gitlab => it::gitlab(body)?,
            Sourcehut => it::sourcehut(self, body),
            Npm => it::npm(body)?,
            PkgGoDev => it::pkg_go_dev(body)?,
            LibRs => it::lib_rs(body),
            Metacpan => it::metacpan(body)?,
            Alpinelinux => it::alpinelinux(self, body),
            Voidlinux => it::voidlinux(body)?,
            CachyOs => it::cachy_os(body)?,
            Huggingface => it::huggingface(self, body)?,
            Ollama => it::ollama(body),
            MicrosoftLearn => it::microsoft_learn(body)?,
            Nvd => it::nvd(body)?,
            AnnasArchive => files::annas_archive(self, body),
            Findfiles => files::findfiles(self, body),
        };
        let categories = self.base.categories();
        let category = categories.first().map(String::as_str);
        let category = category.or(self.module.categories().first().copied());
        for result in &mut results {
            result.category = category.unwrap_or("general").to_string();
        }
        Ok(results)
    }
}

#[async_trait]
impl Engine for MiscEngine {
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
        // upstream picks one mirror of a `base_url` list per request; the
        // links of the results point to the same one
        let settings = &self.base.settings;
        let mirror = settings.base_url_mirrors.len() > 1;
        let picked = mirror.then(|| {
            let mut engine = self.clone();
            engine.base.settings.base_url = settings.pick_base_url().map(str::to_string);
            engine
        });
        let engine = picked.as_ref().unwrap_or(self);
        let request = engine.request(ctx);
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
                    .await?
            }
            None => {
                ctx.http
                    .get_text_with_headers(&request.url, &headers)
                    .await?
            }
        };
        Ok(EngineResponse::with_results(engine.parse(ctx, &body)?))
    }
}

// The helpers of the modules.

/// What Python's `quote` leaves as it is (and `/`, see [`quote`]).
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'_')
    .remove(b'.')
    .remove(b'-')
    .remove(b'~');

/// What Python's `quote` leaves as it is.
const QUOTE_SAFE: &AsciiSet = &UNRESERVED.remove(b'/');

/// Python's `quote` (`/` is kept).
fn quote(text: &str) -> String {
    utf8_percent_encode(text, QUOTE_SAFE).to_string()
}

/// Python's `quote_plus` (a space is `+`, `/` is encoded).
fn quote_plus(text: &str) -> String {
    utf8_percent_encode(text, UNRESERVED)
        .to_string()
        .replace("%20", "+")
}

/// Python's `urlencode`.
fn urlencode(args: &[(&str, String)]) -> String {
    let pairs = args
        .iter()
        .map(|(key, value)| format!("{}={}", quote_plus(key), quote_plus(value)));
    pairs.collect::<Vec<_>>().join("&")
}

/// The JSON of an answer.
fn json(body: &str) -> EngineResult<Value> {
    serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))
}

/// The string at a JSON pointer (`""`: none).
fn string(value: &Value, pointer: &str) -> String {
    match value.pointer(pointer) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// The number at a JSON pointer (a number in a string too).
fn number(value: &Value, pointer: &str) -> Option<u64> {
    match value.pointer(pointer)? {
        Value::Number(number) => number.as_u64().or(number.as_f64().map(|n| n as u64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// The array at a JSON pointer (empty: none).
fn array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    let found = value.pointer(pointer).and_then(Value::as_array);
    found.map_or(&[], Vec::as_slice)
}

/// The strings of the array at a JSON pointer.
fn strings(value: &Value, pointer: &str) -> Vec<String> {
    let items = array(value, pointer).iter().filter_map(Value::as_str);
    items.map(str::to_string).collect()
}

/// The nodes an expression selects (upstream `eval_xpath_list`); the
/// expressions are fixed (the tests run them), a wrong one selects nothing.
fn select<'d>(node: Node<'d>, expression: &str) -> Vec<Node<'d>> {
    xpath::evaluate_list(expression, node).unwrap_or_default()
}

/// The text of what an expression selects (upstream
/// `extract_text(eval_xpath(...))`, `""` for nothing).
fn select_text(node: Node<'_>, expression: &str) -> String {
    let value = xpath::evaluate(expression, node);
    value
        .map(|value| xpath::extract_text(&value))
        .unwrap_or_default()
}

/// The text of the first node an expression selects (upstream
/// `eval_xpath_getindex(..., 0)`), `""` for none.
fn select_first(node: Node<'_>, expression: &str) -> String {
    let nodes = select(node, expression);
    nodes.first().map(xpath::node_text).unwrap_or_default()
}

/// Upstream `int_or_zero`.
fn int_or_zero(text: &str) -> u64 {
    text.trim().replace(',', "").parse().unwrap_or(0)
}

/// A size in bytes for humans (upstream `humanize_bytes`: "1.50 MB").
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

/// The format of the dates of the results.
const DATE: &str = "%Y-%m-%dT%H:%M:%S";

/// A unix time as a date of a result.
fn timestamp(seconds: i64) -> Option<String> {
    let time = jiff::Timestamp::from_second(seconds).ok()?;
    Some(time.strftime(DATE).to_string())
}

/// An ISO 8601 date (with or without a time zone) as a date of a result
/// (upstream `dateutil.parser.parse` of an API date).
fn iso_date(text: &str) -> Option<String> {
    let text = text.trim();
    // Keep the civil time from the source, including when it has an offset.
    if let Ok(pieces) = jiff::fmt::temporal::DateTimeParser::new().parse_pieces(text) {
        if pieces.offset().is_some() {
            let time = pieces.date().to_datetime(pieces.time()?);
            return Some(time.strftime(DATE).to_string());
        }
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(time) = jiff::civil::DateTime::strptime(format, text) {
            return Some(time.strftime(DATE).to_string());
        }
    }
    let date = jiff::civil::Date::strptime("%Y-%m-%d", text).ok()?;
    Some(date.at(0, 0, 0, 0).strftime(DATE).to_string())
}

/// A date in a format of `strptime` as a date of a result.
fn parse_date(text: &str, format: &str) -> Option<String> {
    let text = text.trim();
    if let Ok(time) = jiff::Zoned::strptime(format, text) {
        return Some(time.strftime(DATE).to_string());
    }
    if let Ok(time) = jiff::civil::DateTime::strptime(format, text) {
        return Some(time.strftime(DATE).to_string());
    }
    let date = jiff::civil::Date::strptime(format, text).ok()?;
    Some(date.at(0, 0, 0, 0).strftime(DATE).to_string())
}

/// A result of the torrent template.
fn torrent(url: String, title: &str, content: &str, torrent: Torrent) -> SearchResult {
    let mut result = SearchResult::new(url, title, content);
    result.kind = ResultKind::Torrent(torrent);
    result
}

/// A result of the packages template.
fn package(url: String, title: &str, content: &str, package: Package) -> SearchResult {
    let mut result = SearchResult::new(url, title, content);
    result.kind = ResultKind::Package(package);
    result
}

/// The results sorted by their seeders, most first (upstream sorts some
/// torrent engines like this).
fn by_seeders(mut results: Vec<SearchResult>) -> Vec<SearchResult> {
    let seeders = |result: &SearchResult| match &result.kind {
        ResultKind::Torrent(torrent) => torrent.seed.unwrap_or(0),
        _ => 0,
    };
    results.sort_by_key(|result| std::cmp::Reverse(seeders(result)));
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_encoding_follows_python() {
        assert_eq!(quote("a b/c~d*e"), "a%20b/c~d%2Ae");
        assert_eq!(quote_plus("a b/c"), "a+b%2Fc");
        let args = [("q", "*curl* x".to_string()), ("page", "2".to_string())];
        assert_eq!(urlencode(&args), "q=%2Acurl%2A+x&page=2");
        assert_eq!(humanize_bytes(3_654_957_056), "3.40 GB");
        assert_eq!(humanize_bytes(1000), "1000.00 B");
        assert_eq!(int_or_zero(" 1,234 "), 1234);
        assert_eq!(int_or_zero("n/a"), 0);
    }

    #[test]
    fn the_dates_are_read_like_upstream() {
        let date = iso_date("2024-03-01T10:20:30.123+02:00");
        assert_eq!(date.as_deref(), Some("2024-03-01T10:20:30"));
        let date = iso_date("2026-07-13T22:31:30Z");
        assert_eq!(date.as_deref(), Some("2026-07-13T22:31:30"));
        assert_eq!(
            iso_date("2026-12-04").as_deref(),
            Some("2026-12-04T00:00:00")
        );
        let date = parse_date("Fri,08 Nov 2024 10:00:00 +0000", "%a,%d %b %Y %H:%M:%S %z");
        assert_eq!(date.as_deref(), Some("2024-11-08T10:00:00"));
        let date = parse_date("Mar 05, 2024", "%b %d, %Y");
        assert_eq!(date.as_deref(), Some("2024-03-05T00:00:00"));
        assert_eq!(timestamp(0).as_deref(), Some("1970-01-01T00:00:00"));
        assert_eq!(timestamp(-1).as_deref(), Some("1969-12-31T23:59:59"));
        assert_eq!(
            iso_date("2024-03-01T00:15:00+05:30").as_deref(),
            Some("2024-03-01T00:15:00")
        );
        assert_eq!(
            iso_date("2024-02-29T08:03:49.000123").as_deref(),
            Some("2024-02-29T08:03:49")
        );
        assert_eq!(iso_date("2025-02-29"), None);
        assert_eq!(timestamp(i64::MAX), None);
    }

    #[test]
    fn every_module_has_its_categories_and_capabilities() {
        for (name, module) in MODULES {
            assert_eq!(module.name(), *name);
            assert_eq!(categories(name), Some(module.categories()));
            assert!(capabilities(name).is_some(), "{name}");
        }
        assert!(capabilities("bt4g").unwrap().time_range_support);
        assert!(!capabilities("kickass").unwrap().time_range_support);
        assert!(capabilities("mediawiki").unwrap().paging);
        assert!(!capabilities("piratebay").unwrap().paging);
        assert!(capabilities("findfiles").unwrap().safesearch);
        assert!(capabilities("no_such_module").is_none());
    }
}
