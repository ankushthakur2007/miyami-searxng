//! Search orchestration: dispatch the query to all engines and merge the results.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use sxn_core::engine::{EngineError, EngineResponse, SearchContext};
use sxn_core::http::HttpClient;
use sxn_core::model::{
    Answer, EngineRef, EngineStatus, Infobox, SafeSearch, SearchResponse, SearchResult, TimeRange,
};
use sxn_core::settings::{SearchSettings, Settings};
use sxn_core::util::dedup_key;
use tokio::sync::{OnceCell, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;

use sxn_engines::EngineRegistry;

use crate::clicks::ClickStore;
use crate::ranking;
use crate::state::Stats;

/// A search request (already resolved from the HTTP request).
///
/// Two equal requests (`Debug` output) are the same search: identical searches
/// that run at the same time share one set of engine requests.
#[derive(Debug, Clone)]
pub struct SearchRequest {
    /// The query without bangs and operators (what most engines get).
    pub query: String,
    /// The query with its operators, for the engines that understand them.
    pub operator_query: String,
    /// The query without bangs, operators kept (upstream
    /// `search_query.query`): the answerers and the engines of their own
    /// syntax (dictionaries, currencies) read it.
    pub full_query: String,
    /// The raw query (with bangs).
    pub raw_query: String,
    /// Engines to query.
    pub engines: Vec<EngineRef>,
    /// Categories of the search.
    pub categories: Vec<String>,
    /// Language code.
    pub language: String,
    /// Locale of the client.
    pub locale: Option<String>,
    /// Safe-search level.
    pub safesearch: SafeSearch,
    /// Page number.
    pub pageno: usize,
    /// Time range filter.
    pub time_range: Option<TimeRange>,
    /// The timeout the user asked for (seconds, finite and not negative).
    pub timeout_limit: Option<f64>,
    /// Engine specific parameters (sorted, so equal requests look equal).
    pub engine_data: BTreeMap<String, BTreeMap<String, String>>,
    /// The operators of the query (`site:`, `filetype:`, ...).
    pub operators: sxn_core::operators::Operators,
}

/// The result of a search.
#[derive(Debug, Clone)]
pub struct SearchOutcome {
    /// The merged response.
    pub response: SearchResponse,
    /// Per engine timings.
    pub timings: Vec<(String, f64)>,
    /// A URL the user should be redirected to (external bang).
    pub redirect_url: Option<String>,
}

/// Executes searches.
pub struct SearchService {
    /// The settings.
    pub settings: Arc<Settings>,
    /// The engine registry.
    pub engines: Arc<EngineRegistry>,
    /// The shared HTTP client.
    pub http: Arc<HttpClient>,
    /// Limits the number of concurrent engine requests.
    pub semaphore: Arc<Semaphore>,
    /// Maximum number of engines queried in parallel.
    pub max_concurrent: usize,
    /// The clicks of the users (the click-through prior of the ranking).
    pub clicks: Arc<ClickStore>,
    /// The statistics and the suspensions of the engines.
    pub stats: Arc<Stats>,
    /// The searches running right now (key: the request).
    inflight: DashMap<String, Arc<OnceCell<SearchOutcome>>>,
}

impl SearchService {
    /// Create a new search service.
    pub fn new(settings: Arc<Settings>, engines: Arc<EngineRegistry>) -> anyhow::Result<Self> {
        let http = Arc::new(HttpClient::from_settings(&settings)?);
        // upstream's limit of concurrent requests is `pool_connections`
        // (`max_connections`); `pool_maxsize` only counts idle connections, and
        // 20 permits let one hanging engine starve every other one under load
        let max_concurrent = settings.outgoing.pool_connections.max(4);
        Ok(Self {
            settings,
            engines,
            http,
            semaphore: Arc::new(Semaphore::new(max_concurrent)),
            max_concurrent,
            clicks: Arc::new(ClickStore::new()),
            stats: Arc::new(Stats::default()),
            inflight: DashMap::new(),
        })
    }

    /// Run a search.
    ///
    /// Identical searches that run at the same time share one set of engine
    /// requests (single flight); the outcome is not kept after the search.
    pub async fn search(&self, request: &SearchRequest) -> SearchOutcome {
        let key = format!("{request:?}");
        let flight = Arc::clone(&self.inflight.entry(key.clone()).or_default());
        let _landing = Landing {
            inflight: &self.inflight,
            key,
            flight: flight.clone(),
        };
        // when the caller that runs the search goes away, a waiting one takes over
        flight.get_or_init(|| self.execute(request)).await.clone()
    }

    /// The number of searches running right now (0 when the instance is idle).
    pub fn in_flight(&self) -> usize {
        self.inflight.len()
    }

    /// Query the engines and merge their answers.
    async fn execute(&self, request: &SearchRequest) -> SearchOutcome {
        let started = Instant::now();
        let mut statuses: Vec<EngineStatus> = Vec::new();

        // upstream `search_answerers`: an answered query asks no engine
        let locale = request.locale.as_deref().unwrap_or_default();
        let answers = crate::answerers::ask(&request.full_query, locale);
        if !answers.is_empty() {
            let mut response = SearchResponse::new(request.query.clone());
            response.answers = answers;
            return SearchOutcome {
                response,
                timings: vec![("total".to_string(), 0.0)],
                redirect_url: None,
            };
        }

        // the engines to call (upstream `Search._get_requests`)
        let mut calls = Vec::new();
        for engine_ref in &request.engines {
            let Some(engine) = self.engines.get(&engine_ref.name) else {
                continue;
            };
            if let Some(reason) = self.stats.suspended(&engine_ref.name) {
                statuses.push(EngineStatus {
                    name: engine_ref.name.clone(),
                    status: "suspended".into(),
                    error: Some(format!("Suspended: {reason}")),
                    timing: 0.0,
                    result_count: 0,
                });
                continue;
            }
            // an engine is not asked for a page or a time range it cannot answer
            let capabilities = self.engines.capabilities(&engine_ref.name);
            let accepted = capabilities.accepts(
                request.pageno,
                request.time_range.is_some(),
                self.settings.search.max_page,
            );
            if !accepted {
                continue;
            }
            // an engine that refuses an empty query takes only its own syntax
            // (dictionaries, currencies): like upstream's processors it reads
            // the whole query, a quoted phrase or a `-word` included
            let query = if engine.supports_operators() {
                &request.operator_query
            } else if !engine.accepts_query("") {
                &request.full_query
            } else {
                &request.query
            };
            // a query of operators only leaves nothing for the other engines;
            // the currency and dictionary engines only take their syntax
            if query.is_empty() || !engine.accepts_query(query) {
                continue;
            }
            let engine_settings = self.settings.engine(&engine_ref.name);
            // the engine timeout defaults to `outgoing.request_timeout`
            let timeout = engine_settings
                .and_then(|engine| engine.timeout)
                .unwrap_or(self.settings.outgoing.request_timeout);
            let mut context = SearchContext {
                query: query.clone(),
                pageno: request.pageno,
                safesearch: request.safesearch,
                time_range: request.time_range,
                language: request.language.clone(),
                locale: request.locale.clone(),
                http: self.http.for_engine(&engine_ref.name),
                deadline: None,
                params: request
                    .engine_data
                    .get(&engine_ref.name)
                    .map(|data| data.clone().into_iter().collect())
                    .unwrap_or_default(),
                settings: Arc::new(engine_settings.cloned().unwrap_or_default()),
            };
            // upstream `params['category']`: the tab being searched (piratebay)
            context
                .params
                .entry("category".into())
                .or_insert_with(|| engine_ref.category.clone());
            // upstream `OnlineProcessor.get_params`: the locale of the search
            if capabilities.send_accept_language_header {
                let language = context.accept_language();
                context.http = Arc::new(context.http.with_header("Accept-Language", &language));
            }
            calls.push((engine_ref.name.clone(), engine, context, timeout));
        }

        // upstream: the slowest engine sets the timeout of the search, the user
        // may change it, `max_request_timeout` caps both
        let default_timeout = calls.iter().map(|call| call.3).fold(0.0, f64::max);
        let timeout = actual_timeout(
            default_timeout,
            request.timeout_limit,
            self.settings.outgoing.max_request_timeout,
        );
        // the deadline counts from the start: the wait for a permit is part of it
        let deadline = started + seconds(timeout);
        // a timeout the user made shorter is not the fault of the engine
        let user_cut = request
            .timeout_limit
            .is_some_and(|limit| limit < default_timeout);

        let mut tasks: JoinSet<EngineOutcome> = JoinSet::new();
        for (name, engine, mut context, _) in calls {
            context.deadline = Some(deadline);
            let semaphore = self.semaphore.clone();
            tasks.spawn(async move {
                // `waited`: the engine lost time to a busy instance, so a
                // timeout is not its fault (or every engine is suspended
                // under load)
                let (permit, waited) = match semaphore.clone().try_acquire_owned() {
                    Ok(permit) => (Some(permit), false),
                    Err(_) => {
                        let permit = tokio::time::timeout_at(deadline, semaphore.acquire_owned());
                        (permit.await.ok().and_then(Result::ok), true)
                    }
                };
                // the permit is held until the end of the task
                let result = match &permit {
                    Some(_) => tokio::time::timeout_at(deadline, engine.search(&context))
                        .await
                        .unwrap_or(Err(EngineError::Timeout)),
                    None => Err(EngineError::Timeout),
                };
                EngineOutcome {
                    name,
                    // "nothing found" is an answer, not a failure
                    result: match result {
                        Err(EngineError::NoResults) => Ok(EngineResponse::default()),
                        result => result,
                    },
                    // upstream measures from the start of the search
                    duration: started.elapsed().as_secs_f64(),
                    cut_off: waited || user_cut,
                }
            });
        }

        // every task ends by the deadline, so these are the partial results
        // when it fires
        let mut outcomes: Vec<EngineOutcome> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(outcome) = joined {
                outcomes.push(outcome);
            }
        }

        let total = started.elapsed().as_secs_f64();
        let mut response = SearchResponse::new(request.query.clone());
        let mut timings: Vec<(String, f64)> = Vec::new();
        let mut merged: Vec<SearchResult> = Vec::new();
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut suggestions: Vec<Vec<String>> = Vec::new();
        let mut corrections: Vec<Vec<String>> = Vec::new();

        for outcome in outcomes {
            timings.push((outcome.name.clone(), outcome.duration));

            match outcome.result {
                Ok(engine_response) => {
                    // an empty answer is a success (nothing may exist), but a
                    // run of them is how a broken parser looks in the stats
                    self.stats.record_success(
                        &outcome.name,
                        outcome.duration,
                        engine_response.is_empty(),
                    );
                    statuses.push(EngineStatus {
                        name: outcome.name.clone(),
                        status: "success".into(),
                        error: None,
                        timing: outcome.duration,
                        result_count: engine_response.results.len(),
                    });
                    ranking::merge_results(
                        &mut merged,
                        &mut keys,
                        &outcome.name,
                        engine_response.results,
                    );
                    suggestions.push(engine_response.suggestions);
                    corrections.push(engine_response.corrections);
                    if !engine_response.engine_data.is_empty() {
                        response
                            .engine_data
                            .entry(outcome.name.clone())
                            .or_default()
                            .extend(engine_response.engine_data);
                    }
                    for answer in engine_response.answers {
                        push_answer(&mut response.answers, answer);
                    }
                    for infobox in engine_response.infoboxes {
                        push_infobox(&mut response.infoboxes, infobox);
                    }
                }
                Err(error) => {
                    tracing::debug!(
                        "engine '{}' failed after {:.3}s: {}",
                        outcome.name,
                        outcome.duration,
                        error
                    );
                    let error_type = error.error_type();
                    self.stats
                        .record_error(&outcome.name, outcome.duration, error_type);
                    let search_settings = &self.settings.search;
                    if let Some(seconds) = suspension(&error, outcome.cut_off, search_settings) {
                        self.stats
                            .suspend(&outcome.name, error_type, seconds, search_settings);
                    }
                    statuses.push(EngineStatus {
                        name: outcome.name.clone(),
                        status: "failure".into(),
                        error: Some(error_type.to_string()),
                        timing: outcome.duration,
                        result_count: 0,
                    });
                }
            }
        }

        // the operators filter the results (site:, filetype:, ...)
        if !request.operators.is_empty() {
            merged.retain(|result| {
                sxn_core::operators::matches(
                    &request.operators,
                    &result.url,
                    &result.title,
                    &result.content,
                    result.published_date.as_deref(),
                )
            });
        }

        self.rank(
            &mut merged,
            &request.query,
            &response.infoboxes,
            &response.answers,
        );
        response.results = merged;
        response.suggestions = ranking::suggestions(&suggestions, &request.query);
        response.corrections = ranking::corrections(&corrections, &request.query);
        response.unresponsive_engines = statuses
            .into_iter()
            .filter(|status| status.status != "success")
            .collect();
        response.timings = timings.clone();
        response.paging = request.pageno > 0;

        // keep the total duration as the last (slowest) timing entry
        timings.push(("total".to_string(), total));

        SearchOutcome {
            response,
            timings,
            redirect_url: None,
        }
    }
}

