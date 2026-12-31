//! The HTTP layer: all routes of the instance.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;

use sxn_core::model::{categories, EngineRef, SafeSearch, TimeRange};
use sxn_core::preferences::{
    engine_field, url_decode, url_encode, Choices, Preferences, COOKIE_MAX_AGE, LOCALE_NAMES,
    PREFERENCES_COOKIE, SIMPLE_STYLES, SXNG_LOCALES, URL_FORMATTING,
};
use sxn_core::query::{BangContext, RawTextQuery};

use crate::format;
use crate::search::SearchRequest;
use crate::state::SharedState;

/// Cookie that holds the theme of the interface.
const THEME_COOKIE: &str = "searxng-theme";

/// The headers of every response; `server.default_http_headers` adds to
/// them or replaces them.
const SECURITY_HEADERS: &[(&str, &str)] = &[
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    ("x-frame-options", "SAMEORIGIN"),
    ("permissions-policy", "interest-cohort=()"),
];

/// The headers of every response (the built-in ones and the settings).
fn default_headers(settings: &HashMap<String, String>) -> Vec<(HeaderName, HeaderValue)> {
    let mut headers: HashMap<HeaderName, HeaderValue> = SECURITY_HEADERS
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            )
        })
        .collect();
    for (name, value) in settings {
        match (
            HeaderName::try_from(name.as_str()),
            HeaderValue::try_from(value.as_str()),
        ) {
            (Ok(name), Ok(value)) => {
                headers.insert(name, value);
            }
            _ => tracing::warn!("server.default_http_headers: {name:?} is not a valid header"),
        }
    }
    headers.into_iter().collect()
}

/// Build the router of the instance.
pub fn router(state: SharedState) -> Router {
    let limited = state.clone();
    let lists = Arc::new(crate::limiter::IpLists::from_settings(
        &state.settings.server,
    ));
    let headers = Arc::new(default_headers(&state.settings.server.default_http_headers));
    Router::new()
        .route("/", get(index).post(index))
        .route("/search", get(search).post(search))
        .route("/search-api", get(search_api).post(search_api))
        .route("/preferences", get(preferences_page).post(preferences_page))
        .route("/stats", get(stats_page))
        .route("/stats/errors", get(stats_errors))
        .route("/config", get(config))
        .route("/api", get(api_info))
        .route("/healthz", get(healthz))
        .route("/metrics", get(metrics))
        .route("/robots.txt", get(robots))
        .route("/opensearch.xml", get(opensearch))
        .route("/manifest.json", get(manifest))
        .route("/autocompleter", get(autocompleter))
        .route("/image_proxy", get(image_proxy))
        .route("/favicon_proxy", get(favicon_proxy))
        // upstream's name of the image proxy
        .route("/image", get(image_proxy))
        .route("/clear_cookies", get(clear_cookies))
        .route("/engine_descriptions.json", get(engine_descriptions))
        .route("/rss.xsl", get(rss_xsl).post(rss_xsl))
        .route("/info/{locale}/{page}", get(info_page))
        .route("/preview", get(preview))
        .route("/click", post(click))
        .route("/manifest.webmanifest", get(manifest))
        .route("/instances", get(instances))
        .route("/feed", get(feed))
        .route("/favicon.ico", get(favicon))
        .route("/logo/{resolution}", get(logo))
        .route("/static/{*path}", get(static_file))
        .fallback(not_found)
        .with_state(state)
        .layer(axum::middleware::from_fn(
            move |request: Request, next: axum::middleware::Next| {
                let state = limited.clone();
                let lists = lists.clone();
                async move { crate::limiter::limit(state, lists, request, next).await }
            },
        ))
        // the outermost layer: the answers of the limiter get the headers too
        .layer(axum::middleware::from_fn(
            move |request: Request, next: axum::middleware::Next| {
                let headers = headers.clone();
                async move {
                    let mut response = next.run(request).await;
                    let map = response.headers_mut();
                    map.insert("x-miyami", HeaderValue::from_static("miyami"));
                    for (name, value) in headers.iter() {
                        if !map.contains_key(name) {
                            map.insert(name.clone(), value.clone());
                        }
                    }
                    response
                }
            },
        ))
}

// ---------------------------------------------------------------- helpers --

/// Extract the request parameters (query string and/or form body).
async fn extract_params(request: Request) -> HashMap<String, String> {
    let method = request.method().clone();
    let query = request.uri().query().unwrap_or("").to_string();
    let mut params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();

    if method == Method::POST {
        if let Ok(body) = axum::body::to_bytes(request.into_body(), 1024 * 1024).await {
            let text = String::from_utf8_lossy(&body);
            for (key, value) in url::form_urlencoded::parse(text.as_bytes()) {
                params.insert(key.into_owned(), value.into_owned());
            }
        }
    }

    // "query" is an alias for "q" (the search api of the miyami wrapper uses it)
    if !params.contains_key("q") {
        if let Some(query) = params.get("query").cloned() {
            params.insert("q".to_string(), query);
        }
    }
    params
}

/// Read a cookie of the request.
fn cookie_value(request: &Request, name: &str) -> Option<String> {
    let header = request.headers().get(header::COOKIE)?.to_str().ok()?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=') {
            if key == name {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// The cookies of the request (name and raw value).
fn request_cookies(request: &Request) -> Vec<(String, String)> {
    let headers = request.headers().get_all(header::COOKIE);
    headers
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
        .collect()
}

/// The parameters of the URL of the request.
fn query_pairs(request: &Request) -> Vec<(String, String)> {
    let query = request.uri().query().unwrap_or_default();
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

/// What the preferences of this instance may be (the engines of the
/// registry in each of their categories, the plugins, the backends).
fn preference_choices(state: &SharedState) -> Choices {
    let mut choices = Choices::from_settings(&state.settings);
    let mut names = state.engines.names();
    names.sort();
    for name in names {
        if let Some(engine) = state.engines.get(&name) {
            for category in engine.categories() {
                choices.engines.push((name.clone(), category.clone()));
            }
        }
    }
    choices.default_disabled = state.engines.default_disabled_pairs();
    let mut known: Vec<String> = state.engines.categories();
    known.extend(categories::ALL.iter().map(|category| category.to_string()));
    known.push("none".into());
    known.sort();
    known.dedup();
    choices.categories = known;
    // the loaded plugins and their default (`active` in the settings)
    choices.plugins = state
        .plugins
        .list(&Preferences::default())
        .into_iter()
        .map(|plugin| (plugin.info.id.to_string(), plugin.default_on))
        .collect();
    choices.autocomplete = crate::autocomplete::BACKENDS
        .iter()
        .map(|b| b.to_string())
        .collect();
    choices.favicon_resolvers = crate::favicons::resolver_names(&state.settings);
    choices
}

/// The preferences of a request (upstream `pre_request`): the defaults of
/// the settings, miyami's older JSON cookie, the cookies, then the
/// `preferences` parameter or the other parameters of the URL.  The
/// interface locale is the user's choice, else the best language of the
/// browser (`accept_language`), else `ui.default_locale`.
fn load_preferences(
    state: &SharedState,
    choices: &Choices,
    cookies: &[(String, String)],
    query: &[(String, String)],
    accept_language: Option<&str>,
) -> Preferences {
    let mut preferences = state.default_preferences.clone();
    // the default locale comes after the browser's (a locked one stays)
    if !choices.is_locked("locale") {
        preferences.locale = None;
    }
    if let Some((_, legacy)) = cookies.iter().find(|(name, _)| name == PREFERENCES_COOKIE) {
        // through `parse_dict` like every cookie: a locked preference keeps
        // the value of the settings, an invalid one is dropped
        let legacy = Preferences::from_cookie(legacy, &preferences);
        preferences.parse_dict(&legacy.to_cookies(choices), choices);
    }
    let cookies: Vec<(String, String)> = cookies
        .iter()
        .map(|(name, value)| (name.clone(), url_decode(value)))
        .collect();
    preferences.parse_dict(&cookies, choices);
    match query
        .iter()
        .find(|(key, value)| key == "preferences" && !value.is_empty())
    {
        Some((_, encoded)) => preferences.parse_encoded(encoded, choices),
        None => preferences.parse_dict(query, choices),
    };
    if preferences.locale.is_none() {
        preferences.locale = accept_language
            .and_then(crate::i18n::negotiate)
            .map(str::to_string)
            .or_else(|| state.default_preferences.locale.clone());
    }
    preferences
}

/// The `Accept-Language` header of a request.
fn accept_language(request: &Request) -> Option<&str> {
    request
        .headers()
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|value| value.to_str().ok())
}

/// Read the preferences of the request (the settings fill in the rest).
fn preferences_from_request(state: &SharedState, request: &Request) -> Preferences {
    let choices = preference_choices(state);
    load_preferences(
        state,
        &choices,
        &request_cookies(request),
        &query_pairs(request),
        accept_language(request),
    )
}

/// Render a page without the frame of `base.html` (the limiter's answer,
/// `rss.xsl`) in the interface language of the request.
pub(crate) fn render_bare(
    state: &SharedState,
    request: &Request,
    name: &str,
    fields: serde_json::Value,
) -> tera::Result<String> {
    // These pages only need the interface language. Avoid resolving engine
    // preferences or decompressing a preference URL for a rejected request.
    let choices = Choices {
        lock: state.settings.preferences.lock.clone(),
        ..Choices::default()
    };
    let cookies: Vec<_> = request_cookies(request)
        .into_iter()
        .filter(|(key, _)| key == "locale" || key == PREFERENCES_COOKIE)
        .collect();
    let query: Vec<_> = query_pairs(request)
        .into_iter()
        .filter(|(key, _)| key == "locale")
        .collect();
    let preferences = load_preferences(state, &choices, &cookies, &query, accept_language(request));
    let locale = preferences.locale.as_deref().unwrap_or("en");
    let context = merge_context(
        json!({
            "locale": locale,
            "html_lang": crate::i18n::html_lang(locale),
            "rtl": crate::i18n::is_rtl(locale),
        }),
        fields,
    );
    let context = tera::Context::from_serialize(&context)?;
    crate::i18n::render(&state.templates, name, &context)
}

/// The theme of the interface: the cookie wins over the preferences.
fn theme_of(preferences: &Preferences, cookie: Option<&str>) -> String {
    cookie
        .map(|value| value.to_string())
        .filter(|value| SIMPLE_STYLES.contains(&value.as_str()))
        .or_else(|| preferences.theme.clone())
        .unwrap_or_else(|| "auto".to_string())
}

/// The fields every page needs.
fn common_context(
    state: &SharedState,
    preferences: &Preferences,
    theme: String,
) -> serde_json::Value {
    let locale = preferences.locale.as_deref().unwrap_or("en");
    json!({
        "instance_name": state.settings.general.instance_name,
        "version": state.version,
        "categories": tabs(state, preferences),
        "engines": engine_list(state),
        "engines_enabled": state
            .engines
            .names()
            .iter()
            .filter(|name| engine_enabled(state, preferences, name))
            .count(),
        "preferences": preferences_template(preferences),
        "theme": theme,
        // the interface (`crate::i18n::render`), not the search language
        "locale": locale,
        "html_lang": crate::i18n::html_lang(locale),
        "rtl": crate::i18n::is_rtl(locale),
        "language": preferences.language,
        "safesearch": preferences.safesearch,
        "time_range": preferences.time_range.clone().unwrap_or_default(),
        "categories_value": preferences.categories().join(","),
        "autocomplete": autocomplete_backend(preferences),
        "autocomplete_min": state.settings.search.autocomplete_min,
        "favicons": crate::favicons::active_resolver(&state.settings, preferences).is_some(),
        // upstream: the CSS token of the limiter marks a real browser; only
        // rendered when the link_token method reads it (upstream: always)
        "link_token": if state.limiter.as_ref().is_some_and(|limiter| limiter.bots.link_token) {
            crate::botdetection::link_token(&state.settings.server.secret_key)
        } else {
            String::new()
        },
        "q": "",
        "raw_query": "",
        "autofocus": false,
    })
}

/// The tabs (upstream `get_enabled_categories`): the tab categories with an
/// engine the user has switched on.
fn tabs(state: &SharedState, preferences: &Preferences) -> Vec<String> {
    let mut tabs = state.engines.tabs();
    tabs.retain(|tab| {
        let mut engines = state.engines.engines_of_category(tab).into_iter();
        engines.any(|name| !preferences.engine_disabled(&name, tab))
    });
    tabs
}

/// Is the engine switched on for this user (in one of its categories)?
fn engine_enabled(state: &SharedState, preferences: &Preferences, name: &str) -> bool {
    state.engines.get(name).is_some_and(|engine| {
        engine
            .categories()
            .iter()
            .any(|category| !preferences.engine_disabled(name, category))
    })
}

/// The bangs of the home page: the engines the user has switched on, grouped
/// by the first tab they are in (in the order of the tabs), the rest last.
fn shortcut_groups(state: &SharedState, preferences: &Preferences) -> Vec<serde_json::Value> {
    let mut groups: Vec<(String, Vec<serde_json::Value>)> = state
        .engines
        .tabs()
        .into_iter()
        .map(|tab| (tab, Vec::new()))
        .collect();
    let mut other = Vec::new();
    for name in state.engines.names() {
        let Some(engine) = state.engines.get(&name) else {
            continue;
        };
        if !engine_enabled(state, preferences, &name) {
            continue;
        }
        let bang = state
            .settings
            .engine(&name)
            .and_then(|settings| settings.shortcut.clone())
            .unwrap_or_else(|| name.clone());
        let entry = json!({ "name": name, "bang": bang });
        let categories = engine.categories();
        match groups.iter_mut().find(|(tab, _)| categories.contains(tab)) {
            Some((_, list)) => list.push(entry),
            None => other.push(entry),
        }
    }
    groups.push(("other".to_string(), other));
    groups
        .into_iter()
        .filter(|(_, engines)| !engines.is_empty())
        .map(|(category, engines)| json!({ "category": category, "engines": engines }))
        .collect()
}

/// Merge two JSON objects (the second one wins).
fn merge_context(base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    match (base, extra) {
        (serde_json::Value::Object(mut base), serde_json::Value::Object(extra)) => {
            for (key, value) in extra {
                base.insert(key, value);
            }
            serde_json::Value::Object(base)
        }
        (_, extra) => extra,
    }
}

/// The list of engines (for the user interface).
fn engine_list(state: &SharedState) -> Vec<serde_json::Value> {
    let mut names = state.engines.names();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let engine = state.engines.get(&name);
            let engine_categories = engine
                .map(|engine| engine.categories().to_vec())
                .unwrap_or_default();
            json!({
                "name": name,
                "categories": engine_categories,
                "shortcut": state
                    .settings
                    .engine(&name)
                    .and_then(|engine| engine.shortcut.clone()),
            })
        })
        .collect()
}

