//! General purpose (web) engines.

use async_trait::async_trait;

use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Answer, Image, Infobox, InfoboxLink, ResultKind, SearchResult, Video};
use sxn_core::settings::EngineSettings;
use sxn_core::util::{encode_query, html_to_text};

use crate::html;
use crate::traits::{get_engine_locale, EngineTraits};

/// Common engine boilerplate (settings, categories, weight, traits).
#[derive(Clone)]
pub struct Base {
    pub settings: EngineSettings,
    /// The languages and regions of the engine (upstream `engine.traits`).
    pub traits: EngineTraits,
}

impl Base {
    pub fn new(settings: EngineSettings) -> Self {
        // the registry refuses an engine whose settings do not fit its traits
        let traits = EngineTraits::of(&settings).unwrap_or_default();
        Self { settings, traits }
    }

    pub fn name(&self) -> &str {
        &self.settings.name
    }

    pub fn categories(&self) -> &[String] {
        &self.settings.categories
    }

    pub fn weight(&self) -> f64 {
        if self.settings.weight <= 0.0 {
            1.0
        } else {
            self.settings.weight
        }
    }
}

// The language / region parameters of the engines, from the SearXNG locale
// and the engine traits (the `request()` functions of the upstream engines).

/// DuckDuckGo: the region (`kl`), `wt-wt` for all.
pub fn duckduckgo_region(traits: &EngineTraits, locale: &str) -> String {
    traits
        .get_region(locale, traits.all_locale.as_deref())
        .unwrap_or_else(|| "wt-wt".into())
}

/// Google: `hl` (interface), `lr` (language restrict) and `cr` (country
/// restrict, only for a locale with a region).
pub fn google_args(traits: &EngineTraits, locale: &str) -> Vec<(&'static str, String)> {
    let language = traits
        .get_language(locale, None)
        .unwrap_or_else(|| "lang_en".into());
    // lang_zh-TW -> zh-TW
    let hl = language.rsplit('_').next().unwrap_or_default().to_string();
    let lr = if locale == "all" {
        String::new()
    } else {
        language
    };
    let mut args = vec![("hl", hl), ("lr", lr)];
    if let Some(country) = traits.get_region(locale, traits.all_locale.as_deref()) {
        let cr = if locale.contains('-') {
            format!("country{country}")
        } else {
            String::new()
        };
        args.push(("cr", cr));
    }
    args
}

/// Bing: `setlang` and `cc` from the market of the region (the web search
/// leaves out `cc` for us, cn and ru: bing sends junk for these).
pub fn bing_args(traits: &EngineTraits, locale: &str) -> Vec<(&'static str, String)> {
    let mut args = bing_images_args(traits, locale);
    args.retain(|(key, value)| *key != "cc" || !matches!(value.as_str(), "us" | "cn" | "ru"));
    args
}

/// Bing images: `setlang` and always `cc` (upstream `bing_images.request`).
pub fn bing_images_args(traits: &EngineTraits, locale: &str) -> Vec<(&'static str, String)> {
    let Some(region) = bing_market(traits, locale) else {
        return Vec::new();
    };
    let (language, country) = region.split_once('-').unwrap_or((&region, ""));
    let mut args = vec![("setlang", language.to_string())];
    if !country.is_empty() {
        args.push(("cc", country.to_string()));
    }
    args
}

/// Bing: the market of the region (`de-de`), none for `clear` (upstream
/// `get_locale_params`: bing news sends it as `mkt`).
pub fn bing_market(traits: &EngineTraits, locale: &str) -> Option<String> {
    traits
        .get_region(locale, traits.all_locale.as_deref())
        .filter(|region| region != "clear")
}

/// Google news (RSS): `hl`, `gl` and `ceid` from the language and the region
/// of the traits (upstream's former `google_news.request`; upstream now asks
/// the web search with `tbm=nws`).
pub fn google_news_args(traits: &EngineTraits, locale: &str) -> Vec<(&'static str, String)> {
    let region = traits
        .get_region(locale, None)
        .filter(|region| region.len() == 2 && region != "ZZ")
        .unwrap_or_else(|| "US".into());
    let language = traits
        .get_language(locale, None)
        .map(|language| language.trim_start_matches("lang_").to_string())
        .filter(|language| !language.is_empty() && locale != "all")
        .unwrap_or_else(|| "en".into());
    let own_region = region.eq_ignore_ascii_case(&language);
    let hl = if language.contains('-')
        || own_region
        || ["AT", "BE", "CH", "IL", "SA", "IN", "BD", "PT"].contains(&region.as_str())
    {
        language.clone()
    } else {
        format!("{language}-{region}")
    };
    // shortcut: the edition is the primary language (zh: its script); google
    // knows a few more (`BR:pt-419`), add them when a user misses one
    let edition = match language.split('-').next().unwrap_or_default() {
        "zh" if ["TW", "HK", "MO"].contains(&region.as_str()) => "zh-Hant",
        "zh" => "zh-Hans",
        primary => primary,
    };
    let ceid = format!("{region}:{edition}");
    vec![("hl", hl), ("gl", region), ("ceid", ceid)]
}

/// Brave: the `country` and `ui_lang` cookies.
pub fn brave_cookie(traits: &EngineTraits, locale: &str) -> String {
    let region = traits
        .get_region(locale, Some("all"))
        .unwrap_or_else(|| "all".into());
    let country = region.rsplit('-').next().unwrap_or_default().to_lowercase();
    let ui_lang =
        get_engine_locale(locale, &traits.custom_map("ui_lang"), Some("en-us")).unwrap_or_default();
    format!("country={country}; ui_lang={ui_lang}; useLocation=0; summarizer=0")
}

/// Startpage: the language (form and cookie) and the region (cookie).
pub fn startpage_locale(traits: &EngineTraits, locale: &str) -> (String, String) {
    let language = traits
        .get_language(locale, Some("english"))
        .unwrap_or_default();
    let region = traits.get_region(locale, Some("en_US")).unwrap_or_default();
    (language, region)
}