impl SearchService {
    /// Score and sort the merged results.
    fn rank(
        &self,
        results: &mut Vec<SearchResult>,
        query: &str,
        infoboxes: &[Infobox],
        answers: &[Answer],
    ) {
        let weight = |name: &str| self.engines.weight(name) * self.engines.trust(name);
        let clicks = |url: &str| self.clicks.bonus(url);
        let context = ranking::Context {
            query,
            weight: &weight,
            clicks: &clicks,
            infoboxes,
            answers,
        };
        ranking::rank(results, &context, &ranking::Tuning::default());
    }

    /// Merge the results that a plugin made equal (`oa_doi_rewrite`, a
    /// `hostnames` rule) and rank them again: upstream runs `on_result`
    /// before its merge, so it shows them as one result.
    pub fn merge_duplicates(&self, response: &mut SearchResponse) {
        let results = &mut response.results;
        let count = results.len();
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut merged: Vec<SearchResult> = Vec::with_capacity(count);
        for result in results.drain(..) {
            let key = dedup_key(&result.url);
            match keys.get(&key) {
                Some(&position) => ranking::merge_into(&mut merged[position], result),
                None => {
                    keys.insert(key, merged.len());
                    merged.push(result);
                }
            }
        }
        *results = merged;
        if results.len() != count {
            self.rank(
                results,
                &response.query,
                &response.infoboxes,
                &response.answers,
            );
        }
    }
}