/// The preferences as a template context.
fn preferences_template(preferences: &Preferences) -> serde_json::Value {
    json!({
        "categories": preferences.categories(),
        "language": preferences.language,
        "safesearch": preferences.safesearch,
        "time_range": preferences.time_range,
        "results_on_new_tab": preferences.results_on_new_tab,
        "query_in_title": preferences.query_in_title,
        "center_alignment": preferences.center_alignment,
        "infinite_scroll": preferences.infinite_scroll,
        "autocomplete": preferences.autocomplete,
        "method": preferences.method,
        "image_proxy": preferences.image_proxy,
        "theme": preferences.theme.clone().unwrap_or_else(|| "auto".to_string()),
        "disabled_engines": preferences.disabled_engines,
        "locale": preferences.locale,
        "favicon_resolver": preferences.favicon_resolver,
        "doi_resolver": preferences.doi_resolver,
        "search_on_category_select": preferences.search_on_category_select,
        "url_formatting": preferences.url_formatting,
        "tokens": preferences.tokens.iter().cloned().collect::<Vec<_>>().join(","),
    })
}

// ------------------------------------------------------------------ pages --

/// The home page.
async fn index(State(state): State<SharedState>, request: Request) -> Response {
    let theme_cookie = cookie_value(&request, THEME_COOKIE);
    let preferences = preferences_from_request(&state, &request);
    let query_string = request.uri().query().map(str::to_owned);
    let params = extract_params(request).await;
    if params.get("q").is_some_and(|query| !query.is_empty()) {
        let target =
            query_string.map_or_else(|| "/search".into(), |query| format!("/search?{query}"));
        return (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, target)]).into_response();
    }
    let theme = theme_of(&preferences, theme_cookie.as_deref());
    render_index(&state, &params, &preferences, theme).await
}

/// Render the home page.
async fn render_index(
    state: &SharedState,
    params: &HashMap<String, String>,
    preferences: &Preferences,
    theme: String,
) -> Response {
    let mut context = common_context(state, preferences, theme);
    context = merge_context(
        context,
        json!({
            "selected_categories": preferences.categories(),
            "q": params.get("q").cloned().unwrap_or_default(),
            "autofocus": true,
            "shortcut_groups": shortcut_groups(state, preferences),
        }),
    );

    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "index.html", &context) {
        Ok(html) => html_response(html),
        Err(error) => page_error(state, preferences, &context, "index.html", &error),
    }
}

/// The search endpoint.
async fn search(State(state): State<SharedState>, request: Request) -> Response {
    search_impl(state, request, "html").await
}

/// The search endpoint of the api: it answers with JSON by default.
async fn search_api(State(state): State<SharedState>, request: Request) -> Response {
    search_impl(state, request, "json").await
}