/// Wikipedia: the host of the wiki of the locale (`de.wikipedia.org`).
pub fn wikipedia_netloc(traits: &EngineTraits, locale: &str) -> String {
    let language = traits.get_language(locale, Some("en"));
    let tag = traits
        .get_region(locale, language.as_deref())
        .unwrap_or_default();
    traits
        .custom
        .get("wiki_netloc")
        .and_then(|netlocs| netlocs.get(&tag))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("en.wikipedia.org")
        .to_string()
}

/// Mojeek: the `lb` (language) and `arc` (region) cookies.
pub fn mojeek_cookie(traits: &EngineTraits, locale: &str) -> String {
    let language = traits
        .get_language(locale, traits.custom_str("language_all"))
        .unwrap_or_default();
    let region = traits
        .get_region(locale, traits.custom_str("region_all"))
        .unwrap_or_default();
    format!("lb={language}; arc={region}")
}

/// Yahoo (no traits upstream): the host of the region and the `sB` cookie
/// with the language and the safe search level.
pub fn yahoo_locale(locale: &str, safesearch: sxn_core::SafeSearch) -> (&'static str, String) {
    let mut parts = locale.split('-');
    let language = match parts.next().unwrap_or_default() {
        "zh" => "zh_chs",
        language @ ("ar" | "bg" | "cs" | "da" | "de" | "el" | "en" | "es" | "et" | "fi" | "fr"
        | "he" | "hr" | "hu" | "it" | "ja" | "ko" | "lt" | "lv" | "nl" | "no"
        | "pl" | "pt" | "ro" | "ru" | "sk" | "sl" | "sv" | "th" | "tr") => language,
        _ => "any",
    };
    let host = match parts.next_back().unwrap_or_default() {
        "CO" => "co.search.yahoo.com",
        "TH" => "th.search.yahoo.com",
        "VE" => "ve.search.yahoo.com",
        "CL" => "cl.search.yahoo.com",
        "PE" => "pe.search.yahoo.com",
        "CA" => "ca.search.yahoo.com",
        "DE" => "de.search.yahoo.com",
        "FR" => "fr.search.yahoo.com",
        "GB" | "UK" => "uk.search.yahoo.com",
        "BR" => "br.search.yahoo.com",
        "IN" => "in.search.yahoo.com",
        "ES" => "espanol.search.yahoo.com",
        "PH" => "ph.search.yahoo.com",
        "AR" => "ar.search.yahoo.com",
        "MX" => "mx.search.yahoo.com",
        "SG" => "sg.search.yahoo.com",
        "AU" => "au.search.yahoo.com",
        "NZ" => "nz.search.yahoo.com",
        "IE" => "ie.search.yahoo.com",
        "ZA" => "za.search.yahoo.com",
        "IT" => "it.search.yahoo.com",
        "NL" => "nl.search.yahoo.com",
        "BE" => "be.search.yahoo.com",
        "CH" => "ch.search.yahoo.com",
        "AT" => "at.search.yahoo.com",
        "SE" => "se.search.yahoo.com",
        "NO" => "no.search.yahoo.com",
        "DK" => "dk.search.yahoo.com",
        "FI" => "fi.search.yahoo.com",
        "GR" => "gr.search.yahoo.com",
        "TR" => "tr.search.yahoo.com",
        "MY" => "malaysia.search.yahoo.com",
        "ID" => "id.search.yahoo.com",
        "VN" => "vn.search.yahoo.com",
        "PL" => "pl.search.yahoo.com",
        "RO" => "ro.search.yahoo.com",
        _ => "search.yahoo.com",
    };
    let filter = ["p", "i", "r"][safesearch.as_u8() as usize];
    let cookie = format!("sB=v=1&vm={filter}&fl=1&vl=lang_{language}&pn=10&rw=new&userset=1");
    (host, cookie)
}

/// `&key=value` pairs for a URL.
pub(crate) fn url_args(args: &[(&str, String)]) -> String {
    args.iter()
        .map(|(key, value)| format!("&{key}={}", encode_query(value)))
        .collect()
}

/// Decode the redirect URL of a Bing result (`bing.com/ck/a?...&u=a1<base64>`).
pub fn decode_bing_url(url: &str) -> String {
    if !url.starts_with("https://www.bing.com/ck/a?") && !url.starts_with("https://bing.com/ck/a?")
    {
        return url.to_string();
    }
    let Some(parsed) = url::Url::parse(url).ok() else {
        return url.to_string();
    };
    let mut encoded = None;
    for (key, value) in parsed.query_pairs() {
        if key == "u" {
            encoded = Some(value.to_string());
            break;
        }
    }
    let Some(encoded) = encoded else {
        return url.to_string();
    };
    let Some(payload) = encoded.strip_prefix("a1") else {
        return url.to_string();
    };
    let padded = format!("{payload}{}", "=".repeat((4 - payload.len() % 4) % 4));
    use base64::Engine;
    match base64::engine::general_purpose::URL_SAFE.decode(padded.as_bytes()) {
        Ok(decoded) => String::from_utf8(decoded).unwrap_or_else(|_| url.to_string()),
        Err(_) => url.to_string(),
    }
}

/// Remove the Yahoo tracking redirect (`/RU=<url>/RK=...`).
pub fn decode_yahoo_url(url: &str) -> String {
    let Some(start) = url.find("/RU=").map(|index| index + 4) else {
        return url.to_string();
    };
    let Some(start) = url[start..].find("http").map(|index| start + index) else {
        return url.to_string();
    };
    let rest = &url[start..];
    let end = ["/RS", "/RK"]
        .iter()
        .filter_map(|ending| rest.find(ending))
        .min()
        .unwrap_or(rest.len());
    let decoded = &rest[..end];
    percent_encoding::percent_decode_str(decoded)
        .decode_utf8_lossy()
        .to_string()
}

/// Send the search request to the DuckDuckGo HTML endpoint.
async fn post_duckduckgo(ctx: &SearchContext, form: &[(&str, &str)]) -> EngineResult<String> {
    ctx.http
        .post_form(
            "https://html.duckduckgo.com/html/",
            form,
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Referer", "https://html.duckduckgo.com/"),
                (
                    "Accept",
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                ),
            ],
        )
        .await
}