/// Add an answer unless an equal one is there (upstream `AnswerSet.add`: a
/// plain answer is equal by its text).
pub fn push_answer(answers: &mut Vec<Answer>, answer: Answer) {
    let equal = |other: &Answer| other.answer == answer.answer && other.kind == answer.kind;
    if !answers.iter().any(equal) {
        answers.push(answer);
    }
}

/// Add an infobox, or merge it into the one of the same entity (upstream
/// `merge_two_infoboxes`; the id is the article, so the panels of Wikipedia
/// and Wikidata become one): the links are joined, a field one lacks is
/// taken from the other, and of two texts the longer wins (whichever engine
/// answers first).  Of two entities with one name ("rust": Wikipedia's page
/// is the oxide, Wikidata's choice the language) only Wikidata's is shown.
pub fn push_infobox(infoboxes: &mut Vec<Infobox>, infobox: Infobox) {
    let key = dedup_key(&infobox.id);
    let Some(origin) = infoboxes
        .iter_mut()
        .find(|other| dedup_key(&other.id) == key)
    else {
        let label = |infobox: &Infobox| infobox.content["label"].as_str().map(str::to_lowercase);
        let source = encyclopedia_source(&infobox);
        let homonym = label(&infobox).and_then(|name| {
            infoboxes.iter_mut().find(|other| {
                matches!(
                    (source, encyclopedia_source(other)),
                    (Some("wikipedia"), Some("wikidata")) | (Some("wikidata"), Some("wikipedia"))
                ) && label(other).as_ref() == Some(&name)
            })
        });
        match homonym {
            None => infoboxes.push(infobox),
            Some(other) if source == Some("wikidata") => *other = infobox,
            Some(_) => {}
        }
        return;
    };
    for link in infobox.urls {
        let link_key = dedup_key(&link.url);
        if !origin
            .urls
            .iter()
            .any(|other| dedup_key(&other.url) == link_key)
        {
            origin.urls.push(link);
        }
    }
    let (Some(content), serde_json::Value::Object(fields)) =
        (origin.content.as_object_mut(), infobox.content)
    else {
        return;
    };
    for (name, value) in fields {
        let field = content.entry(name).or_insert(serde_json::Value::Null);
        let take = match (&*field, &value) {
            (serde_json::Value::String(old), serde_json::Value::String(new)) => {
                new.len() > old.len()
            }
            (serde_json::Value::Array(old), _) => old.is_empty(),
            (old, _) => old.is_null(),
        };
        if take {
            *field = value;
        }
    }
}