/// The search itself.
async fn search_impl(state: SharedState, request: Request, default_format: &str) -> Response {
    let choices = preference_choices(&state);
    let preferences = load_preferences(
        &state,
        &choices,
        &request_cookies(&request),
        &query_pairs(&request),
        accept_language(&request),
    );
    let theme_cookie = cookie_value(&request, THEME_COOKIE);
    let external_url = base_url(&state, request.headers());
    // the plugins see the client like the limiter does
    let lists = crate::limiter::IpLists::from_settings(&state.settings.server);
    let client_ip = crate::limiter::client_address(&request, &lists.trusted_proxies);
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    // the search language `auto` (not the interface locale)
    let browser_locale = accept_language(&request).and_then(client_locale);
    let params = extract_params(request).await;

    let output_format = match params.get("format").map(String::as_str) {
        Some("json") => "json",
        Some("csv") => "csv",
        Some("rss") => "rss",
        Some("html") => "html",
        _ => default_format,
    };

    if !state.settings.format_enabled(output_format) {
        return error_response(StatusCode::FORBIDDEN, "format not allowed");
    }

    let theme = theme_of(&preferences, theme_cookie.as_deref());

    let Some(raw_query) = params.get("q").cloned() else {
        if output_format == "html" {
            return render_index(&state, &params, &preferences, theme).await;
        }
        return json_error(StatusCode::BAD_REQUEST, "No query");
    };

    if raw_query.trim().is_empty() {
        if output_format == "html" {
            return render_index(&state, &params, &preferences, theme).await;
        }
        return json_error(StatusCode::BAD_REQUEST, "No query");
    }

    // parse the raw query (bangs, language, timeout)
    let raw = RawTextQuery::parse(&raw_query, state.engines.as_ref());

    // external bang: redirect before any engine is asked (upstream
    // `search_external_bang`)
    if let Some(bang) = &raw.external_bang {
        if let Some(target) = sxn_engines::bangs::get_bang_url(bang, &raw.query) {
            // some definitions hold non-ASCII (`utf8=✓`): a header needs ASCII
            let target = match url::Url::parse(&target) {
                Ok(url) if !target.is_ascii() => url.into(),
                _ => target,
            };
            let location =
                HeaderValue::from_str(&target).unwrap_or_else(|_| HeaderValue::from_static("/"));
            return (StatusCode::FOUND, [(header::LOCATION, location)]).into_response();
        }
    }

    let (pageno, safesearch, time_range, timeout_limit) =
        match search_params(&params, &raw, &preferences, &choices) {
            Ok(values) => values,
            Err(message) => return json_error(StatusCode::BAD_REQUEST, &message),
        };

    // upstream `parse_lang`: a locked language is the preference, else the
    // language of the query (`:fr`), the parameter, the preference
    let language = if choices.is_locked("language") {
        preferences.language.clone()
    } else {
        raw.languages
            .last()
            .or(params.get("language"))
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_else(|| preferences.language.clone())
    };
    let language = if language.is_empty() {
        "auto".to_string()
    } else {
        language
    };
    // upstream `get_search_query_from_webapp`: `auto` is the browser's locale
    let query_language = match language.as_str() {
        "auto" => browser_locale.unwrap_or_else(|| "all".to_string()),
        _ => language.clone(),
    };

    // a locked category: the request names neither categories nor engines
    // (upstream `parse_generic`, `get_selected_categories`)
    let categories_locked = choices.is_locked("categories");
    let no_params = HashMap::new();
    let request_params = if categories_locked {
        &no_params
    } else {
        &params
    };
    // exactly one category per search: the tabs are exclusive, so a search
    // shows either the result list or the image gallery — never both
    let known_categories = state.engines.categories();
    let mut selected_categories = vec![chosen_category(
        request_params,
        &preferences,
        &known_categories,
    )];

    // engines: an explicit list of engines replaces the engines of the
    // categories (upstream behaviour); upstream drops the engines the user
    // disabled only from the categories, a named engine is asked anyway
    let first_category = |name: &str| {
        state
            .engines
            .get(name)
            .and_then(|engine| engine.categories().first().cloned())
            .unwrap_or_else(|| categories::GENERAL.to_string())
    };
    let enabled = |name: &str, category: &str| !preferences.engine_disabled(name, category);
    let mut engine_refs: Vec<EngineRef> = Vec::new();
    if let Some(list) = request_params.get("engines") {
        for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if state.engines.get(name).is_some() {
                engine_refs.push(EngineRef::new(name.to_string(), first_category(name)));
            }
        }
    }
    if engine_refs.is_empty() && !categories_locked {
        for reference in &raw.enginerefs {
            if state.engines.get(&reference.name).is_none() {
                continue;
            }
            if reference.category == "none" {
                // `!wp`: the engine itself
                let category = first_category(&reference.name);
                engine_refs.push(EngineRef::new(reference.name.clone(), category));
            } else {
                // a bang that names a category (!images) also picks the layout
                selected_categories = vec![reference.category.clone()];
                if enabled(&reference.name, &reference.category) {
                    let category = reference.category.clone();
                    engine_refs.push(EngineRef::new(reference.name.clone(), category));
                }
            }
        }
    }
    if engine_refs.is_empty() {
        // no engine was named: use the engines of the category
        for category in &selected_categories {
            for name in state.engines.engines_of_category(category) {
                if enabled(&name, category) {
                    engine_refs.push(EngineRef::new(name, category.clone()));
                }
            }
        }
    }
    // remove duplicates
    let mut seen = HashSet::new();
    engine_refs
        .retain(|reference| seen.insert((reference.name.clone(), reference.category.clone())));

    let engine_data = parse_engine_data(&params, &state.engines);

    // the operators (site:, filetype:, ...): the engines that understand them
    // get them, the others only the words; the results are filtered anyway
    let (query, operators) = sxn_core::operators::split(&raw.query);

    let mut request = SearchRequest {
        query: query.clone(),
        operator_query: sxn_core::operators::web_query(&raw.query),
        full_query: raw.query.clone(),
        raw_query: raw_query.clone(),
        engines: engine_refs,
        categories: selected_categories.clone(),
        language: query_language,
        locale: preferences.locale.clone(),
        safesearch,
        pageno,
        time_range,
        timeout_limit,
        engine_data,
        operators,
    };

    state.stats.record_search();
    // the related searches of the page also come from the user's autocomplete
    // backend (the one the search box asks already), alongside the engines:
    // refinements ("github desktop") instead of only an encyclopedia's
    // see-also topics; the API keeps the engines' suggestions
    let backend = autocomplete_backend(&preferences);
    let refinements = async {
        let general = request
            .categories
            .iter()
            .any(|category| category == categories::GENERAL);
        if output_format != "html" || pageno != 1 || backend.is_empty() || !general {
            return Vec::new();
        }
        let ask = crate::autocomplete::suggestions(&state, &backend, &query, &preferences.language);
        tokio::time::timeout(REFINEMENTS_TIMEOUT, ask)
            .await
            .unwrap_or_default()
    };
    let (outcome, refinements) = tokio::join!(state.search.search(&request), refinements);
    let mut response = outcome.response;
    if !refinements.is_empty() {
        let lists = [std::mem::take(&mut response.suggestions), refinements];
        response.suggestions = crate::ranking::suggestions(&lists, &request.query);
    }
    // the page keeps the selected language (upstream `current_language`)
    request.language = language;

    // run the plugins of the user (the search service records the engine
    // statistics); upstream `get_doi_resolver`: the resolver of the user,
    // else the default one
    let doi_resolvers = &state.settings.doi_resolvers;
    let doi_resolver = preferences
        .doi_resolver
        .as_ref()
        .filter(|name| doi_resolvers.contains_key(*name))
        .or(state.settings.default_doi_resolver.as_ref())
        .and_then(|name| doi_resolvers.get(name));
    let plugin_request = crate::plugins::PluginRequest {
        query: &raw.query,
        pageno,
        locale: preferences.locale.as_deref().unwrap_or_default(),
        client_ip,
        user_agent: &user_agent,
        doi_resolver: doi_resolver.map(String::as_str),
        http: &state.search.http,
    };
    state
        .plugins
        .run(&preferences, &plugin_request, &mut response)
        .await;
    state.search.merge_duplicates(&mut response);

    // feeling lucky
    if raw.redirect_to_first_result {
        if let Some(first) = response.results.first() {
            return (StatusCode::FOUND, [(header::LOCATION, first.url.clone())]).into_response();
        }
    }

    match output_format {
        "json" => {
            let body = serde_json::to_string(&format::json(&response)).unwrap_or_default();
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                body,
            )
                .into_response()
        }
        "csv" => {
            let body = format::csv(&response);
            let disposition = format!(
                "attachment;Filename=searxng_-_{}.csv",
                response.query.replace(' ', "_")
            );
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "text/csv"),
                    (header::CONTENT_DISPOSITION, disposition.as_str()),
                ],
                body,
            )
                .into_response()
        }
        "rss" => {
            let body = format::rss(
                &response,
                &state.settings.general.instance_name,
                &external_url,
            );
            (StatusCode::OK, [(header::CONTENT_TYPE, "text/xml")], body).into_response()
        }
        _ => {
            render_results(
                &state,
                &request,
                &response,
                &preferences,
                &outcome.timings,
                theme,
                doi_resolver.map_or("https://doi.org/", String::as_str),
            )
            .await
        }
    }
}

/// The locale of the browser (upstream `ClientPref.from_http_request`): the
/// language of `Accept-Language` with the highest q-value, as `de-DE`.
fn client_locale(accept_language: &str) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for entry in accept_language.split(',') {
        let mut parts = entry.split(';').map(str::trim);
        let mut subtags = parts.next().unwrap_or_default().split('-');
        let q = parts.next().unwrap_or("q=1").rsplit('=').next();
        let Some(q) = q.and_then(|q| q.trim().parse::<f64>().ok()) else {
            continue;
        };
        // shortcut: babel knows the languages, here a language is 2-3 letters
        let language = subtags.next().unwrap_or_default().to_ascii_lowercase();
        if !(2..=3).contains(&language.len()) || !language.chars().all(|c| c.is_ascii_alphabetic())
        {
            continue;
        }
        let territory = subtags.find(|tag| {
            (tag.len() == 2 && tag.chars().all(|c| c.is_ascii_alphabetic()))
                || (tag.len() == 3 && tag.chars().all(|c| c.is_ascii_digit()))
        });
        let locale = match territory {
            Some(territory) => format!("{language}-{}", territory.to_ascii_uppercase()),
            None => language,
        };
        if !best.as_ref().is_some_and(|(best_q, _)| q <= *best_q) {
            best = Some((q, locale));
        }
    }
    best.map(|(_, locale)| locale)
}

/// Render the result page; `doi_resolver` is the URL of the user's resolver.
async fn render_results(
    state: &SharedState,
    request: &SearchRequest,
    response: &sxn_core::model::SearchResponse,
    preferences: &Preferences,
    timings: &[(String, f64)],
    theme: String,
    doi_resolver: &str,
) -> Response {
    let total_time: f64 = timings
        .iter()
        .find(|(name, _)| name == "total")
        .map(|(_, value)| *value)
        .unwrap_or(0.0);
    let engines_used = timings.iter().filter(|(name, _)| name != "total").count();
    // a suspended engine fails without a timing: count the answers, not
    // `engines_used - failed`
    let engines_answered = timings
        .iter()
        .filter(|(name, _)| {
            name != "total"
                && !response
                    .unresponsive_engines
                    .iter()
                    .any(|engine| &engine.name == name)
        })
        .count();

    // the HTML page shows a reasonable number of results, the JSON API
    // returns all of them
    const RESULTS_PER_PAGE: usize = 30;
    let visible = response.results.len().min(RESULTS_PER_PAGE);

    // the images and videos categories get their own layout (a gallery and a
    // video grid instead of the list)
    let image_mode = request
        .categories
        .iter()
        .any(|category| category == "images" || category == "shopping");
    let video_mode = request
        .categories
        .iter()
        .any(|category| category == "videos");

    // without an infobox (Wikidata failed or found nothing) a Wikipedia
    // abstract is a small knowledge card, never an answer above the results;
    // the page only, the API keeps the answer
    let card;
    let infoboxes = if response.infoboxes.is_empty() {
        card = abstract_card(&response.answers);
        &card
    } else {
        &response.infoboxes
    };

    // the source line of a plugin's or an answerer's answer is its name (the
    // msgid the preferences translate), not its id
    let mut answer_sources = serde_json::Map::new();
    for plugin in state.plugins.list(preferences) {
        let key = format!("plugin: {}", plugin.info.id);
        answer_sources.insert(key, plugin.info.name.into());
    }
    for answerer in crate::answerers::list() {
        for keyword in answerer.keywords {
            answer_sources.insert(format!("answerer: {keyword}"), answerer.name.into());
        }
    }

    let raw = RawTextQuery::parse(&request.raw_query, state.engines.as_ref());
    let query_links = |texts: &[String]| {
        texts
            .iter()
            .map(|text| json!({ "title": text, "query": raw.full_query_with(text) }))
            .collect::<Vec<_>>()
    };
    let timeout_page_data = request
        .timeout_limit
        .filter(|_| raw.timeout_limit.is_none())
        .map(|limit| format!("&amp;timeout_limit={limit}"))
        .unwrap_or_default();
    let mut context = common_context(state, preferences, theme);
    context = merge_context(
        context,
        json!({
            "next_page_data": engine_data_query(&response.engine_data),
            "current_page_data": engine_data_query(&request.engine_data),
            "timeout_page_data": timeout_page_data,
            "answer_sources": answer_sources,
            "image_mode": image_mode,
            "video_mode": video_mode,
            "query": response.query,
            "raw_query": request.raw_query,
            "q": request.raw_query,
            "results": &response.results[..visible],
            "total_results": response.results.len(),
            "answers": response.answers,
            "corrections": query_links(&response.corrections),
            "suggestions": query_links(&response.suggestions),
            "infoboxes": infoboxes,
            "unresponsive_engines": response.unresponsive_engines,
            "selected_categories": request.categories,
            "categories_value": request.categories.join(","),
            "results_on_new_tab": preferences.results_on_new_tab,
            "infinite_scroll": preferences.infinite_scroll
                || state.plugins.is_active("infiniteScroll", preferences),
            "pageno": request.pageno,
            "language": request.language,
            "safesearch": request.safesearch.as_u8(),
            "time_range": request.time_range.map(|range| range.as_str()).unwrap_or(""),
            "timings": timings,
            "total_time": total_time,
            "engines_used": engines_used,
            "engines_answered": engines_answered,
            "operators": request.operators.as_pairs(),
            // upstream `get_doi_resolver`
            "doi_resolver": doi_resolver,
        }),
    );

    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "results.html", &context) {
        Ok(html) => html_response(html),
        Err(error) => page_error(state, preferences, &context, "results.html", &error),
    }
}

/// The knowledge card of a Wikipedia abstract (an answer of ddg definitions):
/// titled with the article's name, the template adds the abstract and the
/// link.
fn abstract_card(answers: &[sxn_core::model::Answer]) -> Vec<sxn_core::model::Infobox> {
    let article = answers.iter().find_map(|answer| {
        let url = answer.url.as_deref()?;
        let plain = answer.kind == sxn_core::model::AnswerKind::Plain && !answer.answer.is_empty();
        (plain && crate::is_wikipedia_url(url)).then_some((answer, url))
    });
    let Some((answer, url)) = article else {
        return Vec::new();
    };
    let name = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let title = url_decode(name).replace('_', " ");
    vec![sxn_core::model::Infobox {
        id: url.to_string(),
        engine: answer.engine.clone(),
        content: json!({ "label": title }),
        urls: Vec::new(),
    }]
}

