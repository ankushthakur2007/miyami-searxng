//! The engines of the family "images": images (stock images, icons, image search).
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
//! All modules share one engine, [`Images`]: [`Images::request`] builds the
//! request of a search (upstream's `request()`), [`Images::parse`] reads the
//! answer (upstream's `response()`); both are pure, the tests call them with
//! saved answers.  A module that needs a key of the site first (pexels,
//! google_cse, artstation, giphy) fetches it once and keeps it a while.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Method;
use serde_json::{json, Value};

use sxn_core::engine::{
    Capabilities, Engine, EngineError, EngineResponse, EngineResult, SearchContext,
};
use sxn_core::model::{SafeSearch, SearchResult, TimeRange};
use sxn_core::settings::EngineSettings;
use sxn_core::util::encode_query;

use crate::general::{google_args, Base};
use crate::html;
use crate::json_engine::setting;

pub(crate) mod parse;
use parse::{json, str_of};

/// The upstream modules of this family (the fixture coverage guard).
pub(crate) fn modules() -> impl Iterator<Item = &'static str> {
    MODULES.iter().map(|(name, ..)| *name)
}

/// The engine of an upstream module of this family (`None`: not this family).
pub(crate) fn build(
    engine_type: &str,
    settings: &EngineSettings,
) -> Option<Result<Arc<dyn Engine>, String>> {
    let engine = Images::new(engine_type, settings.clone())?;
    Some(engine.map(|engine| Arc::new(engine) as Arc<dyn Engine>))
}

/// What the module supports (`None`: not this family, or the defaults).
pub(crate) fn capabilities(engine_type: &str) -> Option<Capabilities> {
    module(engine_type).map(|(_, _, _, capabilities)| *capabilities)
}