/// Identify encyclopedia panels by their source link, even if the configured
/// engine was renamed. A merged panel has priority as Wikidata's panel.
fn encyclopedia_source(infobox: &Infobox) -> Option<&'static str> {
    let mut source = None;
    for link in &infobox.urls {
        let Ok(url) = url::Url::parse(&link.url) else {
            continue;
        };
        let host = url.host_str().unwrap_or_default();
        if host == "wikidata.org" || host.ends_with(".wikidata.org") {
            return Some("wikidata");
        }
        if host == "wikipedia.org" || host.ends_with(".wikipedia.org") {
            source = Some("wikipedia");
        }
    }
    source
}

/// Takes a finished (or abandoned) search out of the running ones.
struct Landing<'a> {
    inflight: &'a DashMap<String, Arc<OnceCell<SearchOutcome>>>,
    key: String,
    flight: Arc<OnceCell<SearchOutcome>>,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        // a newer search with the same key is not ours to remove
        self.inflight
            .remove_if(&self.key, |_, flight| Arc::ptr_eq(flight, &self.flight));
    }
}

/// The timeout of the whole search in seconds (upstream
/// `Search._get_requests`): the slowest engine timeout, or the timeout the
/// user asked for, never above `max_request_timeout` (when it is set).
fn actual_timeout(default_timeout: f64, timeout_limit: Option<f64>, max_request: f64) -> f64 {
    let max_request = (max_request > 0.0).then_some(max_request);
    match (max_request, timeout_limit) {
        (None, None) => default_timeout,
        (None, Some(limit)) => default_timeout.min(limit),
        (Some(max), None) => default_timeout.min(max),
        (Some(max), Some(limit)) => limit.min(max),
    }
}