/// The preferences page (upstream `preferences`): a POST saves the form; a
/// `preferences` value (the link of another instance, a pasted hash) is
/// imported and saved, unless `preferences_preview_only=true` only shows it.
async fn preferences_page(State(state): State<SharedState>, request: Request) -> Response {
    let choices = preference_choices(&state);
    let cookies = request_cookies(&request);
    let theme_cookie = cookie_value(&request, THEME_COOKIE);
    let external_url = base_url(&state, request.headers());
    let post = request.method() == Method::POST;
    let mut preferences = load_preferences(
        &state,
        &choices,
        &cookies,
        &query_pairs(&request),
        accept_language(&request),
    );
    let params = extract_params(request).await;

    let preview = params
        .get("preferences_preview_only")
        .is_some_and(|value| value == "true");
    let mut valid = true;
    let saved = match params.get("preferences").filter(|value| !value.is_empty()) {
        Some(encoded) => {
            // a value of the URL is applied already, a pasted one is not
            if post {
                valid = preferences.parse_encoded(encoded, &choices);
            }
            !preview
        }
        None if post => {
            valid = preferences.parse_form(&params, &choices);
            true
        }
        None => false,
    };

    let theme_cookie = theme_cookie.filter(|_| !saved);
    let theme = theme_of(&preferences, theme_cookie.as_deref());
    let mut context = common_context(&state, &preferences, theme);
    let cookie_list: Vec<(String, String)> = cookies
        .iter()
        .map(|(name, value)| (name.clone(), url_decode(value)))
        .collect();
    context = merge_context(
        context,
        json!({
            "selected_categories": preferences.categories(),
            "saved": saved,
            "invalid": !valid,
            "preview": preview,
            "locked": choices.lock,
            "search_languages": search_languages(&choices),
            "locales": LOCALE_NAMES
                .iter()
                .map(|(tag, name)| json!({ "tag": tag, "name": name }))
                .collect::<Vec<_>>(),
            "autocomplete_backends": choices.autocomplete,
            "favicon_resolvers": choices.favicon_resolvers,
            "doi_resolvers": choices.doi_resolvers,
            "simple_styles": SIMPLE_STYLES,
            "url_formattings": URL_FORMATTING,
            "engine_groups": engine_groups(&state, &preferences, &choices),
            "plugins": state.plugins.list(&preferences),
            "answerers": crate::answerers::list(),
            "cookies": cookie_list,
            "preferences_url_params": preferences.to_url_params(&choices),
            "base_url": external_url,
        }),
    );

    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "preferences.html", &context) {
        Ok(html) => {
            let mut response = html_response(html);
            if saved {
                let headers = response.headers_mut();
                for (name, value) in preferences.to_cookies(&choices) {
                    set_cookie(headers, &name, &url_encode(&value), COOKIE_MAX_AGE);
                }
                // the JSON cookie of the older versions is replaced, the
                // saved theme wins over the switch of the top bar
                for old in [PREFERENCES_COOKIE, THEME_COOKIE] {
                    if cookies.iter().any(|(name, _)| name == old) {
                        set_cookie(headers, old, "", 0);
                    }
                }
            }
            response
        }
        Err(error) => page_error(&state, &preferences, &context, "preferences.html", &error),
    }
}

/// Add a `Set-Cookie` header (`max_age` 0 deletes the cookie).
fn set_cookie(headers: &mut axum::http::HeaderMap, name: &str, value: &str, max_age: u64) {
    let cookie = format!("{name}={value}; Path=/; Max-Age={max_age}; SameSite=Lax");
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        headers.append(header::SET_COOKIE, value);
    }
}

/// The search languages of the selector (upstream `language.html`): all,
/// auto and the offered locales by their name.
fn search_languages(choices: &Choices) -> Vec<serde_json::Value> {
    let mut locales: Vec<&[&str; 4]> = SXNG_LOCALES
        .iter()
        .filter(|locale| choices.languages.iter().any(|tag| tag == locale[0]))
        .collect();
    locales.sort_by_key(|locale| locale[1]);
    let mut list = vec![
        json!({ "tag": "all", "label": "Default language [all]" }),
        json!({ "tag": "auto", "label": "Auto-detect [auto]" }),
    ];
    for [tag, name, country, _] in locales {
        let label = if country.is_empty() {
            format!("{name} [{tag}]")
        } else {
            format!("{name}-{country} [{tag}]")
        };
        list.push(json!({ "tag": tag, "label": label }));
    }
    list
}

/// The engines of the preferences, grouped by category: the switch, the
/// shortcut, what the engine supports and a short description.
fn engine_groups(
    state: &SharedState,
    preferences: &Preferences,
    choices: &Choices,
) -> Vec<serde_json::Value> {
    let descriptions = engine_descriptions_of(state, preferences.locale.as_deref().unwrap_or("en"));
    let mut groups: BTreeMap<&str, Vec<serde_json::Value>> = BTreeMap::new();
    for (name, category) in &choices.engines {
        let description = descriptions
            .get(name)
            .and_then(|description| description.get(0))
            .and_then(|text| text.as_str())
            .map(short_description)
            .unwrap_or_default();
        groups.entry(category).or_default().push(json!({
            "name": name,
            "field": engine_field(name, category),
            "enabled": !preferences.engine_disabled(name, category),
            "shortcut": state.settings.engine(name).and_then(|engine| engine.shortcut.clone()),
            "capabilities": state.engines.capabilities(name),
            "description": description,
        }));
    }
    // the order of the tabs (general first), then the rest alphabetically
    let tabs = state.engines.tabs();
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(category, _)| {
        tabs.iter()
            .position(|tab| tab == category)
            .unwrap_or(usize::MAX)
    });
    groups
        .into_iter()
        .map(|(category, engines)| json!({ "category": category, "engines": engines }))
        .collect()
}

/// The first sentence of a description (at most 200 characters).
fn short_description(text: &str) -> String {
    let sentence = text.find(". ").map_or(text, |end| &text[..=end]);
    if sentence.chars().count() <= 200 {
        return sentence.to_string();
    }
    let short: String = sentence.chars().take(199).collect();
    format!("{}…", short.trim_end())
}

/// upstream's engine descriptions (`searx/data/engine_descriptions.json`).
static ENGINE_DESCRIPTIONS: once_cell::sync::Lazy<serde_json::Value> =
    once_cell::sync::Lazy::new(|| {
        serde_json::from_str(include_str!("../data/engine_descriptions.json")).unwrap_or_default()
    });

/// The descriptions of the engines in a language (upstream
/// `engine_descriptions`): the English ones, those of the language over
/// them, references resolved, `about.description` of the settings last.
/// Each one is `[text, source]`.
fn engine_descriptions_of(
    state: &SharedState,
    locale: &str,
) -> serde_json::Map<String, serde_json::Value> {
    let data = &*ENGINE_DESCRIPTIONS;
    let locale = locale.replace('_', "-");
    let language = locale.split('-').next().unwrap_or_default();
    let tag = [locale.as_str(), language]
        .into_iter()
        .find(|tag| data.get(tag).is_some())
        .unwrap_or("en");
    let mut result = data["en"].as_object().cloned().unwrap_or_default();
    if tag != "en" {
        if let Some(translated) = data[tag].as_object() {
            result.extend(translated.clone());
        }
    }
    for description in result.values_mut() {
        if description.get(1).and_then(|kind| kind.as_str()) == Some("ref") {
            let reference = description[0].as_str().unwrap_or_default();
            if let Some((engine, language)) = reference.split_once(':') {
                *description = data[language][engine].clone();
            }
        }
        if let Some(text) = description.as_str() {
            *description = json!([text, "wikipedia"]);
        }
    }
    for engine in &state.settings.engines {
        let about = engine.extra.get("about");
        if let Some(text) = about.and_then(|about| about.get("description")?.as_str()) {
            result.insert(engine.name.clone(), json!([text, "SearXNG config"]));
        }
    }
    result
}

/// `/engine_descriptions.json` (upstream): the descriptions in the language
/// of the interface.
async fn engine_descriptions(State(state): State<SharedState>, request: Request) -> Response {
    let preferences = preferences_from_request(&state, &request);
    let locale = preferences.locale.as_deref().unwrap_or("en");
    axum::Json(engine_descriptions_of(&state, locale)).into_response()
}

/// `/clear_cookies` (upstream): every cookie of the request is deleted.
async fn clear_cookies(request: Request) -> Response {
    let mut response = (StatusCode::FOUND, [(header::LOCATION, "/")]).into_response();
    for (name, _) in request_cookies(&request) {
        set_cookie(response.headers_mut(), &name, "", 0);
    }
    response
}

/// `/rss.xsl` (upstream): the browsers show the RSS results with it, in the
/// language of the interface.
async fn rss_xsl(State(state): State<SharedState>, request: Request) -> Response {
    match render_bare(&state, &request, "rss.xsl.xml", json!({})) {
        Ok(xsl) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/xsl; charset=utf-8"),
                (header::VARY, "Accept-Language, Cookie"),
            ],
            xsl,
        )
            .into_response(),
        Err(error) => {
            tracing::error!("failed to render 'rss.xsl': {}", template_error(&error));
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "rss.xsl")
        }
    }
}

/// The pages of the online documentation.
const INFO_PAGES: &[(&str, &str)] = &[("search-syntax", "Search syntax")];

/// `/info/<locale>/<page>` (upstream `info`): the text of the page in the
/// locale of the URL, English where there is no `info/<page>.<locale>.html`
/// (upstream translates its info pages as documents of their own, not with
/// the .po files); its frame follows the interface locale.
async fn info_page(
    State(state): State<SharedState>,
    Path((locale, page)): Path<(String, String)>,
    request: Request,
) -> Response {
    let known_locale = locale == "en" || LOCALE_NAMES.iter().any(|(tag, _)| *tag == locale);
    if !known_locale || !INFO_PAGES.iter().any(|(name, _)| *name == page) {
        return not_found(State(state), request).await;
    }
    let preferences = preferences_from_request(&state, &request);
    let theme = theme_of(
        &preferences,
        cookie_value(&request, THEME_COOKIE).as_deref(),
    );
    let context = merge_context(
        common_context(&state, &preferences, theme),
        json!({ "pages": INFO_PAGES, "active_page": page, "page_locale": locale }),
    );
    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    let translated = format!("info/{page}.{locale}.html");
    let name = if state
        .templates
        .get_template_names()
        .any(|name| name == translated)
    {
        translated
    } else {
        format!("info/{page}.html")
    };
    match crate::i18n::render(&state.templates, &name, &context) {
        Ok(html) => html_response(html),
        Err(error) => page_error(&state, &preferences, &context, &page, &error),
    }
}