/// The default categories of the module (`None`: not this family).
pub(crate) fn categories(engine_type: &str) -> Option<&'static [&'static str]> {
    module(engine_type).map(|(_, _, categories, _)| *categories)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Module {
    Px500,
    Www1x,
    Pexels,
    Picjumbo,
    Pinterest,
    ShopifyStock,
    Stocksnap,
    Unsplash,
    GoogleCse,
    FlickrNoapi,
    Artic,
    Artstation,
    Imgur,
    Ipernity,
    Giphy,
    Pixabay,
    Findthatmeme,
    Frinkiac,
    Flaticon,
    Iconify,
    Lucide,
    MaterialIcons,
    Uxwing,
    Selfhst,
    Devicons,
    Magnific,
    Emojipedia,
}

const STOCK: &[&str] = &["stock images"];
const IMAGES: &[&str] = &["images"];
const ICONS: &[&str] = &["images", "icons"];

/// Upstream's module attributes `paging`, `time_range_support`, `safesearch`.
const fn caps(paging: bool, time_range_support: bool, safesearch: bool) -> Capabilities {
    Capabilities {
        paging,
        max_page: 0,
        safesearch,
        time_range_support,
        send_accept_language_header: true,
    }
}

const PAGING: Capabilities = caps(true, false, false);
const NONE: Capabilities = caps(false, false, false);

/// The modules: upstream name, categories, capabilities.
#[rustfmt::skip]
const MODULES: &[ModuleInfo] = &[
    ("500px", Module::Px500, STOCK, PAGING),
    ("www1x", Module::Www1x, STOCK, NONE),
    ("pexels", Module::Pexels, STOCK, caps(true, true, false)),
    ("picjumbo", Module::Picjumbo, STOCK, PAGING),
    ("pinterest", Module::Pinterest, IMAGES, PAGING),
    ("shopify_stock", Module::ShopifyStock, STOCK, PAGING),
    ("stocksnap", Module::Stocksnap, STOCK, PAGING),
    ("unsplash", Module::Unsplash, STOCK, PAGING),
    ("google_cse", Module::GoogleCse, &["general", "web"],
        Capabilities { max_page: 5, ..caps(true, true, true) }),
    ("flickr_noapi", Module::FlickrNoapi, IMAGES, caps(true, true, false)),
    ("artic", Module::Artic, IMAGES, PAGING),
    ("artstation", Module::Artstation, IMAGES, PAGING),
    ("imgur", Module::Imgur, IMAGES, caps(true, true, false)),
    ("ipernity", Module::Ipernity, IMAGES, PAGING),
    ("giphy", Module::Giphy, IMAGES, PAGING),
    ("pixabay", Module::Pixabay, IMAGES, caps(true, true, true)),
    ("findthatmeme", Module::Findthatmeme, IMAGES, PAGING),
    ("frinkiac", Module::Frinkiac, IMAGES, NONE),
    ("flaticon", Module::Flaticon, ICONS, PAGING),
    ("iconify", Module::Iconify, ICONS, PAGING),
    ("lucide", Module::Lucide, ICONS, NONE),
    ("material_icons", Module::MaterialIcons, ICONS, NONE),
    ("uxwing", Module::Uxwing, ICONS, NONE),
    ("selfhst", Module::Selfhst, ICONS, NONE),
    ("devicons", Module::Devicons, ICONS, NONE),
    ("magnific", Module::Magnific, STOCK, PAGING),
    ("emojipedia", Module::Emojipedia, &[], NONE),
];

/// An upstream module: its name, categories and capabilities.
type ModuleInfo = (&'static str, Module, &'static [&'static str], Capabilities);

fn module(name: &str) -> Option<&'static ModuleInfo> {
    MODULES.iter().find(|(module, ..)| *module == name)
}

/// The request of a search (upstream's `params`).
#[derive(Debug, Default)]
pub struct Request {
    pub url: String,
    /// The JSON body of a POST request (`None`: a GET request).
    pub json: Option<String>,
    pub headers: Vec<(&'static str, String)>,
}

/// The image engines (one upstream module each).
pub struct Images {
    base: Base,
    module: Module,
    /// The module parameter: `google_categ`, `pixabay_type`, `giphy_categ`,
    /// `free_images_only` (magnific).
    param: String,
    /// The key fetched from the site, and until when it is used.
    token: Mutex<Option<(Vec<String>, Instant)>>,
    /// pinterest: the bookmark of a page (query, page number); upstream
    /// passes it through the `engine_data` of the result page.
    bookmarks: Mutex<HashMap<(String, usize), String>>,
}

impl Images {
    /// The engine of the upstream module `module` (`None`: not an image module).
    pub fn new(module_name: &str, settings: EngineSettings) -> Option<Result<Self, String>> {
        let (_, module, ..) = module(module_name)?;
        let get = |key: &str, default: &str| {
            setting(&settings, key).unwrap_or_else(|| default.to_string())
        };
        let param = match module {
            Module::GoogleCse => get("google_categ", ""),
            Module::Giphy => get("giphy_categ", "gifs"),
            Module::Pixabay => get("pixabay_type", "images"),
            Module::Magnific => get("free_images_only", "True"),
            _ => String::new(),
        };
        let valid = match module {
            Module::GoogleCse => matches!(param.as_str(), "" | "image"),
            Module::Giphy => matches!(param.as_str(), "gifs" | "stickers" | "clips"),
            _ => true,
        };
        if !valid {
            return Some(Err(format!("invalid {module_name} category: {param}")));
        }
        Some(Ok(Self {
            base: Base::new(settings),
            module: *module,
            param,
            token: Mutex::new(None),
            bookmarks: Mutex::new(HashMap::new()),
        }))
    }

    /// The request of a search; `token` is the key of the site ([`cse_token`]
    /// for google_cse, the api key of pexels / giphy, the CSRF token of
    /// artstation).
    pub fn request(&self, ctx: &SearchContext, token: &[String]) -> Request {
        let query = ctx.query.as_str();
        let page = ctx.pageno.max(1);
        let token = |index: usize| token.get(index).cloned().unwrap_or_default();
        let get = |url: String| Request {
            url,
            ..Default::default()
        };
        match self.module {
            Module::Px500 => {
                // the cursor is base64("pos-<offset - 1>") (Python's base64 codec adds a newline)
                let cursor = base64(&format!("pos-{}", (page as i64 - 1) * 30 - 1)) + "\n";
                let body = json!({
                    "operationName": "searchResource",
                    "variables": {
                        "after": cursor, "first": 30, "keyword": query,
                        "resourceTypes": ["PHOTO"], "sort": "RELEVANCE", "type": "TEXT",
                    },
                    "query": PX500_QUERY,
                });
                Request {
                    url: "https://api-neo.500px.com/graphql".into(),
                    json: Some(body.to_string()),
                    ..Default::default()
                }
            }
            Module::Www1x => get(format!(
                "https://1x.com/backend/search.php?{}",
                qs(&[("q", query)])
            )),
            Module::Pexels => {
                let page = page.to_string();
                let mut args = vec![("query", query), ("page", page.as_str()), ("per_page", "20")];
                if let Some(range) = ctx.time_range {
                    args.push(("date_from", time_range(range, PEXELS_TIME_RANGES)));
                }
                Request {
                    url: format!("{PEXELS}/en-us/api/v3/search/photos?{}", qs(&args)),
                    headers: vec![("secret-key", token(0))],
                    ..Default::default()
                }
            }
            Module::Picjumbo => get(format!(
                "https://picjumbo.com/search/{}/page/{page}",
                encode_query(query)
            )),
            Module::Pinterest => {
                let bookmark = ctx.params.get("bookmark").cloned().or_else(|| {
                    let bookmarks = self.bookmarks.lock().unwrap_or_else(|e| e.into_inner());
                    bookmarks.get(&(ctx.query.clone(), page)).cloned()
                });
                // upstream: `json.dumps(args)` in the URL
                let data = format!(
                    r#"{{"options": {{"query": {}, "bookmarks": [{}]}}, "context": {{}}}}"#,
                    Value::from(query),
                    Value::from(bookmark.unwrap_or_default())
                );
                Request {
                    url: format!(
                        "{PINTEREST}/resource/BaseSearchResource/get/?data={}",
                        encode_query(&data)
                    ),
                    headers: vec![
                        ("X-Requested-With", "XMLHttpRequest".into()),
                        ("X-Pinterest-AppState", "active".into()),
                        ("X-Pinterest-Source-Url", "/ideas/".into()),
                        ("X-Pinterest-PWS-Handler", "www/ideas.js".into()),
                    ],
                    ..Default::default()
                }
            }
            Module::ShopifyStock => get(format!(
                "{SHOPIFY}/stock-photos/photos/search?{}",
                qs(&[("q", query), ("page", &page.to_string())])
            )),
            Module::Stocksnap => get(format!(
                "{STOCKSNAP}/api/search-photos/{}/relevance/desc/{page}",
                encode_query(query)
            )),
            Module::Unsplash => Request {
                url: format!(
                    "https://unsplash.com/napi/search/photos?{}",
                    qs(&[("query", query), ("page", &page.to_string()), ("per_page", "20")])
                ),
                headers: vec![("User-Agent", ctx.http.searxng_useragent().to_string())],
                ..Default::default()
            },
            Module::GoogleCse => self.google_cse_request(ctx, &token(0), &token(1), &token(2)),
            Module::FlickrNoapi => {
                let mut url = format!(
                    "https://www.flickr.com/search?{}&page={page}",
                    qs(&[("text", query)])
                );
                if let Some(range) = ctx.time_range {
                    const DAY: i64 = 60 * 60 * 24;
                    let seconds = match range {
                        TimeRange::Day => DAY,
                        TimeRange::Week => DAY * 7,
                        TimeRange::Month => DAY * 7 * 4,
                        TimeRange::Year => DAY * 7 * 52,
                    };
                    // upstream swaps the two dates (and finds nothing)
                    let now = jiff::Timestamp::now().as_second();
                    url.push_str(&format!(
                        "&min_upload_date={}&max_upload_date={now}",
                        now - seconds
                    ));
                }
                get(url)
            }
            Module::Artic => get(format!(
                "https://api.artic.edu/api/v1/artworks/search?{}",
                qs(&[
                    ("q", query),
                    ("page", &page.to_string()),
                    (
                        "fields",
                        "id,title,artist_display,medium_display,image_id,date_display,dimensions,artist_titles",
                    ),
                    ("limit", "20"),
                ])
            )),
            Module::Artstation => Request {
                url: "https://www.artstation.com/api/v2/search/projects.json".into(),
                json: Some(
                    json!({
                        "query": query, "page": page, "per_page": 20,
                        "sorting": "relevance", "pro_first": 1,
                    })
                    .to_string(),
                ),
                // the private token is a cookie of the network
                headers: vec![("PUBLIC-CSRF-TOKEN", token(0))],
            },
            Module::Imgur => get(format!(
                "{IMGUR}/search/score/{}?{}",
                ctx.time_range.map_or("all", TimeRange::as_str),
                qs(&[("q", query), ("qs", "thumbs"), ("p", &(page - 1).to_string())])
            )),
            Module::Ipernity => get(format!(
                "{IPERNITY}/search/photo/@/page:{page}:10?q={}",
                quote_plus(query)
            )),
            Module::Giphy => get(format!(
                "https://api.giphy.com/v1/{}/search?{}",
                self.param,
                qs(&[
                    ("q", query),
                    ("api_key", &token(0)),
                    ("limit", "15"),
                    ("offset", &((page - 1) * 15).to_string()),
                    ("type", &self.param),
                ])
            )),
            Module::Pixabay => {
                let page = page.to_string();
                let mut args = vec![("pagi", page.as_str())];
                if let Some(range) = ctx.time_range {
                    args.push(("date", time_range(range, PIXABAY_TIME_RANGES)));
                }
                let rated = match ctx.safesearch {
                    SafeSearch::Off => "off",
                    _ => "1",
                };
                Request {
                    url: format!(
                        "{PIXABAY}/{}/search/{}/?{}",
                        self.param,
                        quote_plus(query),
                        qs(&args)
                    ),
                    headers: vec![
                        (
                            "User-Agent",
                            format!("{} Pixabay", sxn_core::http::random_user_agent()),
                        ),
                        ("Accept", "application/json".into()),
                        ("x-bootstrap-cache-miss", "1".into()),
                        ("x-fetch-bootstrap", "1".into()),
                        ("Cookie", format!("g_rated={rated}")),
                    ],
                    ..Default::default()
                }
            }
            Module::Findthatmeme => Request {
                url: "https://findthatmeme.com/api/v1/search".into(),
                json: Some(json!({"search": query, "offset": (page - 1) * 50}).to_string()),
                ..Default::default()
            },
            Module::Frinkiac => get(format!(
                "{FRINKIAC}api/search?{}",
                qs(&[("q", query)])
            )),
            Module::Flaticon => Request {
                url: format!(
                    "{FLATICON}/ajax/search/{page}?{}",
                    qs(&[("word", query)])
                ),
                headers: vec![
                    ("Referer", format!("{FLATICON}/search?word={}", encode_query(query))),
                    ("X-Requested-With", "XMLHttpRequest".into()),
                ],
                ..Default::default()
            },
            Module::Iconify => get(format!(
                "{ICONIFY}/search?{}",
                qs(&[
                    ("query", query),
                    ("start", &((page - 1) * 20).to_string()),
                    ("limit", "20"),
                ])
            )),
            Module::Lucide => get(format!("{LUCIDE}/tags.json")),
            Module::MaterialIcons => get(
                "https://fonts.google.com/metadata/icons?key=material_symbols&incomplete=true"
                    .into(),
            ),
            Module::Uxwing => get(format!("https://uxwing.com/?s={}", quote_plus(query))),
            Module::Selfhst => get(format!("{SELFHST}/index.json")),
            Module::Devicons => get(format!("{DEVICONS}/devicon.json")),
            Module::Magnific => {
                let page = page.to_string();
                let mut args = vec![
                    ("term", query),
                    ("filters[ai-generated][excluded]", "1"),
                    ("page", page.as_str()),
                    ("locale", "en"),
                ];
                if self.param == "True" {
                    args.push(("filters[license]", "free"));
                }
                Request {
                    url: format!("{MAGNIFIC}/api/regular/search?{}", qs(&args)),
                    headers: vec![("Referer", format!("{MAGNIFIC}/search"))],
                    ..Default::default()
                }
            }
            Module::Emojipedia => get(format!(
                "https://emojipedia.org/search?{}",
                qs(&[("q", query)])
            )),
        }
    }

    /// google_cse: `cse_tok`, `cselibv`, `exp` of the token ([`cse_token`]).
    fn google_cse_request(
        &self,
        ctx: &SearchContext,
        cse_tok: &str,
        cselibv: &str,
        exp: &str,
    ) -> Request {
        let locale = ctx.searxng_locale();
        let traits = &self.base.traits;
        let hl = google_args(traits, locale)
            .into_iter()
            .find(|(key, _)| *key == "hl")
            .map(|(_, hl)| hl)
            .unwrap_or_default();
        let safe = match ctx.safesearch {
            SafeSearch::Off => "off",
            SafeSearch::Moderate => "medium",
            SafeSearch::Strict => "high",
        };
        let mut args: Vec<(&str, String)> = vec![
            ("rsz", "filtered_cse".into()),
            ("num", "20".into()),
            ("hl", hl),
            ("cselibv", cselibv.into()),
            ("cx", CSE_CX.into()),
            ("q", ctx.query.clone()),
            ("safe", safe.into()),
            ("cse_tok", cse_tok.into()),
            ("callback", "_".into()),
            ("rurl", String::new()),
            ("searchtype", self.param.clone()),
        ];
        if let Some(range) = ctx.time_range {
            let days = match range {
                TimeRange::Day => 1,
                TimeRange::Week => 7,
                TimeRange::Month => 30,
                TimeRange::Year => 365,
            };
            let end = jiff::Timestamp::now();
            let start = end - jiff::SignedDuration::from_hours(days * 24);
            args.push((
                "sort",
                format!(
                    "date:r:{}:{}",
                    start.strftime("%Y%m%d"),
                    end.strftime("%Y%m%d")
                ),
            ));
        }
        if let Some(country) = traits
            .get_region(locale, traits.all_locale.as_deref())
            .filter(|country| country != "ZZ")
        {
            args.push(("gl", country));
        }
        if !exp.is_empty() {
            args.push(("exp", exp.into()));
        }
        if ctx.pageno > 1 {
            args.push(("start", ((ctx.pageno - 1) * 20).to_string()));
        }
        let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Request {
            url: format!("https://cse.google.com/cse/element/v1?{}", qs(&args)),
            headers: vec![
                ("Accept", "*/*".into()),
                ("Cookie", "CONSENT=YES+".into()),
                ("Referer", "https://cse.google.com/".into()),
            ],
            ..Default::default()
        }
    }

    /// The results of an answer of the site.
    pub fn parse(&self, body: &str, query: &str) -> EngineResult<Vec<SearchResult>> {
        let results = match self.module {
            Module::Px500 => parse::px500(&json(body)?),
            Module::Www1x => parse::www1x(body),
            Module::Pexels => parse::pexels(&json(body)?),
            Module::Picjumbo => parse::picjumbo(body),
            Module::Pinterest => parse::pinterest(&json(body)?),
            Module::ShopifyStock => parse::shopify_stock(body),
            Module::Stocksnap => parse::stocksnap(&json(body)?),
            Module::Unsplash => parse::unsplash(&json(body)?),
            Module::GoogleCse => return parse::google_cse(body, self.param == "image"),
            Module::FlickrNoapi => parse::flickr(body),
            Module::Artic => parse::artic(&json(body)?),
            Module::Artstation => parse::artstation(&json(body)?),
            Module::Imgur => parse::imgur(body),
            Module::Ipernity => parse::ipernity(body),
            Module::Giphy => parse::giphy(&json(body)?),
            // a redirect (upstream does not follow it): no results
            Module::Pixabay if !body.trim_start().starts_with('{') => Vec::new(),
            Module::Pixabay => parse::pixabay(&json(body)?),
            Module::Findthatmeme => parse::findthatmeme(&json(body)?),
            Module::Frinkiac => parse::frinkiac(&json(body)?),
            Module::Flaticon => parse::flaticon(&json(body)?),
            Module::Iconify => parse::iconify(&json(body)?),
            Module::Lucide => parse::lucide(&json(body)?, query),
            Module::MaterialIcons => {
                parse::material_icons(&json(body.get(5..).unwrap_or(body))?, query)
            }
            Module::Uxwing => parse::uxwing(body),
            Module::Selfhst => parse::selfhst(&json(body)?, query),
            Module::Devicons => parse::devicons(&json(body)?, query),
            Module::Magnific => parse::magnific(&json(body)?),
            Module::Emojipedia => parse::emojipedia(body),
        };
        Ok(results)
    }

    /// The key of the site, fetched once and kept a while.
    async fn token(&self, ctx: &SearchContext) -> EngineResult<Vec<String>> {
        let lifetime = match self.module {
            Module::Pexels | Module::GoogleCse | Module::Artstation => 3600,
            Module::Giphy => 6 * 3600,
            _ => return Ok(Vec::new()),
        };
        if let Some((token, until)) = &*self.token.lock().unwrap_or_else(|e| e.into_inner()) {
            if *until > Instant::now() {
                return Ok(token.clone());
            }
        }
        let token = match self.module {
            // upstream falls back to its own key when the site hides it
            Module::Pexels => script_keys(ctx, PEXELS, &[("Referer", PEXELS)], &PEXELS_KEY_RE)
                .await
                .map(|keys| keys[..1].to_vec())
                .unwrap_or_else(|_| vec![PEXELS_KEY.to_string()]),
            Module::GoogleCse => {
                let script = ctx
                    .http
                    .get_text(&format!("https://www.google.com/cse/cse.js?cx={CSE_CX}"))
                    .await?;
                cse_token(&script).ok_or(EngineError::Other("failed to obtain cse token".into()))?
            }
            Module::Artstation => {
                // the answer sets the cookie PRIVATE-CSRF-TOKEN (kept by the network)
                let answer = ctx
                    .http
                    .request(
                        Method::POST,
                        "https://www.artstation.com/api/v2/csrf_protection/token.json",
                        &[],
                        None,
                        &[],
                    )
                    .await?;
                let token = str_of(&json(&answer)?["public_csrf_token"]);
                vec![token]
            }
            _ => {
                // upstream picks one of the keys at random
                let keys = script_keys(ctx, GIPHY, &[], &GIPHY_KEY_RE).await?;
                let pick = jiff::Timestamp::now().subsec_nanosecond() as usize;
                vec![keys[pick % keys.len()].clone()]
            }
        };
        *self.token.lock().unwrap_or_else(|e| e.into_inner()) = Some((
            token.clone(),
            Instant::now() + Duration::from_secs(lifetime),
        ));
        Ok(token)
    }
}

#[async_trait]
impl Engine for Images {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        MODULES
            .iter()
            .find(|(_, module, ..)| *module == self.module)
            .map_or("", |(name, ..)| name)
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let token = self.token(ctx).await?;
        let request = self.request(ctx, &token);
        // magnific: not the response cache, it would keep the bot check page
        let cached = self.module != Module::Magnific;
        let mut body = fetch(ctx, &request, cached).await?;
        if self.module == Module::Magnific && body.trim_start().starts_with('<') {
            // the bot check of the site: a sum to compute, then the search again
            let (verify, pow) = magnific_challenge(&body).ok_or(EngineError::Captcha)?;
            let answer = json!({"bm-verify": verify, "pow": pow}).to_string();
            let url = format!("{MAGNIFIC}/_sec/verify?provider=interstitial");
            let headers = [("Content-Type", "application/json")];
            ctx.http
                .request(Method::POST, &url, &headers, Some(answer), &[])
                .await?;
            body = fetch(ctx, &request, false).await?;
            if body.trim_start().starts_with('<') {
                return Err(EngineError::Captcha);
            }
        }
        let mut response = EngineResponse::with_results(self.parse(&body, &ctx.query)?);
        if self.module == Module::Pinterest {
            if let Some(bookmark) = json(&body).ok().and_then(|data| {
                data["resource_response"]["bookmark"]
                    .as_str()
                    .map(String::from)
            }) {
                let mut bookmarks = self.bookmarks.lock().unwrap_or_else(|e| e.into_inner());
                if bookmarks.len() > 1000 {
                    bookmarks.clear();
                }
                bookmarks.insert((ctx.query.clone(), ctx.pageno + 1), bookmark.clone());
                response.engine_data.insert("bookmark".into(), bookmark);
            }
        }
        Ok(response)
    }
}

/// Send a request: a POST of its JSON body, else a GET (from the response
/// cache if `cached`).
async fn fetch(ctx: &SearchContext, request: &Request, cached: bool) -> EngineResult<String> {
    let mut headers: Vec<(&str, &str)> = request
        .headers
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    match &request.json {
        Some(body) => {
            headers.push(("Content-Type", "application/json"));
            ctx.http
                .request(
                    Method::POST,
                    &request.url,
                    &headers,
                    Some(body.clone()),
                    &[],
                )
                .await
        }
        None if cached => ctx.http.get_text_with_headers(&request.url, &headers).await,
        None => {
            ctx.http
                .request(Method::GET, &request.url, &headers, None, &[])
                .await
        }
    }
}

/// The keys (`pattern`'s first group) in the first script of a page that
/// has some (pexels, giphy).
async fn script_keys(
    ctx: &SearchContext,
    page: &str,
    headers: &[(&str, &str)],
    pattern: &Regex,
) -> EngineResult<Vec<String>> {
    let body = ctx.http.get_text_with_headers(page, headers).await?;
    let scripts: Vec<String> = {
        let document = html::parse(&body);
        html::select_all(&document, "script[src]")
            .iter()
            .filter_map(|script| html::attr(script, "src"))
            .map(|src| html::absolute(page, &src))
            .collect()
    };
    for script in scripts {
        let script = ctx.http.get_text(&script).await?;
        let keys: Vec<String> = pattern
            .captures_iter(&script)
            .map(|captures| captures[1].to_string())
            .collect();
        if !keys.is_empty() {
            return Ok(keys);
        }
    }
    Err(EngineError::Other("failed to extract the api key".into()))
}

/// google_cse: `[cse_tok, cselibv, exp]` of the `cse.js` script.
pub fn cse_token(script: &str) -> Option<Vec<String>> {
    let start = script.rfind("({")?;
    let end = script.rfind("});")?;
    let options: Value = serde_json::from_str(script.get(start + 1..end + 1)?).ok()?;
    let token = str_of(&options["cse_token"]);
    if token.is_empty() {
        return None;
    }
    let exp: Vec<&str> = options["exp"]
        .as_array()
        .map(|exp| exp.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    Some(vec![
        token,
        str_of(&options["cselibVersion"]),
        exp.join(","),
    ])
}

/// magnific: the `bm-verify` token and the answer (the sum of the numbers of
/// the first script) of the bot check page.
pub fn magnific_challenge(page: &str) -> Option<(String, u64)> {
    static VERIFY: Lazy<Regex> = Lazy::new(|| Regex::new(r#""bm-verify":\s*"(.*?)""#).unwrap());
    static NUMBER: Lazy<Regex> = Lazy::new(|| Regex::new(r"\d+").unwrap());
    let verify = VERIFY.captures(page)?[1].to_string();
    let document = html::parse(page);
    let script: String = html::select_first(&document, "script")
        .map(|script| script.text().collect())
        .unwrap_or_default();
    let pow = NUMBER
        .find_iter(&script)
        .filter_map(|number| number.as_str().parse::<u64>().ok())
        .sum();
    Some((verify, pow))
}

// ------------------------------------------------------------------ sites --

const PEXELS: &str = "https://www.pexels.com";
/// Upstream's key when the site hides its own.
const PEXELS_KEY: &str = "H2jk9uKnhRmL6WPwh89zBezWvr";
static PEXELS_KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#""secret-key":\s*"(.*?)""#).unwrap());
const PEXELS_TIME_RANGES: [&str; 4] = ["last_24_hours", "last_week", "last_month", "last_year"];
const PINTEREST: &str = "https://www.pinterest.com";
const SHOPIFY: &str = "https://www.shopify.com";
const STOCKSNAP: &str = "https://stocksnap.io";
const CSE_CX: &str = "partner-pub-8993703457585266:4862972284";
const IMGUR: &str = "https://imgur.com";
const IPERNITY: &str = "https://www.ipernity.com";
const GIPHY: &str = "https://giphy.com";
static GIPHY_KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[Aa]piKey\s*:\s*"(\w+)""#).unwrap());
const PIXABAY: &str = "https://pixabay.com";
const PIXABAY_TIME_RANGES: [&str; 4] = ["1d", "1w", "1m", "1y"];
const FRINKIAC: &str = "https://frinkiac.com/";
const FLATICON: &str = "https://www.flaticon.com";
const ICONIFY: &str = "https://api.iconify.design";
const LUCIDE: &str = "https://cdn.jsdelivr.net/npm/lucide-static";
const SELFHST: &str = "https://cdn.jsdelivr.net/gh/selfhst/icons";
const DEVICONS: &str = "https://cdn.jsdelivr.net/gh/devicons/devicon@latest";
const MAGNIFIC: &str = "https://www.magnific.com";

/// The GraphQL query of the 500px web UI.
const PX500_QUERY: &str = "
query searchResource(
  $keyword: String!
  $type: SearchType = TEXT
  $first: Int!
  $after: String
  $resourceTypes: [SearchResourceType!]
  $categories: [String!]
  $equipments: [String!]
  $downloadable: PhotoDownloadable
  $sort: SearchSortOption = RELEVANCE
  $excludeNsfw: Boolean
) {
  searchResource(
    keyword: $keyword
    type: $type
    first: $first
    after: $after
    resourceTypes: $resourceTypes
    categories: $categories
    equipments: $equipments
    downloadable: $downloadable
    sort: $sort
    excludeNsfw: $excludeNsfw
  ) {
    edges {
      cursor
      node {
        __typename
        ... on Photo {
          id
          title
          description
          licensing {
            status
            __typename
          }
          urls {
            size_600
            size_1024
            size_2048
            size_4k
            __typename
          }
          uploader {
            displayName
            __typename
          }
          isNsfw
          width
          height
          dominantColorLight
          dominantColorDark
          uploadedAt
          __typename
        }
      }
      __typename
    }
    __typename
  }
}
";

// --------------------------------------------------------------- requests --

/// Python's `urlencode` (spaces as `+`).
fn qs(args: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(args)
        .finish()
}

/// Python's `quote_plus`.
fn quote_plus(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

fn base64(text: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(text)
}

fn time_range(range: TimeRange, values: [&'static str; 4]) -> &'static str {
    match range {
        TimeRange::Day => values[0],
        TimeRange::Week => values[1],
        TimeRange::Month => values[2],
        TimeRange::Year => values[3],
    }
}