/// Seconds as a duration: a broken value (negative, NaN, huge) cannot panic.
fn seconds(value: f64) -> Duration {
    Duration::try_from_secs_f64(value.min(3600.0)).unwrap_or(Duration::ZERO)
}

/// Does the error suspend the engine (upstream `online.py`), and for how long
/// (`Some(None)`: the growing `ban_time_on_fail`)?  Network errors and
/// timeouts suspend, a blocking answer for its `suspended_times`, a parser
/// error does not; nor does a timeout the engine is not to blame for.
fn suspension(
    error: &EngineError,
    cut_off: bool,
    settings: &SearchSettings,
) -> Option<Option<u64>> {
    match error {
        EngineError::Captcha => Some(Some(settings.suspended_time("SearxEngineCaptcha"))),
        EngineError::CaptchaFor(seconds) => Some(Some(*seconds)),
        EngineError::TooManyRequests => {
            Some(Some(settings.suspended_time("SearxEngineTooManyRequests")))
        }
        EngineError::AccessDenied => Some(Some(settings.suspended_time("SearxEngineAccessDenied"))),
        EngineError::Blocked(kind) => Some(Some(settings.suspended_time(kind))),
        EngineError::Timeout if !cut_off => Some(None),
        EngineError::Http(_) => Some(None),
        _ => None,
    }
}