/// The statistics page.
async fn stats_page(State(state): State<SharedState>, request: Request) -> Response {
    let engines = state.stats.engines();
    let preferences = preferences_from_request(&state, &request);
    let theme = theme_of(
        &preferences,
        cookie_value(&request, THEME_COOKIE).as_deref(),
    );
    let mut context = common_context(&state, &preferences, theme);
    context = merge_context(
        context,
        json!({
            "total_searches": state.stats.total_searches.load(std::sync::atomic::Ordering::Relaxed),
            "total_errors": state.stats.total_errors.load(std::sync::atomic::Ordering::Relaxed),
            "uptime_text": human_duration(state.started.elapsed().as_secs()),
            "engines": engines,
        }),
    );
    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "stats.html", &context) {
        Ok(html) => html_response(html),
        Err(error) => page_error(&state, &preferences, &context, "stats.html", &error),
    }
}

/// The error statistics page: the engines that failed, are suspended or
/// returned nothing several times in a row.
async fn stats_errors(State(state): State<SharedState>, request: Request) -> Response {
    let engines: Vec<_> = state
        .stats
        .engines()
        .into_iter()
        .filter(|engine| {
            engine.errors > 0
                || engine.suspended.is_some()
                || engine.empty_streak >= crate::state::EMPTY_STREAK_ALERT
        })
        .collect();
    let preferences = preferences_from_request(&state, &request);
    let theme = theme_of(
        &preferences,
        cookie_value(&request, THEME_COOKIE).as_deref(),
    );
    let mut context = common_context(&state, &preferences, theme);
    context = merge_context(context, json!({ "engines": engines }));
    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "stats_errors.html", &context) {
        Ok(html) => html_response(html),
        Err(error) => page_error(&state, &preferences, &context, "stats_errors.html", &error),
    }
}

/// A duration for people: "45 s", "12 min", "1 h 12 min", "3 d 4 h".
fn human_duration(seconds: u64) -> String {
    let (minutes, hours, days) = (seconds / 60, seconds / 3600, seconds / 86400);
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{minutes} min"),
        3600..86400 => format!("{hours} h {} min", minutes % 60),
        _ => format!("{days} d {} h", hours % 24),
    }
}

// -------------------------------------------------------------- endpoints --

/// The instance configuration (JSON).
async fn config(State(state): State<SharedState>) -> Response {
    let engines: Vec<_> = state
        .engines
        .names()
        .into_iter()
        .map(|name| {
            let categories = state
                .engines
                .get(&name)
                .map(|engine| engine.categories().to_vec())
                .unwrap_or_default();
            // the fields of upstream's /config
            let settings = state.settings.engine(&name);
            let capabilities = state.engines.capabilities(&name);
            let traits = state.engines.traits(&name);
            let mut languages: Vec<&String> = traits
                .map(|traits| traits.languages.keys().collect())
                .unwrap_or_default();
            languages.sort();
            let mut regions: Vec<&String> = traits
                .map(|traits| traits.regions.keys().collect())
                .unwrap_or_default();
            regions.sort();
            json!({
                "name": name,
                "categories": categories,
                "shortcut": settings.and_then(|engine| engine.shortcut.clone()),
                "enabled": settings.is_none_or(|engine| !engine.disabled),
                "paging": capabilities.paging,
                "language_support": traits.is_some_and(|traits| traits.language_support()),
                "languages": languages,
                "regions": regions,
                "safesearch": capabilities.safesearch,
                "time_range_support": capabilities.time_range_support,
                "timeout": settings
                    .and_then(|engine| engine.timeout)
                    .unwrap_or(state.settings.outgoing.request_timeout),
                "weight": state.engines.weight(&name),
                "trust": state.engines.trust(&name),
            })
        })
        .collect();

    let body = json!({
        "instance_name": state.settings.general.instance_name,
        "version": state.version,
        "brand": state.settings.brand,
        "categories": state.engines.categories(),
        "engines": engines,
        "search": {
            "safe_search": state.settings.search.safe_search,
            "autocomplete": state.settings.search.autocomplete,
            "default_lang": state.settings.search.default_lang,
            "formats": state.settings.search.formats,
        },
        "server": {
            "public_instance": state.settings.server.public_instance,
            "image_proxy": state.settings.server.image_proxy,
            "method": state.settings.server.method,
        },
    });

    (StatusCode::OK, axum::Json(body)).into_response()
}

/// A machine readable description of the instance.
async fn api_info(State(state): State<SharedState>) -> Response {
    let engines: Vec<serde_json::Value> = state
        .engines
        .names()
        .into_iter()
        .map(|name| {
            let categories = state
                .engines
                .get(&name)
                .map(|engine| engine.categories().to_vec())
                .unwrap_or_default();
            let shortcut = state
                .settings
                .engine(&name)
                .and_then(|engine| engine.shortcut.clone());
            json!({
                "name": name,
                "categories": categories,
                "shortcut": shortcut,
            })
        })
        .collect();

    let body = json!({
        "message": format!("{} search api", state.settings.general.instance_name),
        "instance": state.settings.general.instance_name,
        "version": state.version,
        "endpoints": {
            "/search": "search the web (q=…, format=html|json|csv|rss)",
            "/search-api": "the same search with the parameter name query",
            "/autocompleter": "query suggestions (q=…)",
            "/config": "the configuration of the instance",
            "/stats": "the statistics of the instance",
            "/metrics": "the metrics (prometheus format)",
            "/healthz": "the health check",
            "/image_proxy": "proxy an image through this instance",
        },
        "operators": [
            "site:example.com", "filetype:pdf", "intitle:word", "inurl:word",
            "before:2024-01-01", "after:2024-01-01", "-word", "exact phrase",
        ],
        "engines": engines,
        "formats": state.settings.search.formats,
        "categories": state.engines.categories(),
    });

    (StatusCode::OK, axum::Json(body)).into_response()
}

/// Health check.
async fn healthz(State(state): State<SharedState>) -> Response {
    let body = json!({
        "status": "ok",
        "engines": state.engines.len(),
        "uptime": state.started.elapsed().as_secs(),
        "version": state.version,
    });
    (StatusCode::OK, axum::Json(body)).into_response()
}

/// The external URL of the instance: `server.base_url`, else the host the
/// request was sent to (https only behind a proxy that says so).
fn base_url(state: &SharedState, headers: &axum::http::HeaderMap) -> String {
    if let Some(base) = state.settings.server.base_url.as_deref() {
        return base.trim_end_matches('/').to_string();
    }
    // the Host header comes from the client: anything but a host[:port] is ignored
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .filter(|host| {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        })
        .unwrap_or("localhost");
    let https = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
    format!("{}://{host}", if https { "https" } else { "http" })
}

/// How long a result page waits for the refinements of the autocomplete
/// backend (asked alongside the engines, so usually not at all).
const REFINEMENTS_TIMEOUT: Duration = Duration::from_secs(1);

/// The autocomplete backend of the user (upstream `get_value('autocomplete')`;
/// the settings are its default, empty: the user switched it off).
fn autocomplete_backend(preferences: &Preferences) -> String {
    preferences.autocomplete.clone().unwrap_or_default()
}

/// `robots.txt` (upstream's rules for the routes of this instance)
async fn robots() -> Response {
    let body = "User-agent: *\n\
                Disallow: /stats\n\
                Disallow: /image_proxy\n\
                Disallow: /preferences\n\
                Disallow: /search\n\
                Disallow: /*?*q=*\n";
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain")], body).into_response()
}

/// The OpenSearch description (upstream `opensearch.xml`).
async fn opensearch(State(state): State<SharedState>, request: Request) -> Response {
    let preferences = preferences_from_request(&state, &request);
    let base = quick_xml::escape::escape(base_url(&state, request.headers())).into_owned();
    let name = quick_xml::escape::escape(state.settings.general.instance_name.as_str());

    // chrome/chromium only supports HTTP GET
    let webkit = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|agent| agent.to_ascii_lowercase().contains("webkit"));
    let method = preferences
        .method
        .as_deref()
        .unwrap_or(&state.settings.server.method);
    let results = if method.eq_ignore_ascii_case("POST") && !webkit {
        format!(
            "<Url rel=\"results\" type=\"text/html\" method=\"POST\" template=\"{base}/search\">\n\
             \x20   <Param name=\"q\" value=\"{{searchTerms}}\"/>\n\
             \x20 </Url>"
        )
    } else {
        format!(
            "<Url rel=\"results\" type=\"text/html\" method=\"GET\" template=\"{base}/search?q={{searchTerms}}\"/>"
        )
    };
    let suggestions = if autocomplete_backend(&preferences).is_empty() {
        String::new()
    } else {
        format!(
            "\n  <Url rel=\"suggestions\" type=\"application/x-suggestions+json\" method=\"GET\" template=\"{base}/autocompleter?q={{searchTerms}}\"/>"
        )
    };

    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <OpenSearchDescription xmlns=\"http://a9.com/-/spec/opensearch/1.1/\" xmlns:moz=\"http://www.mozilla.org/2006/browser/search/\">\n\
         \x20 <ShortName>{name}</ShortName>\n\
         \x20 <LongName>{name} metasearch</LongName>\n\
         \x20 <Description>{name} is a metasearch engine that respects your privacy.</Description>\n\
         \x20 <InputEncoding>UTF-8</InputEncoding>\n\
         \x20 <Image type=\"image/png\">{base}/static/icon-192.png</Image>\n\
         \x20 {results}{suggestions}\n\
         \x20 <Url rel=\"self\" type=\"application/opensearchdescription+xml\" template=\"{base}/opensearch.xml\"/>\n\
         \x20 <Query role=\"example\" searchTerms=\"{name}\"/>\n\
         \x20 <moz:SearchForm>{base}/search</moz:SearchForm>\n\
         </OpenSearchDescription>\n"
    );
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "application/opensearchdescription+xml",
        )],
        body,
    )
        .into_response()
}

/// The PWA manifest (the name of the instance comes from the settings).
async fn manifest(State(state): State<SharedState>, request: Request) -> Response {
    let preferences = preferences_from_request(&state, &request);
    let theme = theme_of(
        &preferences,
        cookie_value(&request, THEME_COOKIE).as_deref(),
    );
    let style = if theme == "auto" { "light" } else { &theme };
    let color = |key: &str, default: &str| {
        state
            .settings
            .brand
            .pwa_colors
            .get(&format!("{key}_{style}"))
            .cloned()
            .unwrap_or_else(|| default.to_string())
    };
    let body = json!({
        "name": format!("{} — a metasearch engine", state.settings.general.instance_name),
        "short_name": state.settings.general.instance_name,
        "description": "A metasearch engine: one query, many search engines, one result list.",
        "icons": [
            {
                "src": "/static/icon-192.png",
                "sizes": "192x192",
                "type": "image/png",
                "purpose": "any"
            },
            {
                "src": "/static/icon-512.png",
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "any maskable"
            },
            {
                "src": "/static/favicon.svg",
                "sizes": "any",
                "type": "image/svg+xml"
            }
        ],
        "start_url": "/",
        "scope": "/",
        "display": "standalone",
        "orientation": "any",
        "theme_color": color("theme_color", "#16161a"),
        "background_color": color("background_color", "#fbfbfa"),
        "shortcuts": [
            { "name": "images", "url": "/search?categories=images" },
            { "name": "news", "url": "/search?categories=news" },
            { "name": "videos", "url": "/search?categories=videos" }
        ]
    });
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/manifest+json")],
        serde_json::to_string(&body).unwrap_or_default(),
    )
        .into_response()
}