/// Parse the result list of the DuckDuckGo HTML endpoint.
fn parse_duckduckgo_results(body: &str) -> Vec<SearchResult> {
    let document = html::parse(body);
    let mut results = Vec::new();
    for item in html::select_all(&document, "div.result") {
        // an ad (upstream skips them): its link is DuckDuckGo's own y.js
        if html::attr(&item, "class").is_some_and(|class| class.contains("result--ad")) {
            continue;
        }
        let Some(link) = html::select_first_in(&item, "a.result__a") else {
            continue;
        };
        let href = html::attr(&link, "href").unwrap_or_default();
        let url = html::ddg_redirect_url(&href)
            .or_else(|| {
                if href.starts_with("http") {
                    Some(href.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();
        if url.is_empty() || url.starts_with("https://duckduckgo.com/y.js") {
            continue;
        }
        let title = html::text(&link);
        let content = html::first_text_in(&item, "a.result__snippet").unwrap_or_default();
        let mut result = SearchResult::new(url, title, content);
        result.category = "general".into();
        results.push(result);
    }
    results
}

/// Remove the wiki markup from a Wikipedia snippet ("[[Rust]]" -> "Rust").
pub fn clean_wiki_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        rest = &rest[start + 2..];
        let Some(end) = rest.find("]]") else {
            break;
        };
        let link = &rest[..end];
        // "link|shown text" -> "shown text"
        let shown = match link.split_once('|') {
            Some((_, shown)) => shown,
            None => link,
        };
        out.push_str(shown);
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// DuckDuckGo (no-JavaScript HTML endpoint).
pub struct DuckDuckGoWeb {
    base: Base,
}

impl DuckDuckGoWeb {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for DuckDuckGoWeb {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "duckduckgo"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut form: Vec<(&str, String)> = vec![("q", ctx.query.clone())];
        form.push((
            "kl",
            duckduckgo_region(&self.base.traits, ctx.searxng_locale()),
        ));
        let time_range = match ctx.time_range {
            Some(sxn_core::TimeRange::Day) => "d",
            Some(sxn_core::TimeRange::Week) => "w",
            Some(sxn_core::TimeRange::Month) => "m",
            Some(sxn_core::TimeRange::Year) => "y",
            None => "",
        };
        if !time_range.is_empty() {
            form.push(("df", time_range.to_string()));
        }
        if ctx.pageno > 1 {
            form.push(("s", ((ctx.pageno - 1) * 30).to_string()));
        }

        let refs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let body = post_duckduckgo(ctx, &refs).await?;

        if body.contains("challenge-form") || body.contains("anomaly.js") {
            return Err(EngineError::Captcha);
        }

        let mut results = parse_duckduckgo_results(&body);
        if results.is_empty() {
            // DuckDuckGo sometimes only answers when the client visited the
            // start page before (the start page sets the session cookies).
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                ctx.http.get_text("https://html.duckduckgo.com/"),
            )
            .await;
            let body = post_duckduckgo(ctx, &refs).await?;
            results = parse_duckduckgo_results(&body);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Google (web).
pub struct GoogleWeb {
    base: Base,
}

impl GoogleWeb {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for GoogleWeb {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "google"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // no Accept-Language header: the capability is off, as upstream pops it
        let url = format!(
            "https://www.google.com/search?q={}&num=20{}&ie=utf8&oe=utf8&filter=0",
            encode_query(&ctx.query),
            url_args(&google_args(&self.base.traits, ctx.searxng_locale()))
        );
        let body = ctx.http.get_text(&url).await?;

        if body.contains("enablejs") || body.contains("consent.google.com") {
            return Err(EngineError::Captcha);
        }

        let document = html::parse(&body);
        let mut results = Vec::new();
        for item in html::select_all(&document, "div.g, div[data-hveid]") {
            let Some(link) = html::select_first_in(&item, "a[href]") else {
                continue;
            };
            let href = html::attr(&link, "href").unwrap_or_default();
            let url = if let Some(rest) = href.strip_prefix("/url?q=") {
                rest.split('&').next().unwrap_or("").to_string()
            } else if href.starts_with("http") {
                href.clone()
            } else {
                continue;
            };
            if url.is_empty() || url.contains("google.com/search") {
                continue;
            }
            let title = html::first_text_in(&item, "h3").unwrap_or_else(|| html::text(&link));
            let content = html::first_text_in(&item, "div[data-sncf], span.aCOpRe, div.VwiC3b")
                .unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
            if results.len() >= 20 {
                break;
            }
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Bing (web).
pub struct BingWeb {
    base: Base,
}

impl BingWeb {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for BingWeb {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "bing"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let first = (ctx.pageno - 1) * 10 + 1;
        let url = format!(
            "https://www.bing.com/search?q={}&count=20&first={}{}",
            encode_query(&ctx.query),
            first,
            url_args(&bing_args(&self.base.traits, ctx.searxng_locale()))
        );
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "li.b_algo") {
            let Some(link) = html::select_first_in(&item, "h2 a") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let url = decode_bing_url(&url);
            let title = html::text(&link);
            let content =
                html::first_text_in(&item, "div.b_caption p, .b_caption p, p.b_lineclamp2")
                    .unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Brave Search (web).
pub struct BraveWeb {
    base: Base,
}

impl BraveWeb {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for BraveWeb {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "brave"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut url = format!(
            "https://search.brave.com/search?q={}&source=web",
            encode_query(&ctx.query)
        );
        // upstream: the page is the offset, the time range `pd`, `pw`, ...
        if ctx.pageno > 1 {
            url.push_str(&format!("&offset={}", ctx.pageno - 1));
        }
        if let Some(range) = ctx.time_range_value() {
            url.push_str(&format!("&tf=p{}", &range[..1]));
        }

        let cookie = format!(
            "safesearch={}; {}",
            crate::brave::brave_safesearch(ctx.safesearch),
            brave_cookie(&self.base.traits, ctx.searxng_locale())
        );
        let body = ctx
            .http
            .get_text_with_headers(&url, &[("Cookie", &cookie)])
            .await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "div.snippet[data-type=\"web\"]") {
            let Some(link) = html::select_first_in(&item, "a[href]") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if !url.starts_with("http") {
                continue;
            }
            let title =
                html::first_text_in(&item, "div.title").unwrap_or_else(|| html::text(&link));
            let content = html::first_text_in(
                &item,
                "div.generic-snippet div.content, div.snippet-description",
            )
            .unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Startpage (web).
pub struct StartpageWeb {
    base: Base,
}

impl StartpageWeb {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for StartpageWeb {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "startpage"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let (language, region) = startpage_locale(&self.base.traits, ctx.searxng_locale());
        let cookie = format!(
            "preferences=languageEEE{language}N1Nlanguage_uiEEE{language}N1Nsearch_results_regionEEE{region}"
        );
        let body = ctx
            .http
            .post_form(
                "https://www.startpage.com/sp/search",
                &[
                    ("query", ctx.query.as_str()),
                    ("cat", "web"),
                    ("pl", "opensearch"),
                    ("language", language.as_str()),
                    ("lui", language.as_str()),
                    ("from", "0"),
                ],
                &[
                    ("Cookie", cookie.as_str()),
                    ("Content-Type", "application/x-www-form-urlencoded"),
                    (
                        "User-Agent",
                        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0",
                    ),
                    ("Referer", "https://www.startpage.com/"),
                ],
            )
            .await?;

        if body.contains("captcha") || body.contains("Startpage") && !body.contains("w-gl__result")
        {
            // the bot check page does not contain any result container
            if !body.contains("result-link") {
                return Err(EngineError::AccessDenied);
            }
        }

        let document = html::parse(&body);
        let mut results = Vec::new();
        for item in html::select_all(&document, "div.w-gl__result, div.result") {
            let Some(link) =
                html::select_first_in(&item, "a.result-link, a.w-gl__result-title, a[href]")
            else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if url.is_empty() || url.starts_with("#") {
                continue;
            }
            let title = html::text(&link);
            let content =
                html::first_text_in(&item, "p.w-gl__description, .description").unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Mojeek (web).
pub struct MojeekWeb {
    base: Base,
}

impl MojeekWeb {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for MojeekWeb {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "mojeek"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut url = format!(
            "https://www.mojeek.com/search?q={}",
            encode_query(&ctx.query)
        );
        if let Some(range) = ctx.time_range_value() {
            url.push_str(&format!("&t={range}"));
        }
        if ctx.pageno > 1 {
            url.push_str(&format!("&s={}", (ctx.pageno - 1) * 10));
        }
        let cookie = mojeek_cookie(&self.base.traits, ctx.searxng_locale());
        let body = ctx
            .http
            .get_text_with_headers(&url, &[("Cookie", &cookie)])
            .await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "ul.results-standard li, ul.results li") {
            let Some(link) = html::select_first_in(&item, "a.ob, h2 a") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            // upstream: the title is the heading (`a.ob` holds the host)
            let title = html::first_text_in(&item, "h2 a").unwrap_or_else(|| html::text(&link));
            let content = html::first_text_in(&item, "p.s").unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Wikipedia (search API).
pub struct Wikipedia {
    base: Base,
}

impl Wikipedia {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Wikipedia {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "wikipedia"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let netloc = wikipedia_netloc(&self.base.traits, ctx.searxng_locale());
        let url = format!(
            "https://{netloc}/w/api.php?action=query&list=search&srsearch={query}&format=json&srlimit=20&origin=*",
            query = encode_query(&ctx.query)
        );
        // upstream's request: the page of the query, title-cased when lower case
        let summary_url = format!(
            "https://{netloc}/api/rest_v1/page/summary/{}",
            encode_query(&wiki_title(&ctx.query))
        );

        #[derive(serde::Deserialize)]
        struct SearchResponse {
            query: Query,
        }
        #[derive(serde::Deserialize)]
        struct Query {
            search: Vec<SearchItem>,
        }
        #[derive(serde::Deserialize)]
        struct SearchItem {
            title: String,
            snippet: String,
            #[serde(rename = "pageid")]
            _page_id: u64,
        }

        let user_agent = [("User-Agent", ctx.http.searxng_useragent())];
        let summary = async {
            Ok::<_, EngineError>(
                optional_wikipedia_summary(
                    ctx.deadline,
                    ctx.http.get_any_status(&summary_url, &user_agent),
                )
                .await,
            )
        };
        let (response, summary) = tokio::try_join!(
            ctx.http
                .get_json_with_headers::<SearchResponse>(&url, &user_agent),
            summary
        )?;
        let mut results = Vec::new();
        for item in response.query.search {
            let url = format!(
                "https://{netloc}/wiki/{}",
                encode_query(&item.title.replace(' ', "_"))
            );
            let content = clean_wiki_markup(&html_to_text(&item.snippet));
            let mut result = SearchResult::new(url, item.title, content);
            result.category = "general".into();
            results.push(result);
        }

        let mut response = EngineResponse::with_results(results);
        // the panel is extra: no page (404), a bad title (400) or a failure
        // leaves the list alone
        if let Some(body) = summary {
            response
                .infoboxes
                .extend(wikipedia_infobox(&body, self.base.name()));
        }
        Ok(response)
    }
}

/// Keep the optional panel inside the search budget, leaving time to return
/// the primary results even when the summary endpoint does not answer.
async fn optional_wikipedia_summary(
    search_deadline: Option<tokio::time::Instant>,
    request: impl std::future::Future<Output = EngineResult<(u16, String)>>,
) -> Option<String> {
    use std::time::Duration;
    use tokio::time::{timeout_at, Instant};

    let now = Instant::now();
    let limit = now + Duration::from_secs(2);
    let deadline = search_deadline.map_or(limit, |deadline| {
        deadline
            .checked_sub(Duration::from_millis(50))
            .unwrap_or(now)
            .min(limit)
    });
    if deadline <= now {
        return None;
    }
    match timeout_at(deadline, request).await {
        Ok(Ok((200, body))) => Some(body),
        _ => None,
    }
}

#[cfg(test)]
mod wikipedia_summary_tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::{timeout_at, Instant};

    #[tokio::test]
    async fn a_stalled_summary_finishes_before_the_search_deadline() {
        let deadline = Instant::now() + Duration::from_millis(200);
        let summary = optional_wikipedia_summary(Some(deadline), std::future::pending());
        assert_eq!(timeout_at(deadline, summary).await.unwrap(), None);
    }
}

/// The title upstream asks the summary of: a query in lower case is
/// title-cased (Python's `str.title`: "albert einstein" -> "Albert Einstein").
pub fn wiki_title(query: &str) -> String {
    if query.chars().any(char::is_uppercase) {
        return query.to_string();
    }
    let mut title = String::with_capacity(query.len());
    let mut after_letter = false;
    for c in query.chars() {
        if after_letter {
            title.push(c);
        } else {
            title.extend(c.to_uppercase());
        }
        after_letter = c.is_alphabetic();
    }
    title
}

/// The knowledge panel of a page summary (upstream wikipedia.py, display
/// type `infobox`): only an article (`standard`), not a disambiguation page.
/// Its id is the article, like Wikidata's panel of the same entity, so the
/// two are merged.
pub fn wikipedia_infobox(body: &str, engine: &str) -> Option<Infobox> {
    let summary: serde_json::Value = serde_json::from_str(body).ok()?;
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_string();
    if summary["type"] != "standard" {
        return None;
    }
    let article = summary["content_urls"]["desktop"]["page"].as_str()?;
    let title = summary["titles"]["display"]
        .as_str()
        .or(summary["title"].as_str())
        .map(html_to_text)?;
    Some(Infobox {
        id: article.to_string(),
        engine: engine.to_string(),
        content: serde_json::json!({
            "label": title,
            "description": text(&summary["description"]),
            "abstract": text(&summary["extract"]),
            "image": summary["thumbnail"]["source"].as_str(),
            "url": article,
        }),
        urls: vec![InfoboxLink {
            url: article.to_string(),
            title: Some("Wikipedia".to_string()),
            description: None,
            engine: Some(engine.to_string()),
        }],
    })
}

/// MWMBl — a small independent search engine with a JSON API.
pub struct Mwmbl {
    base: Base,
}

impl Mwmbl {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Mwmbl {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "mwmbl"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://api.mwmbl.org/api/v1/search/?s={}&skip={}",
            encode_query(&ctx.query),
            (ctx.pageno - 1) * 20
        );

        #[derive(serde::Deserialize)]
        struct Span {
            value: String,
        }
        #[derive(serde::Deserialize)]
        struct Item {
            url: String,
            title: Vec<Span>,
            extract: Vec<Span>,
        }

        let user_agent = [("User-Agent", ctx.http.searxng_useragent())];
        let items: Vec<Item> = ctx.http.get_json_with_headers(&url, &user_agent).await?;
        let mut results = Vec::new();
        for item in items {
            let title = item
                .title
                .iter()
                .map(|s| s.value.as_str())
                .collect::<String>();
            let content = item
                .extract
                .iter()
                .map(|s| s.value.as_str())
                .collect::<String>();
            let mut result = SearchResult::new(item.url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Right Dao — an independent crawler.
pub struct RightDao {
    base: Base,
}

impl RightDao {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for RightDao {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "right_dao"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!("https://rightdao.com/search?q={}", encode_query(&ctx.query));
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "div.item") {
            let Some(link) = html::select_first_in(&item, "div.title a") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let title = html::text(&link);
            let content = clean_description(
                &html::first_text_in(&item, "div.description").unwrap_or_default(),
            );
            // Google's snippets: "Jul 13, 2022 - ..." gives the date
            let (date, content) = crate::fam_images::parse::cse_snippet(&content);
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            result.published_date = date;
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// The description of a result can be raw wikitext (the infobox of a
/// wikipedia page) — that is not a useful snippet.
pub fn clean_description(text: &str) -> String {
    let text = text.trim();
    if text.contains("{{") || text.contains("}}") {
        return String::new();
    }
    text.to_string()
}

/// Marginalia — the small web index.
pub struct Marginalia {
    base: Base,
}

impl Marginalia {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Marginalia {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "marginalia"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://search.marginalia.nu/search?query={}",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for link in html::select_all(&document, "h2 a[href]") {
            let url = html::attr(&link, "href").unwrap_or_default();
            if !url.starts_with("http") || url.contains("marginalia") {
                continue;
            }
            let title = html::text(&link);
            if title.is_empty() {
                continue;
            }
            let mut result = SearchResult::new(url, title, "");
            result.category = "general".into();
            results.push(result);
            if results.len() >= 20 {
                break;
            }
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Seznam (Czech search engine).
pub struct Seznam {
    base: Base,
}

impl Seznam {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Seznam {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "seznam"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://search.seznam.cz/?q={}&count=20",
            encode_query(&ctx.query)
        );
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for link in html::select_all(&document, "h3 a[href], a[data-e-a=\"heading\"][href]") {
            let url = html::attr(&link, "href").unwrap_or_default();
            if !url.starts_with("http") || url.contains("seznam.cz/?") {
                continue;
            }
            let title = html::text(&link);
            if title.is_empty() {
                continue;
            }
            let mut result = SearchResult::new(url, title, "");
            result.category = "general".into();
            results.push(result);
            if results.len() >= 20 {
                break;
            }
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Ecosia (Bing powered, eco friendly).
pub struct Ecosia {
    base: Base,
}

impl Ecosia {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Ecosia {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "ecosia"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut url = format!(
            "https://www.ecosia.org/search?q={}",
            encode_query(&ctx.query)
        );
        if let Some(range) = ctx.time_range_value() {
            url.push_str(&format!("&time={range}"));
        }
        let body = ctx.http.get_text(&url).await?;
        if body.contains("captcha") && !body.contains("result") {
            return Err(EngineError::Captcha);
        }
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "article.result, div.result") {
            let Some(link) = html::select_first_in(&item, "a.result__link, a[href^='http']") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if !url.starts_with("http") {
                continue;
            }
            let title = html::first_text_in(&item, "h2").unwrap_or_else(|| html::text(&link));
            let content = html::first_text_in(&item, "p").unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Yahoo (web).
pub struct Yahoo {
    base: Base,
}

impl Yahoo {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Yahoo {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "yahoo"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let (host, cookie) = yahoo_locale(ctx.searxng_locale(), ctx.safesearch);
        let mut url = format!(
            "https://{host}/search?p={}&ei=UTF-8&fr2=p%3As%2Cv%3Aw%2Cm%3Asb-top",
            encode_query(&ctx.query)
        );
        if let Some(range) = ctx.time_range_value() {
            let value = match range {
                "day" => "d",
                "week" => "w",
                "month" => "m",
                _ => "y",
            };
            url.push_str(&format!("&btf={value}"));
        }
        if ctx.pageno > 1 {
            url.push_str(&format!("&b={}", (ctx.pageno - 1) * 10 + 1));
        }

        let body = ctx
            .http
            .get_text_with_headers(&url, &[("Cookie", &cookie)])
            .await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "div.algo-sr, div.algo") {
            let href =
                html::select_first_in(&item, "div.compTitle a[href], h3 a[href], a[href^='http']")
                    .and_then(|link| html::attr(&link, "href"))
                    .unwrap_or_default();
            if href.is_empty() {
                continue;
            }
            let url = decode_yahoo_url(&href);
            if !url.starts_with("http") {
                continue;
            }
            let title = html::select_first_in(&item, "h3 a[aria-label]")
                .and_then(|link| html::attr(&link, "aria-label"))
                .or_else(|| html::first_text_in(&item, "a h3, h3"))
                .unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let content = html::first_text_in(&item, "div.compText, p.compText, div.compText p")
                .unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        let mut response = EngineResponse::with_results(results);
        for suggestion in html::select_all(&document, "div.AlsoTry table a, div.alsoTry a") {
            let text = html::text(&suggestion);
            if !text.is_empty() {
                response.suggestions.push(text);
            }
        }

        Ok(response)
    }
}

/// Presearch (independent index).
pub struct Presearch {
    base: Base,
}

impl Presearch {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for Presearch {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "presearch"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!(
            "https://presearch.com/search?q={}&page={}",
            encode_query(&ctx.query),
            ctx.pageno
        );
        let body = ctx.http.get_text(&url).await?;
        let document = html::parse(&body);

        let mut results = Vec::new();
        for item in html::select_all(&document, "div.result, div.search-result") {
            let Some(link) = html::select_first_in(&item, "a[href^='http']") else {
                continue;
            };
            let url = html::attr(&link, "href").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let title = html::first_text_in(&item, "h3, h2").unwrap_or_else(|| html::text(&link));
            let content = html::first_text_in(&item, "p").unwrap_or_default();
            let mut result = SearchResult::new(url, title, content);
            result.category = "general".into();
            results.push(result);
        }

        Ok(EngineResponse::with_results(results))
    }
}

/// Qwant (JSON API, upstream `qwant.py`): `qwant_categ` is `web` (the
/// default), `news`, `images` or `videos`.
pub struct Qwant {
    base: Base,
    categ: &'static str,
}

impl Qwant {
    pub fn new(settings: EngineSettings) -> Result<Self, String> {
        let wanted = crate::json_engine::setting(&settings, "qwant_categ");
        let wanted = wanted.as_deref().unwrap_or("web");
        let Some(categ) = ["web", "news", "images", "videos"]
            .into_iter()
            .find(|categ| *categ == wanted)
        else {
            return Err(format!(
                "qwant_categ: {wanted} is not web, news, images or videos"
            ));
        };
        Ok(Self {
            base: Base::new(settings),
            categ,
        })
    }

    /// The results of an answer of the API, whatever its HTTP status
    /// (upstream `qwant.response`).
    pub fn parse(status: u16, body: &str, categ: &str) -> EngineResult<Vec<SearchResult>> {
        use serde_json::Value;
        // upstream: a body that is no JSON is `{}`
        let answer: Value = serde_json::from_str(body).unwrap_or_default();
        let data = &answer["data"];
        if answer["status"] != "success" {
            if data["error_code"] == 24 {
                return Err(EngineError::TooManyRequests);
            }
            if !answer["url"].is_null() {
                // DataDome: a short pause before the next request
                return Err(EngineError::CaptchaFor(15));
            }
            if status == 403 {
                return Err(EngineError::AccessDenied);
            }
            return Err(EngineError::Other(format!(
                "qwant error {}",
                data["error_code"]
            )));
        }
        if !(200..300).contains(&status) {
            return Err(EngineError::Http(format!("HTTP {status}")));
        }
        let text = |item: &Value, key: &str| item[key].as_str().unwrap_or_default().to_string();
        // the web results are rows of a type, the others a list
        let items: Vec<&Value> = if categ == "web" {
            let rows = data["result"]["items"]["mainline"].as_array();
            rows.into_iter()
                .flatten()
                .filter(|row| row["type"].as_str().unwrap_or("web") == "web")
                .filter_map(|row| row["items"].as_array())
                .flatten()
                .collect()
        } else {
            data["result"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .collect()
        };

        let mut results = Vec::new();
        for item in items {
            let mut result =
                SearchResult::new(text(item, "url"), text(item, "title"), text(item, "desc"));
            // seconds, the news in milliseconds
            result.published_date = item["date"].as_i64().and_then(|date| {
                let time = if date > 100_000_000_000 {
                    jiff::Timestamp::from_millisecond(date).ok()
                } else {
                    jiff::Timestamp::from_second(date).ok()
                };
                time.map(|time| time.strftime("%Y-%m-%dT%H:%M:%S").to_string())
            });
            match categ {
                "news" => {
                    result.category = "news".into();
                    let picture = text(&item["media"][0]["pict"], "url");
                    result.thumbnail = Some(picture).filter(|url| !url.is_empty());
                }
                "images" => {
                    result.category = "images".into();
                    result.thumbnail = Some(text(item, "thumbnail")).filter(|url| !url.is_empty());
                    result.img_src = Some(text(item, "media")).filter(|url| !url.is_empty());
                    result.kind = ResultKind::Image(Image {
                        resolution: format!("{} x {}", item["width"], item["height"]),
                        img_format: text(item, "thumb_type"),
                        ..Default::default()
                    });
                }
                "videos" => {
                    result.category = "videos".into();
                    let mut parts = vec![text(item, "desc")];
                    for (label, key) in [("Source", "source"), ("Channel", "channel")] {
                        let value = text(item, key);
                        if !value.is_empty() {
                            parts.push(format!("{label}: {value}"));
                        }
                    }
                    parts.retain(|part| !part.is_empty());
                    result.content = parts.join(" // ");
                    // the s2 host answers "Please wait" from some countries
                    let thumbnail = text(item, "thumbnail").replacen(
                        "https://s2.qwant.com",
                        "https://s1.qwant.com",
                        1,
                    );
                    result.thumbnail = Some(thumbnail).filter(|url| !url.is_empty());
                    let seconds = item["duration"].as_u64().unwrap_or(0) / 1000;
                    result.kind = ResultKind::Video(Video {
                        length: if seconds > 0 {
                            format!("{}:{:02}", seconds / 60, seconds % 60)
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    });
                }
                _ => result.category = "general".into(),
            }
            results.push(result);
        }
        Ok(results)
    }
}

#[async_trait]
impl Engine for Qwant {
    fn supports_operators(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "qwant"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        // qwant's levels are SearXNG's: 0 off, 1 moderate, 2 strict
        let per_page = if self.categ == "images" { 50 } else { 10 };
        let url = format!(
            "https://api.qwant.com/v3/search/{categ}?t={categ}&q={}&count={per_page}&locale={}&offset={}&tgp=1&device=desktop&safesearch={}",
            encode_query(&ctx.query),
            encode_query(
                &self
                    .base
                    .traits
                    .get_region(ctx.searxng_locale(), Some("en_US"))
                    .unwrap_or_default()
            ),
            (ctx.pageno - 1) * per_page,
            ctx.safesearch.as_u8(),
            categ = self.categ,
        );
        let headers = [
            ("Accept", "application/json, text/plain, */*"),
            ("Origin", "https://www.qwant.com"),
            ("Referer", "https://www.qwant.com/"),
        ];
        // upstream `raise_for_httperror = False`: the answer decides
        let (status, body) = ctx.http.get_any_status(&url, &headers).await?;
        let mut results = Self::parse(status, &body, self.categ)?;
        for result in &mut results {
            result.engine = self.base.name().to_string();
        }
        Ok(EngineResponse::with_results(results))
    }
}

/// A tiny engine that returns a plain result — used by the tests to render
/// the result page with results that have no image or video fields.
pub struct DemoResults {
    base: Base,
}

impl DemoResults {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for DemoResults {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "demo_results"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut result = SearchResult::new(
            "https://example.com/page",
            format!("result for {}", ctx.query),
            "a plain result without image or video fields",
        );
        result.category = "general".into();
        let mut response = EngineResponse::with_results(vec![result]);
        if ctx.query == "related" {
            response.suggestions.push("related search example".into());
        }
        // the query "extras" also gets a correction and an infobox with links
        if ctx.query == "extras" {
            response.corrections.push("extra".into());
            response.infoboxes.push(sxn_core::model::Infobox {
                id: "extras".into(),
                engine: self.base.name().to_string(),
                content: serde_json::json!({ "label": "Extras" }),
                urls: vec![sxn_core::model::InfoboxLink {
                    url: "https://example.com/extras?utm_source=demo".into(),
                    title: Some("Extras homepage".into()),
                    description: None,
                    engine: None,
                }],
            });
        }
        // the query "abstract" gets a Wikipedia abstract without an infobox
        // (ddg definitions when Wikidata failed)
        if ctx.query == "abstract" {
            response.answers.push(Answer {
                answer: "Rust is a general-purpose programming language.".into(),
                url: Some("https://en.wikipedia.org/wiki/Rust_(programming_language)".into()),
                engine: self.base.name().to_string(),
                ..Default::default()
            });
        }
        Ok(response)
    }
}

/// A tiny engine that returns a static answer — useful for testing the
/// aggregation pipeline without hitting the network.
pub struct DemoOffline {
    base: Base,
}

impl DemoOffline {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }
}

#[async_trait]
impl Engine for DemoOffline {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "demo_offline"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let mut response = EngineResponse::default();
        response.answers.push(Answer {
            answer: format!("demo answer for {}", ctx.query),
            url: None,
            engine: self.base.name().to_string(),
            ..Default::default()
        });
        Ok(response)
    }
}

#[cfg(test)]
mod locale_tests {
    use super::*;

    #[test]
    fn duckduckgo_ads_are_no_results() {
        let body = r#"<div id="links">
          <div class="result results_links result--ad"><a class="result__a" href="https://duckduckgo.com/y.js?ad_domain=amazon.com&amp;u3=x">Paris at Amazon</a></div>
          <div class="result results_links"><a class="result__a" href="https://duckduckgo.com/y.js?ad_domain=tripadvisor.com">Paris trips</a></div>
          <div class="result results_links web-result"><a class="result__a" href="https://www.paris.fr/">Paris.fr</a><a class="result__snippet">La ville</a></div>
        </div>"#;
        let results = parse_duckduckgo_results(body);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://www.paris.fr/");
    }

    fn traits(name: &str) -> EngineTraits {
        let settings = EngineSettings {
            name: name.into(),
            ..Default::default()
        };
        EngineTraits::of(&settings).unwrap()
    }

    fn args(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn qwant_answers_are_parsed_like_upstream() {
        // the API is blocked from the test host (403, error_code 50): the
        // answers are upstream's format
        let web = r#"{"status":"success","data":{"result":{"items":{"mainline":[
            {"type":"ads","items":[{"url":"https://ad.example","title":"ad"}]},
            {"type":"web","items":[{"url":"https://www.rust-lang.org/","title":"Rust","desc":"A language"}]}]}}}}"#;
        let results = Qwant::parse(200, web, "web").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://www.rust-lang.org/");
        assert_eq!(results[0].content, "A language");

        let news = r#"{"status":"success","data":{"result":{"items":[{"url":"https://n.example/a",
            "title":"News","desc":"d","date":1700000000000,"media":[{"pict":{"url":"https://p.example/1.jpg"}}]}]}}}"#;
        let results = Qwant::parse(200, news, "news").unwrap();
        assert_eq!(
            results[0].published_date.as_deref(),
            Some("2023-11-14T22:13:20")
        );
        assert_eq!(
            results[0].thumbnail.as_deref(),
            Some("https://p.example/1.jpg")
        );

        let images = r#"{"status":"success","data":{"result":{"items":[{"url":"https://i.example/page",
            "title":"Image","thumbnail":"https://t.example/1","media":"https://i.example/1.png",
            "width":640,"height":480,"thumb_type":"png"}]}}}"#;
        let results = Qwant::parse(200, images, "images").unwrap();
        assert_eq!(
            results[0].img_src.as_deref(),
            Some("https://i.example/1.png")
        );
        let ResultKind::Image(image) = &results[0].kind else {
            panic!("not an image");
        };
        assert_eq!(image.resolution, "640 x 480");

        let videos = r#"{"status":"success","data":{"result":{"items":[{"url":"https://v.example/1",
            "title":"Video","desc":"","source":"YouTube","channel":"rust","duration":125000,
            "date":1700000000,"thumbnail":"https://s2.qwant.com/thumb"}]}}}"#;
        let results = Qwant::parse(200, videos, "videos").unwrap();
        assert_eq!(results[0].content, "Source: YouTube // Channel: rust");
        assert_eq!(
            results[0].thumbnail.as_deref(),
            Some("https://s1.qwant.com/thumb")
        );
        let ResultKind::Video(video) = &results[0].kind else {
            panic!("not a video");
        };
        assert_eq!(video.length, "2:05");

        // the errors (an error answer is read too): too many requests, a
        // captcha, access denied, anything else
        let error = |status, body: &str| Qwant::parse(status, body, "web").unwrap_err();
        assert!(matches!(
            error(403, r#"{"status":"error","data":{"error_code":24}}"#),
            EngineError::TooManyRequests
        ));
        assert!(matches!(
            error(
                403,
                r#"{"status":"error","url":"https://geo.captcha-delivery.com/x","data":{"error_code":27}}"#
            ),
            EngineError::CaptchaFor(15)
        ));
        assert!(matches!(
            error(403, r#"{"status":"error","data":{"error_code":50}}"#),
            EngineError::AccessDenied
        ));
        assert!(matches!(error(403, "<html>"), EngineError::AccessDenied));
        assert!(matches!(
            error(200, r#"{"status":"error","data":{"error_code":50}}"#),
            EngineError::Other(_)
        ));
        assert!(matches!(
            error(500, r#"{"status":"success","data":{}}"#),
            EngineError::Http(_)
        ));
    }

    #[test]
    fn the_locale_becomes_the_parameters_of_each_engine() {
        let google = traits("google");
        assert_eq!(
            google_args(&google, "de"),
            args(&[("hl", "de"), ("lr", "lang_de"), ("cr", "")])
        );
        assert_eq!(
            google_args(&google, "zh-TW"),
            args(&[("hl", "zh-TW"), ("lr", "lang_zh-TW"), ("cr", "countryTW")])
        );
        assert_eq!(
            google_args(&google, "all"),
            args(&[("hl", "ZZ"), ("lr", ""), ("cr", "")])
        );

        let bing = traits("bing");
        assert_eq!(
            bing_args(&bing, "de"),
            args(&[("setlang", "de"), ("cc", "de")])
        );
        assert_eq!(bing_args(&bing, "en"), args(&[("setlang", "en")]));
        assert!(bing_args(&bing, "all").is_empty());
        // bing images always sends cc, bing news the market (upstream)
        assert_eq!(
            bing_images_args(&traits("bing images"), "en"),
            args(&[("setlang", "en"), ("cc", "us")])
        );
        assert_eq!(
            bing_market(&traits("bing news"), "de").as_deref(),
            Some("de-de")
        );
        assert_eq!(bing_market(&traits("bing news"), "all"), None);

        let news = traits("google news");
        assert_eq!(
            google_news_args(&news, "all"),
            args(&[("hl", "en-US"), ("gl", "US"), ("ceid", "US:en")])
        );
        assert_eq!(
            google_news_args(&news, "de"),
            args(&[("hl", "de"), ("gl", "DE"), ("ceid", "DE:de")])
        );
        assert_eq!(
            google_news_args(&news, "fr-BE"),
            args(&[("hl", "fr"), ("gl", "BE"), ("ceid", "BE:fr")])
        );
        assert_eq!(
            google_news_args(&news, "en-GB"),
            args(&[("hl", "en-GB"), ("gl", "GB"), ("ceid", "GB:en")])
        );
        assert_eq!(google_news_args(&news, "zh-TW")[2].1, "TW:zh-Hant");

        let duckduckgo = traits("duckduckgo");
        assert_eq!(duckduckgo_region(&duckduckgo, "de"), "de-de");
        assert_eq!(duckduckgo_region(&duckduckgo, "fr-CA"), "ca-fr");
        assert_eq!(duckduckgo_region(&duckduckgo, "all"), "wt-wt");

        assert_eq!(
            brave_cookie(&traits("brave"), "de"),
            "country=de; ui_lang=de-de; useLocation=0; summarizer=0"
        );
        assert_eq!(
            startpage_locale(&traits("startpage"), "de"),
            ("deutsch".to_string(), "de_DE".to_string())
        );
        assert_eq!(startpage_locale(&traits("startpage"), "all").0, "english");
        let wikipedia = traits("wikipedia");
        assert_eq!(wikipedia_netloc(&wikipedia, "de-AT"), "de.wikipedia.org");
        assert_eq!(wikipedia_netloc(&wikipedia, "zh-TW"), "zh.wikipedia.org");
        assert_eq!(wikipedia_netloc(&wikipedia, "all"), "en.wikipedia.org");
        let mojeek = traits("mojeek");
        assert_eq!(mojeek_cookie(&mojeek, "de"), "lb=de; arc=de");
        assert_eq!(mojeek_cookie(&mojeek, "all"), "lb=; arc=none");
        assert_eq!(
            traits("qwant").get_region("de", Some("en_US")).as_deref(),
            Some("de_DE")
        );

        let (host, cookie) = yahoo_locale("de-DE", sxn_core::SafeSearch::Off);
        assert_eq!(host, "de.search.yahoo.com");
        assert_eq!(cookie, "sB=v=1&vm=p&fl=1&vl=lang_de&pn=10&rw=new&userset=1");
        let (host, cookie) = yahoo_locale("zh", sxn_core::SafeSearch::Strict);
        assert_eq!(host, "search.yahoo.com");
        assert!(cookie.contains("vm=r") && cookie.contains("vl=lang_zh_chs"));
    }
}