/// The outcome of a single engine call.
struct EngineOutcome {
    name: String,
    result: Result<EngineResponse, EngineError>,
    duration: f64,
    /// The search stopped the engine (the user cut its time short or it had
    /// to wait for a permit): a timeout is not the engine's fault.
    cut_off: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panels_of_one_entity_are_merged() {
        let panel = |engine: &str, id: &str, content: serde_json::Value, link: &str| Infobox {
            id: id.into(),
            engine: engine.into(),
            content,
            urls: vec![sxn_core::model::InfoboxLink {
                url: link.into(),
                title: Some(engine.into()),
                description: None,
                engine: Some(engine.into()),
            }],
        };
        let wikipedia = panel(
            "wikipedia",
            "https://en.wikipedia.org/wiki/Paris",
            serde_json::json!({"label": "Paris", "description": "Capital of France",
                "abstract": "Paris is the capital and largest city of France.", "image": null}),
            "https://en.wikipedia.org/wiki/Paris",
        );
        let wikidata = panel(
            "wikidata",
            "https://en.m.wikipedia.org/wiki/Paris",
            serde_json::json!({"label": "Paris", "description": "capital and most populous city in France",
                "image": "https://commons.wikimedia.org/wiki/Special:FilePath/Paris.jpg",
                "properties": [{"name": "country", "value": "France"}]}),
            "https://www.wikidata.org/wiki/Q90",
        );
        let other = panel(
            "wikidata",
            "Q1",
            serde_json::json!({"label": "Universe"}),
            "https://www.wikidata.org/wiki/Q1",
        );
        for order in [
            [&wikipedia, &wikidata, &other],
            [&wikidata, &wikipedia, &other],
        ] {
            let mut infoboxes = Vec::new();
            for infobox in order {
                push_infobox(&mut infoboxes, infobox.clone());
            }
            assert_eq!(infoboxes.len(), 2);
            let merged = &infoboxes[0];
            // the texts do not depend on the order
            assert_eq!(
                merged.content["description"],
                "capital and most populous city in France"
            );
            assert_eq!(
                merged.content["abstract"],
                "Paris is the capital and largest city of France."
            );
            assert_eq!(
                merged.content["image"],
                "https://commons.wikimedia.org/wiki/Special:FilePath/Paris.jpg"
            );
            assert_eq!(merged.content["properties"][0]["value"], "France");
            assert_eq!(merged.urls.len(), 2);
        }

        // two entities of one name: Wikidata's
        let oxide = panel(
            "wikipedia",
            "https://en.wikipedia.org/wiki/Rust",
            serde_json::json!({"label": "Rust", "abstract": "Rust is a mixture of iron oxides."}),
            "https://en.wikipedia.org/wiki/Rust",
        );
        let language = panel(
            "wikidata",
            "https://en.wikipedia.org/wiki/Rust_%28programming_language%29",
            serde_json::json!({"label": "Rust", "properties": []}),
            "https://www.wikidata.org/wiki/Q575650",
        );
        for order in [[&oxide, &language], [&language, &oxide]] {
            let mut infoboxes = Vec::new();
            for infobox in order {
                push_infobox(&mut infoboxes, infobox.clone());
            }
            assert_eq!(infoboxes.len(), 1);
            assert_eq!(infoboxes[0].id, language.id);
        }

        // A dictionary definition is a separate panel, even with the same label.
        let dictionary = panel(
            "jisho",
            "https://jisho.org/word/Rust",
            serde_json::json!({"label": "Rust", "properties": [{"name": "noun", "value": "rust"}]}),
            "https://jisho.org/word/Rust",
        );
        for order in [
            [&oxide, &dictionary, &language],
            [&dictionary, &language, &oxide],
        ] {
            let mut infoboxes = Vec::new();
            for infobox in order {
                push_infobox(&mut infoboxes, infobox.clone());
            }
            assert_eq!(infoboxes.len(), 2);
            assert!(infoboxes.iter().any(|info| info.id == language.id));
            assert!(infoboxes.iter().any(|info| info.id == dictionary.id));
        }
    }

    #[test]
    fn the_timeout_of_the_search_follows_upstream() {
        // no user limit: the slowest engine, capped by max_request_timeout
        assert_eq!(actual_timeout(3.0, None, 10.0), 3.0);
        assert_eq!(actual_timeout(12.0, None, 10.0), 10.0);
        // a user limit replaces it, still capped
        assert_eq!(actual_timeout(3.0, Some(1.5), 10.0), 1.5);
        assert_eq!(actual_timeout(3.0, Some(6.0), 10.0), 6.0);
        assert_eq!(actual_timeout(3.0, Some(60.0), 10.0), 10.0);
        // without a maximum the user cannot go above the engines
        assert_eq!(actual_timeout(3.0, Some(60.0), 0.0), 3.0);
        assert_eq!(actual_timeout(3.0, None, 0.0), 3.0);
        // broken values never panic
        assert_eq!(seconds(-1.0), Duration::ZERO);
        assert_eq!(seconds(f64::INFINITY), Duration::from_secs(3600));
        assert!(seconds(f64::NAN) <= Duration::from_secs(3600));
    }

    #[test]
    fn the_errors_that_suspend_follow_upstream() {
        let settings = SearchSettings::default();
        let captcha = suspension(&EngineError::Captcha, false, &settings);
        assert_eq!(captcha, Some(Some(86400)));
        // qwant's DataDome captcha: 15 s
        let short = suspension(&EngineError::CaptchaFor(15), false, &settings);
        assert_eq!(short, Some(Some(15)));
        let blocked = suspension(&EngineError::TooManyRequests, false, &settings);
        assert_eq!(blocked, Some(Some(3600)));
        let http = suspension(&EngineError::Http("HTTP 503".into()), false, &settings);
        assert_eq!(http, Some(None));
        assert_eq!(
            suspension(&EngineError::Timeout, false, &settings),
            Some(None)
        );
        // the user cut the search short: not the engine's fault
        assert_eq!(suspension(&EngineError::Timeout, true, &settings), None);
        let parse = suspension(&EngineError::Parse("x".into()), false, &settings);
        assert_eq!(parse, None);
    }
}