/// The metrics of the instance (Prometheus text format).
async fn metrics(State(state): State<SharedState>, request: Request) -> Response {
    let general = &state.settings.general;
    let password = general
        .open_metrics
        .as_deref()
        .filter(|password| !password.is_empty());
    if !general.enable_metrics || (general.open_metrics_configured && password.is_none()) {
        return (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/plain")],
            "open metrics is disabled",
        )
            .into_response();
    }
    if let Some(password) = password {
        let authorization = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(sxn_core::util::basic_auth_password);
        let authorized = authorization.as_deref().is_some_and(|provided| {
            provided.len() == password.len()
                && provided
                    .bytes()
                    .zip(password.bytes())
                    .fold(0, |diff, (a, b)| diff | (a ^ b))
                    == 0
        });
        if !authorized {
            return (
                StatusCode::UNAUTHORIZED,
                [
                    (header::CONTENT_TYPE, "text/plain"),
                    (header::WWW_AUTHENTICATE, "Basic realm=\"metrics\""),
                ],
                "access forbidden",
            )
                .into_response();
        }
    }
    let engines = state.stats.engines();
    let mut body = String::new();

    body.push_str(
        "# HELP searxng_searches_total Number of searches since the start of the instance.\n",
    );
    body.push_str("# TYPE searxng_searches_total counter\n");
    body.push_str(&format!(
        "searxng_searches_total {}\n",
        state
            .stats
            .total_searches
            .load(std::sync::atomic::Ordering::Relaxed)
    ));

    body.push_str("# HELP searxng_engine_errors_total Number of failed engine calls.\n");
    body.push_str("# TYPE searxng_engine_errors_total counter\n");
    body.push_str(&format!(
        "searxng_engine_errors_total {}\n",
        state
            .stats
            .total_errors
            .load(std::sync::atomic::Ordering::Relaxed)
    ));

    body.push_str("# HELP searxng_engine_success_total Number of successful engine calls.\n");
    body.push_str("# TYPE searxng_engine_success_total counter\n");
    body.push_str(
        "# HELP searxng_engine_duration_seconds_sum Accumulated response time of the engines.\n",
    );
    body.push_str("# TYPE searxng_engine_duration_seconds_sum counter\n");
    for engine in &engines {
        body.push_str(&format!(
            "searxng_engine_success_total{{engine=\"{}\"}} {}\n",
            engine.name, engine.success
        ));
        body.push_str(&format!(
            "searxng_engine_errors_total{{engine=\"{}\"}} {}\n",
            engine.name, engine.errors
        ));
        body.push_str(&format!(
            "searxng_engine_duration_seconds_sum{{engine=\"{}\"}} {}\n",
            engine.name, engine.total_time
        ));
    }

    body.push_str(
        "# HELP searxng_engine_empty_total Number of successful engine calls that returned nothing.\n",
    );
    body.push_str("# TYPE searxng_engine_empty_total counter\n");
    for engine in &engines {
        body.push_str(&format!(
            "searxng_engine_empty_total{{engine=\"{}\"}} {}\n",
            engine.name, engine.empty
        ));
    }

    body.push_str(
        "# HELP searxng_cache_hits_total Number of upstream responses served from the cache.\n",
    );
    body.push_str("# TYPE searxng_cache_hits_total counter\n");
    body.push_str(&format!(
        "searxng_cache_hits_total {}\n",
        state.search.http.cache_hits()
    ));

    body.push_str("# HELP searxng_cache_entries Number of responses in the cache.\n");
    body.push_str("# TYPE searxng_cache_entries gauge\n");
    body.push_str(&format!(
        "searxng_cache_entries {}\n",
        state.search.http.cache_size()
    ));

    body.push_str("# HELP searxng_uptime_seconds Uptime of the instance.\n");
    body.push_str("# TYPE searxng_uptime_seconds gauge\n");
    body.push_str(&format!(
        "searxng_uptime_seconds {}\n",
        state.started.elapsed().as_secs()
    ));

    body.push_str("# HELP searxng_engines Number of registered engines.\n");
    body.push_str("# TYPE searxng_engines gauge\n");
    body.push_str(&format!("searxng_engines {}\n", state.engines.len()));

    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        body,
    )
        .into_response()
}

/// The autocompleter (upstream `webapp.autocompleter`): a list of full queries
/// for the search form, the OpenSearch suggestions format for the browsers.
async fn autocompleter(State(state): State<SharedState>, request: Request) -> Response {
    let preferences = preferences_from_request(&state, &request);
    let from_form = request
        .headers()
        .get("x-requested-with")
        .is_some_and(|value| value == "XMLHttpRequest");
    let params = extract_params(request).await;
    let raw = RawTextQuery::parse(
        params.get("q").map(String::as_str).unwrap_or_default(),
        state.engines.as_ref(),
    );
    // upstream: the backend of the preferences, never one the client names
    let provider = autocomplete_backend(&preferences);

    // the answers of the answerers first (`random uuid`)
    let locale = preferences.locale.as_deref().unwrap_or_default();
    let mut results: Vec<String> = crate::answerers::ask(&raw.query, locale)
        .into_iter()
        .map(|answer| answer.answer)
        .collect();
    // the backend is only asked when the last part of the query is no bang,
    // language or timeout being typed (those are completed here);
    // `autocomplete_min` is the client's (upstream), the URL bar has none
    if raw.autocomplete_list.is_empty() && !provider.is_empty() && !raw.query.is_empty() {
        let suggestions =
            crate::autocomplete::suggestions(&state, &provider, &raw.query, &preferences.language)
                .await;
        for suggestion in suggestions {
            if suggestion != raw.query {
                // the bangs, the language and the timeout of the query stay
                results.push(raw.full_query_with(&suggestion));
            }
        }
    }
    // Upstream filters the empty-bang examples using the preferences.
    // A named engine or shortcut can still be completed and explicitly asked.
    let empty_bang = params
        .get("q")
        .is_some_and(|query| query.split_whitespace().last() == Some("!"));
    results.extend(
        raw.autocomplete_list
            .iter()
            .filter(|text| {
                if !empty_bang {
                    return true;
                }
                let name = text.trim_start_matches('!');
                if state
                    .engines
                    .categories()
                    .iter()
                    .any(|category| category == name)
                {
                    return true;
                }
                let name = state
                    .engines
                    .resolve_shortcut(name)
                    .unwrap_or_else(|| name.to_string());
                state.engines.get(&name).map_or_else(
                    || !preferences.disabled_engines.contains(&name),
                    |engine| {
                        engine
                            .categories()
                            .iter()
                            .any(|category| !preferences.engine_disabled(&name, category))
                    },
                )
            })
            .map(|text| raw.autocomplete_full_query(text)),
    );

    if from_form {
        return (StatusCode::OK, axum::Json(json!(results))).into_response();
    }
    // chromium only shows 3 suggestions unless they have a relevance
    let relevances: Vec<usize> = (0..results.len())
        .map(|index| 600usize.saturating_sub(index))
        .collect();
    let body = json!([raw.query, results, [], [], { "google:suggestrelevance": relevances }]);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/x-suggestions+json")],
        body.to_string(),
    )
        .into_response()
}

/// The favicon proxy (upstream `favicon_proxy`), see [`crate::favicons`].
async fn favicon_proxy(State(state): State<SharedState>, request: Request) -> Response {
    let preferences = preferences_from_request(&state, &request);
    let params = extract_params(request).await;
    crate::favicons::proxy(&state, &preferences, &params).await
}

/// The largest image the proxy forwards (upstream: 5 MiB).
const MAX_IMAGE_SIZE: usize = 5 * 1024 * 1024;

/// The largest page or feed that `/preview` and `/feed` read.
const MAX_PAGE_SIZE: usize = 2 * 1024 * 1024;

/// Proxy an image (avoids leaking the client IP to the image host); a port
/// of upstream's `image_proxy`.
async fn image_proxy(State(state): State<SharedState>, request: Request) -> Response {
    let params = extract_params(request).await;
    let Some(url) = params.get("url").filter(|url| !url.is_empty()).cloned() else {
        return error_response(StatusCode::BAD_REQUEST, "missing url");
    };
    // with a real secret only the urls the instance signed are proxied, the
    // proxy is not an open one
    let server = &state.settings.server;
    let signature = params.get("h").map(String::as_str).unwrap_or_default();
    if server.secret_key_is_set() && !is_hmac_of(&server.secret_key, &url, signature) {
        return error_response(StatusCode::BAD_REQUEST, "invalid signature");
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return error_response(StatusCode::BAD_REQUEST, "invalid url");
    }
    // the proxy must not be usable to read the local network or the cloud
    // metadata of the host
    if !is_public_url(&url).await {
        return error_response(StatusCode::FORBIDDEN, "url is not public");
    }

    let http = &state.search.http;
    let timeout = Duration::from_secs_f64(http.outgoing().request_timeout.max(1.0));
    let headers = [
        ("User-Agent", sxn_core::http::random_user_agent()),
        ("Accept", "image/webp,*/*"),
        ("Sec-GPC", "1"),
        ("DNT", "1"),
    ];
    let response = match http.get_public(&url, &headers, timeout).await {
        Ok(response) => response,
        Err(error) => {
            tracing::debug!("image proxy: {url} failed: {error}");
            return error_response(StatusCode::BAD_GATEWAY, "cannot fetch image");
        }
    };
    if response
        .content_length()
        .is_some_and(|length| length > MAX_IMAGE_SIZE as u64)
    {
        return error_response(StatusCode::BAD_REQUEST, "max size");
    }
    let status = response.status().as_u16();
    if status != 200 {
        let status = StatusCode::from_u16(status)
            .ok()
            .filter(|status| status.as_u16() >= 400)
            .unwrap_or(StatusCode::BAD_REQUEST);
        return error_response(status, "the image host did not answer with an image");
    }
    // only images are proxied, so nothing else can be read through it
    let Some(content_type) = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with("image/") || value.starts_with("binary/octet-stream"))
        .and_then(|value| HeaderValue::from_str(value).ok())
    else {
        return error_response(StatusCode::BAD_REQUEST, "not an image");
    };
    match sxn_core::http::read_body(response, MAX_IMAGE_SIZE).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, content_type),
                // an SVG opened on its own must not run scripts on this origin
                (
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(
                        "default-src 'none'; style-src 'unsafe-inline'; sandbox",
                    ),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => {
            tracing::debug!("image proxy: {url} failed: {error}");
            error_response(StatusCode::BAD_GATEWAY, "cannot fetch image")
        }
    }
}

/// HMAC-SHA256 (RFC 2104).
pub(crate) fn hmac_sha256(secret_key: &[u8], message: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut key = [0u8; 64];
    if secret_key.len() > key.len() {
        key[..32].copy_from_slice(&Sha256::digest(secret_key));
    } else {
        key[..secret_key.len()].copy_from_slice(secret_key);
    }
    let inner = Sha256::new()
        .chain_update(key.map(|byte| byte ^ 0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(key.map(|byte| byte ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

/// The HMAC of a value, in hex (upstream `new_hmac`).
pub(crate) fn new_hmac(secret_key: &str, value: &str) -> String {
    hmac_sha256(secret_key.as_bytes(), value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Is `signature` the HMAC of the value?  (constant time, upstream `is_hmac_of`)
pub(crate) fn is_hmac_of(secret_key: &str, value: &str, signature: &str) -> bool {
    let expected = new_hmac(secret_key, value);
    expected.len() == signature.len()
        && expected
            .bytes()
            .zip(signature.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// The signed `/image_proxy` url of an image (upstream `image_proxify`); a
/// `data:` image of a safe type is kept, any other `data:` url is dropped.
pub fn image_proxify(secret_key: &str, url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    let url = match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    };
    if let Some(data) = url.strip_prefix("data:image/") {
        let safe = ["gif", "png", "jpeg", "pjpeg", "webp", "tiff", "bmp"]
            .iter()
            .any(|kind| data.starts_with(&format!("{kind};base64,")));
        return if safe { url } else { String::new() };
    }
    format!(
        "/image_proxy?url={}&h={}",
        urlencode(&url),
        new_hmac(secret_key, &url)
    )
}

/// The `image_proxify` filter of the templates:
/// `{{ result.thumbnail | image_proxify(on=preferences.image_proxy) }}`;
/// without the preference the URL stays (upstream `image_proxify`).
pub fn image_proxify_filter(
    secret_key: String,
) -> impl Fn(&tera::Value, &HashMap<String, tera::Value>) -> tera::Result<tera::Value> + Send + Sync
{
    move |value, args| {
        let url = value.as_str().unwrap_or_default();
        let on = args
            .get("on")
            .and_then(tera::Value::as_bool)
            .unwrap_or(true);
        Ok(tera::Value::String(match (on, url.strip_prefix("//")) {
            (true, _) => image_proxify(&secret_key, url),
            (false, Some(rest)) => format!("https://{rest}"),
            (false, None) => url.to_string(),
        }))
    }
}

/// Is the URL pointing to a public address?
///
/// An address is checked, a name is resolved and every address must be
/// public (`sxn_core::http::is_public_ip`).  The client of the user URLs
/// checks again when it connects (a name can resolve differently then).
pub async fn is_public_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !sxn_core::http::is_public_target(&parsed) {
        return false;
    }
    let Some(url::Host::Domain(host)) = parsed.host() else {
        // an address, is_public_target checked it
        return true;
    };
    let addresses = match tokio::net::lookup_host((host, 80u16)).await {
        Ok(addresses) => addresses.collect::<Vec<_>>(),
        Err(_) => return false,
    };
    !addresses.is_empty()
        && addresses
            .iter()
            .all(|address| sxn_core::http::is_public_ip(address.ip()))
}

/// A short preview of a page (the title, the description and the first text).
///
/// It is used by the interface: hovering a result shows what is behind the link
/// without leaving the page.
async fn preview(State(state): State<SharedState>, request: Request) -> Response {
    let params = extract_params(request).await;
    let Some(url) = params.get("url").cloned() else {
        return error_response(StatusCode::BAD_REQUEST, "missing url");
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return error_response(StatusCode::BAD_REQUEST, "invalid url");
    }
    // the preview must not become a way into the local network
    if !is_public_url(&url).await {
        return error_response(StatusCode::FORBIDDEN, "url is not public");
    }

    let body = match state.search.http.get_public_text(&url, MAX_PAGE_SIZE).await {
        Ok(body) => body,
        Err(error) => {
            tracing::debug!("the preview of {url} failed: {error}");
            return error_response(StatusCode::BAD_GATEWAY, "cannot fetch the page");
        }
    };

    let title = meta_content(&body, "og:title")
        .or_else(|| meta_content(&body, "title"))
        .or_else(|| title_tag(&body))
        .unwrap_or_default();
    let description = meta_content(&body, "description")
        .or_else(|| meta_content(&body, "og:description"))
        .unwrap_or_default();
    let content = first_paragraph(&body);

    let body = json!({
        "url": url,
        "title": title,
        "description": description,
        "content": content,
    });
    (StatusCode::OK, axum::Json(body)).into_response()
}

/// The content of a `<meta>` tag.
fn meta_content(html: &str, name: &str) -> Option<String> {
    let document = sxn_engines::html::parse(html);
    let selector = format!("meta[name=\"{name}\"], meta[property=\"{name}\"]");
    let element = sxn_engines::html::select_first(&document, &selector)?;
    let content = sxn_engines::html::attr(&element, "content")?;
    let content = sxn_core::util::collapse_whitespace(&content);
    if content.is_empty() {
        None
    } else {
        Some(content)
    }
}

/// The text of the `<title>` tag.
fn title_tag(html: &str) -> Option<String> {
    let document = sxn_engines::html::parse(html);
    let element = sxn_engines::html::select_first(&document, "title")?;
    let text = sxn_engines::html::text(&element);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// The first paragraph of the page.
fn first_paragraph(html: &str) -> String {
    let document = sxn_engines::html::parse(html);
    for element in sxn_engines::html::select_all(&document, "p") {
        let text = sxn_engines::html::text(&element);
        if text.chars().count() > 60 {
            return sxn_core::util::truncate(&text, 400);
        }
    }
    String::new()
}

/// Record a click on a result (the click-through prior of the ranking).
///
/// The interface sends a beacon (a POST) to this endpoint when a result is
/// opened; the url is in the query string or in a small form body.
async fn click(State(state): State<SharedState>, request: Request) -> Response {
    let query = request.uri().query().unwrap_or_default().to_string();
    let Ok(body) = axum::body::to_bytes(request.into_body(), 4096).await else {
        return error_response(StatusCode::PAYLOAD_TOO_LARGE, "the body is too large");
    };
    let url = url::form_urlencoded::parse(query.as_bytes())
        .chain(url::form_urlencoded::parse(&body))
        .find(|(key, _)| key == "url")
        .map(|(_, url)| url.into_owned());
    let Some(url) = url else {
        return error_response(StatusCode::BAD_REQUEST, "missing url");
    };
    // a long url is not worth the memory of the click store
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() > 2048 {
        return error_response(StatusCode::BAD_REQUEST, "invalid url");
    }
    state.search.clicks.record(&url);
    StatusCode::NO_CONTENT.into_response()
}

/// The items of an RSS or Atom feed (the home page feed).
///
/// The browser cannot fetch a feed itself (cross-origin), so the instance
/// fetches it and answers with the items as JSON.
async fn feed(State(state): State<SharedState>, request: Request) -> Response {
    let params = extract_params(request).await;
    let Some(url) = params.get("url").cloned() else {
        return error_response(StatusCode::BAD_REQUEST, "missing url");
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return error_response(StatusCode::BAD_REQUEST, "invalid url");
    }
    // the feed reader must not become a way into the local network
    if !is_public_url(&url).await {
        return error_response(StatusCode::FORBIDDEN, "url is not public");
    }

    let body = match state.search.http.get_public_text(&url, MAX_PAGE_SIZE).await {
        Ok(body) => body,
        Err(error) => {
            tracing::debug!("the feed {url} failed: {error}");
            return error_response(StatusCode::BAD_GATEWAY, "cannot fetch the feed");
        }
    };

    let items = feed_items(&body);
    (
        StatusCode::OK,
        axum::Json(json!({ "url": url, "items": items })),
    )
        .into_response()
}

/// How many items of a feed the home page gets.
const FEED_ITEMS: usize = 30;

/// The items of a feed, as the JSON of the home page.
fn feed_items(xml: &str) -> Vec<serde_json::Value> {
    sxn_engines::rss::parse_items(xml)
        .into_iter()
        .filter(|item| {
            !item.title.is_empty()
                && (item.link.starts_with("http://") || item.link.starts_with("https://"))
        })
        .take(FEED_ITEMS)
        .map(|item| {
            let description = sxn_core::util::html_to_text(&item.description);
            // a one word description ("Comments" on Hacker News) is noise
            let description = if description.chars().count() < 30 {
                String::new()
            } else {
                sxn_core::util::truncate(&description, 300)
            };
            json!({
                "title": sxn_core::util::truncate(&item.title, 200),
                "link": item.link,
                "description": description,
                "published": item.pub_date,
            })
        })
        .collect()
}

/// The catalogue of the public SearXNG instances.
async fn instances(State(state): State<SharedState>, request: Request) -> Response {
    let list = match sxn_engines::instances::list(&state.search.http).await {
        Ok(list) => list,
        Err(error) => {
            tracing::warn!("the instance catalogue failed: {error}");
            Vec::new()
        }
    };

    let preferences = preferences_from_request(&state, &request);
    let theme = theme_of(
        &preferences,
        cookie_value(&request, THEME_COOKIE).as_deref(),
    );
    let mut context = common_context(&state, &preferences, theme);
    context = merge_context(
        context,
        json!({
            "instances": list,
            "count": list.len(),
        }),
    );
    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "instances.html", &context) {
        Ok(html) => html_response(html),
        Err(error) => page_error(&state, &preferences, &context, "instances.html", &error),
    }
}

/// How long the browsers keep the static files.
const STATIC_CACHE: &str = "public, max-age=86400";

/// The favicon.
async fn favicon() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, STATIC_CACHE),
        ],
        include_str!("../static/favicon.svg"),
    )
        .into_response()
}

/// The PWA assets, also available at upstream's logo route.
async fn logo(Path(resolution): Path<String>) -> Response {
    let asset = match resolution.as_str() {
        "192" | "192.png" => "icon-192.png",
        "512" | "512.png" => "icon-512.png",
        "favicon.svg" => "favicon.svg",
        _ => return error_response(StatusCode::NOT_FOUND, "not found"),
    };
    static_file(Path(asset.into())).await
}

/// Static files.
async fn static_file(Path(path): Path<String>) -> Response {
    let mut response = static_asset(path.trim_start_matches('/'));
    if response.status() == StatusCode::OK {
        // sw.js sets its own (it must be able to update itself)
        response
            .headers_mut()
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static(STATIC_CACHE));
    }
    response
}

/// The response of a static file.
fn static_asset(path: &str) -> Response {
    match path {
        "style.css" => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
            crate::STYLE_CSS,
        )
            .into_response(),
        "app.js" => (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            )],
            crate::APP_JS,
        )
            .into_response(),
        "favicon.svg" => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/svg+xml")],
            include_str!("../static/favicon.svg"),
        )
            .into_response(),
        "icon-192.png" => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/png")],
            include_bytes!("../static/icon-192.png").as_slice(),
        )
            .into_response(),
        "icon-512.png" => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/png")],
            include_bytes!("../static/icon-512.png").as_slice(),
        )
            .into_response(),
        "apple-touch-icon.png" => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/png")],
            include_bytes!("../static/apple-touch-icon.png").as_slice(),
        )
            .into_response(),
        "sw.js" => (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                ),
                // the service worker must be able to update itself
                (header::CACHE_CONTROL, "max-age=0"),
            ],
            crate::SW_JS,
        )
            .into_response(),
        _ => error_response(StatusCode::NOT_FOUND, "not found"),
    }
}

/// The 404 page: a page for a browser, JSON for the other clients.
async fn not_found(State(state): State<SharedState>, request: Request) -> Response {
    if !wants_html(request.headers()) {
        return error_response(StatusCode::NOT_FOUND, "not found");
    }
    let preferences = preferences_from_request(&state, &request);
    let theme = theme_of(
        &preferences,
        cookie_value(&request, THEME_COOKIE).as_deref(),
    );
    error_page(&state, &preferences, theme, StatusCode::NOT_FOUND)
}

/// Does the client ask for a page (a browser) rather than data?
fn wants_html(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"))
}

/// The error page of a browser (upstream: a 404 page); when even that cannot
/// be rendered the plain JSON error.
fn error_page(
    state: &SharedState,
    preferences: &Preferences,
    theme: String,
    status: StatusCode,
) -> Response {
    // the msgid of the title (upstream's where it has one) and its English
    let (msgid, title, text) = match status {
        StatusCode::FORBIDDEN => (
            "access denied",
            "Access denied",
            "This instance does not answer this request.",
        ),
        StatusCode::NOT_FOUND => (
            "Page not found",
            "This page does not exist",
            "The address may be mistyped, or the page has moved. Search for what you were looking for instead.",
        ),
        _ => (
            "Something went wrong",
            "Something went wrong",
            "The instance could not build this page. Try again in a moment.",
        ),
    };
    let context = merge_context(
        common_context(state, preferences, theme),
        json!({
            "status": status.as_u16(),
            "error_msgid": msgid,
            "error_title": title,
            "error_text": text,
        }),
    );
    let context = tera::Context::from_serialize(&context).unwrap_or_default();
    match crate::i18n::render(&state.templates, "error.html", &context) {
        Ok(html) => (
            status,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            html,
        )
            .into_response(),
        Err(error) => {
            tracing::error!("failed to render 'error.html': {}", template_error(&error));
            error_response(status, title)
        }
    }
}

/// A page that cannot be rendered: log why, answer with the error page.
fn page_error(
    state: &SharedState,
    preferences: &Preferences,
    context: &tera::Context,
    name: &str,
    error: &tera::Error,
) -> Response {
    tracing::error!("failed to render '{name}': {}", template_error(error));
    let theme = context
        .get("theme")
        .and_then(|value| value.as_str())
        .unwrap_or("auto")
        .to_string();
    error_page(state, preferences, theme, StatusCode::INTERNAL_SERVER_ERROR)
}

// -------------------------------------------------------------- utilities --

/// The category of the search: the one of the request, otherwise the default
/// of the preferences.
fn chosen_category(
    params: &HashMap<String, String>,
    preferences: &Preferences,
    known: &[String],
) -> String {
    // a category of the engines (upstream: `categories`) or of miyami
    let valid = |category: &str| {
        categories::ALL.contains(&category) || known.iter().any(|known| known == category)
    };
    if let Some(value) = params.get("categories") {
        if let Some(category) = value.split(',').map(str::trim).find(|c| valid(c)) {
            return category.to_string();
        }
    }
    preferences
        .categories()
        .into_iter()
        .find(|category| valid(category))
        .unwrap_or_else(|| categories::GENERAL.to_string())
}

/// The highest page number (the engines multiply it into offsets).
const MAX_PAGENO: usize = 1000;

/// The page, safe search level, time range and timeout of a search, checked
/// like upstream `webadapter.py`: a bad value is an error (400), never a panic
/// or a silent default.
fn search_params(
    params: &HashMap<String, String>,
    raw: &RawTextQuery,
    preferences: &Preferences,
    choices: &Choices,
) -> Result<(usize, SafeSearch, Option<TimeRange>, Option<f64>), String> {
    let get = |name: &str| {
        params
            .get(name)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    let invalid =
        |name: &str, value: &str| format!("Invalid value \"{value}\" for parameter {name}");

    let pageno = match get("pageno") {
        None => 1,
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|page| (1..=MAX_PAGENO).contains(page))
            .ok_or_else(|| invalid("pageno", value))?,
    };
    // upstream `parse_safesearch`: a locked level is the preference
    let safesearch = match get("safesearch").filter(|_| !choices.is_locked("safesearch")) {
        None => preferences.safesearch(),
        Some(value) => value
            .parse::<u8>()
            .ok()
            .and_then(SafeSearch::from_u8)
            .ok_or_else(|| invalid("safesearch", value))?,
    };
    // an empty value is "any time" and wins over the preferences
    let time_range = match params.get("time_range").map(|value| value.trim()) {
        None => preferences.time_range(),
        Some("" | "None") => None,
        Some(value) => Some(TimeRange::parse(value).ok_or_else(|| invalid("time_range", value))?),
    };
    // the query (`<3`) wins over the parameter, like upstream
    let timeout_limit = match (raw.timeout_limit, get("timeout_limit")) {
        (Some(limit), _) => Some(limit),
        (None, None | Some("None")) => None,
        (None, Some(value)) => Some(
            value
                .parse::<f64>()
                .ok()
                .filter(|limit| limit.is_finite() && *limit >= 0.0)
                .ok_or_else(|| invalid("timeout_limit", value))?,
        ),
    };
    Ok((pageno, safesearch, time_range, timeout_limit))
}

/// Serialize engine-specific page data for an HTML navigation link.
fn engine_data_query(data: &BTreeMap<String, BTreeMap<String, String>>) -> String {
    let mut query = String::new();
    for (engine, values) in data {
        for (key, value) in values {
            let field = urlencode(&format!("engine_data-{engine}-{key}"));
            let value = urlencode(value);
            query.push_str(&format!("&amp;{field}={value}"));
        }
    }
    query
}

/// Parse the `engine_data-*` parameters.
fn parse_engine_data(
    params: &HashMap<String, String>,
    engines: &sxn_engines::EngineRegistry,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut data: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (key, value) in params {
        if let Some(rest) = key.strip_prefix("engine_data-") {
            // Engine names can themselves contain hyphens in local settings.
            let pair = rest.match_indices('-').rev().find_map(|(index, _)| {
                let (engine, key) = rest.split_at(index);
                engines.get(engine).map(|_| (engine, &key[1..]))
            });
            if let Some((engine, name)) = pair {
                data.entry(engine.to_string())
                    .or_default()
                    .insert(name.to_string(), value.clone());
            }
        }
    }
    data
}

/// The message of a template error including its causes.
fn template_error(error: &tera::Error) -> String {
    let mut message = error.to_string();
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

/// HTML response.
fn html_response(html: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

/// JSON error response.
fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "error": message }))).into_response()
}

/// Error response.
fn error_response(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "error": message }))).into_response()
}

/// Percent encoding.
fn urlencode(value: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(value, SET).to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        default_headers, feed_items, hmac_sha256, human_duration, image_proxify, is_hmac_of,
        is_public_url, new_hmac,
    };

    #[test]
    fn abstract_cards_require_a_real_wikipedia_host() {
        use sxn_core::model::Answer;
        for (url, expected) in [
            ("https://wikipedia.org/wiki/Rust", true),
            ("https://en.wikipedia.org:443/wiki/Rust", true),
            ("https://notwikipedia.org/wiki/Rust", false),
            ("https://wikipedia.org.example/wiki/Rust", false),
            ("https://en.wikipedia.org@example.org/wiki/Rust", false),
            ("en.wikipedia.org", false),
        ] {
            let answer = Answer {
                answer: "Rust abstract".into(),
                url: Some(url.into()),
                ..Default::default()
            };
            assert_eq!(
                !super::abstract_card(&[answer]).is_empty(),
                expected,
                "{url}"
            );
        }
    }

    #[test]
    fn durations_are_for_people() {
        assert_eq!(human_duration(45), "45 s");
        assert_eq!(human_duration(60 * 12 + 5), "12 min");
        assert_eq!(human_duration(3600 + 60 * 12), "1 h 12 min");
        assert_eq!(human_duration(86400 * 3 + 3600 * 4 + 59), "3 d 4 h");
    }

    #[test]
    fn a_feed_becomes_items() {
        let xml = r#"<rss><channel>
            <item><title>One</title><link>https://example.com/1</link>
                  <description>&lt;p&gt;The &lt;b&gt;text&lt;/b&gt; of the item is long enough to be shown.&lt;/p&gt;</description>
                  <pubDate>Mon, 01 Jan 2024 10:00:00 GMT</pubDate></item>
            <item><title>No link</title></item>
        </channel></rss>"#;
        let items = feed_items(xml);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["title"], "One");
        let description = items[0]["description"].as_str().unwrap();
        assert!(description.contains("The text"), "{description}");
        assert_eq!(items[0]["published"], "Mon, 01 Jan 2024 10:00:00 GMT");
    }

    #[tokio::test]
    async fn local_urls_are_not_public() {
        for url in [
            "http://127.0.0.1/",
            "http://localhost:8080/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "file:///etc/passwd",
        ] {
            assert!(!is_public_url(url).await, "{url} must not be public");
        }
        // an address literal needs no DNS
        assert!(is_public_url("http://8.8.8.8/a.png").await);
        assert!(is_public_url("http://[2606:4700::1111]/a.png").await);
    }

    #[test]
    fn the_hmac_is_hmac_sha256() {
        // RFC 4231, test case 2
        assert_eq!(
            new_hmac("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // RFC 4231, test case 6: a key longer than the block
        let mac = hmac_sha256(
            &[0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
        );
        let hex: String = mac.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );

        let signature = new_hmac("Jefe", "a value");
        assert!(is_hmac_of("Jefe", "a value", &signature));
        assert!(!is_hmac_of("Jefe", "a value", &signature[..10]));
        assert!(!is_hmac_of("Jefe", "another value", &signature));
        assert!(!is_hmac_of("other", "a value", &signature));
    }

    #[test]
    fn images_are_proxified() {
        let url = image_proxify("secret", "//example.com/a b.png");
        assert_eq!(
            url,
            format!(
                "/image_proxy?url=https%3A%2F%2Fexample.com%2Fa%20b.png&h={}",
                new_hmac("secret", "https://example.com/a b.png")
            )
        );
        let png = "data:image/png;base64,iVBORw0KGgo=";
        assert_eq!(image_proxify("secret", png), png);
        assert_eq!(
            image_proxify("secret", "data:image/svg+xml;base64,PHN2Zz4="),
            ""
        );
        assert_eq!(image_proxify("secret", ""), "");
    }

    #[test]
    fn the_settings_replace_the_default_headers() {
        let settings = [
            ("Referrer-Policy".to_string(), "same-origin".to_string()),
            ("X-Robots-Tag".to_string(), "noindex".to_string()),
            ("bad header".to_string(), "x".to_string()),
        ]
        .into_iter()
        .collect();
        let headers = default_headers(&settings);
        let get = |name: &str| {
            headers
                .iter()
                .find(|(header, _)| header == name)
                .map(|(_, value)| value.to_str().unwrap().to_string())
        };
        assert_eq!(get("referrer-policy").as_deref(), Some("same-origin"));
        assert_eq!(get("x-robots-tag").as_deref(), Some("noindex"));
        assert_eq!(get("x-content-type-options").as_deref(), Some("nosniff"));
        assert_eq!(headers.len(), 5);
    }
}
