//! The ranking evaluator: it replays a recorded corpus of real searches (each
//! engine's ordered answer, `tests/ranking/corpus.json`) through three
//! rankings and scores them against graded judgments
//! (`tests/ranking/judgments.json`: 3 = the result the user wants, 2 =
//! strongly relevant, 0 = noise, a page without a grade = 1, relevant):
//!
//! * `current`: the baseline ranking implementation (a frozen copy),
//! * `upstream`: SearXNG's `calculate_score` and `get_ordered_results`,
//! * `new`: `sxn_web::ranking` with the weights of `deploy/settings.yml`,
//!   and the same with one rule turned off at a time.
//!
//! `cargo test -p sxn-web --test ranking -- --nocapture` prints the table.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use serde::Deserialize;
use sxn_core::model::{Infobox, InfoboxLink, ResultKind, SearchResult};
use sxn_core::settings::Settings;
use sxn_web::ranking::{self, Context, Tuning};

#[derive(Deserialize)]
struct Corpus {
    queries: Vec<Recorded>,
}

#[derive(Deserialize)]
struct Recorded {
    q: String,
    intent: String,
    engines: Vec<EngineAnswer>,
    #[serde(default)]
    infoboxes: Vec<RecordedInfobox>,
}

#[derive(Deserialize)]
struct EngineAnswer {
    name: String,
    results: Vec<Item>,
    #[serde(default)]
    suggestions: Vec<String>,
}

#[derive(Deserialize)]
struct Item {
    url: String,
    title: String,
    content: String,
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    img: bool,
    #[serde(default)]
    date: Option<String>,
}

#[derive(Deserialize)]
struct RecordedInfobox {
    engine: String,
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    official: Vec<String>,
    #[serde(default)]
    urls: Vec<String>,
}

/// The grades of a query: url -> grade (a page without one is 1).
#[derive(Deserialize)]
struct Judged {
    #[serde(rename = "3", default)]
    wanted: BTreeMap<String, String>,
    #[serde(rename = "2", default)]
    strong: Vec<String>,
    #[serde(rename = "0", default)]
    noise: Vec<String>,
}

fn data(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/ranking")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn corpus() -> Vec<Recorded> {
    serde_json::from_str::<Corpus>(&data("corpus.json"))
        .unwrap()
        .queries
}

fn judgments() -> HashMap<String, HashMap<String, u8>> {
    let raw: BTreeMap<String, Judged> = serde_json::from_str(&data("judgments.json")).unwrap();
    raw.into_iter()
        .map(|(query, judged)| {
            let mut grades = HashMap::new();
            for url in judged.noise {
                grades.insert(page_key(&url), 0);
            }
            for url in judged.strong {
                grades.insert(page_key(&url), 2);
            }
            for url in judged.wanted.into_keys() {
                grades.insert(page_key(&url), 3);
            }
            (query, grades)
        })
        .collect()
}

/// The page a URL shows, for the judgments and the duplicate count: the
/// scheme, `www.`/`m.`, a trailing slash, an AMP version and the tracking
/// parameters do not make another page.
fn page_key(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return url.trim().to_lowercase();
    };
    let mut host = parsed.host_str().unwrap_or_default().to_lowercase();
    for prefix in ["www.", "m.", "mobile.", "amp."] {
        if let Some(rest) = host.strip_prefix(prefix) {
            host = rest.to_string();
        }
    }
    let host = host.replace(".m.wikipedia.org", ".wikipedia.org");
    let path = percent_encoding::percent_decode_str(parsed.path()).decode_utf8_lossy();
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix("/amp").unwrap_or(path);
    let path = path.strip_suffix("/index.html").unwrap_or(path);
    let mut query: Vec<String> = parsed
        .query_pairs()
        .filter(|(key, _)| {
            let key = key.to_lowercase();
            !key.starts_with("utm_")
                && !["fbclid", "gclid", "msclkid", "amp"].contains(&key.as_str())
        })
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    query.sort();
    format!("{host}{path}?{}", query.join("&"))
}

fn host(url: &str) -> String {
    let key = page_key(url);
    key.split(['/', '?']).next().unwrap_or_default().to_string()
}

fn results_of(answer: &EngineAnswer) -> Vec<SearchResult> {
    answer
        .results
        .iter()
        .map(|item| {
            let mut result = SearchResult::new(&item.url, &item.title, &item.content);
            if let Some(template) = &item.template {
                let value = serde_json::json!({ "template": template });
                result.kind = serde_json::from_value::<ResultKind>(value).unwrap_or_default();
            }
            if item.img {
                result.img_src = Some("https://img.example/x.png".into());
            }
            result.published_date = item.date.clone();
            result
        })
        .collect()
}

fn infoboxes_of(query: &Recorded) -> Vec<Infobox> {
    query
        .infoboxes
        .iter()
        .map(|infobox| Infobox {
            id: infobox.id.clone(),
            engine: infobox.engine.clone(),
            content: serde_json::json!({
                "label": infobox.label,
                "properties": infobox.official.iter().map(|site| {
                    serde_json::json!({ "name": "official website", "value": site })
                }).collect::<Vec<_>>(),
            }),
            urls: infobox
                .urls
                .iter()
                .map(|url| InfoboxLink {
                    url: url.clone(),
                    title: None,
                    description: None,
                    engine: None,
                })
                .collect(),
        })
        .collect()
}

/// The weights of the deploy settings (`weight` times `trust`).
fn deploy_weights() -> HashMap<String, f64> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy/settings.yml");
    let settings = Settings::from_file(&path).unwrap();
    settings
        .engines
        .iter()
        .map(|engine| {
            let weight = if engine.weight <= 0.0 {
                1.0
            } else {
                engine.weight
            };
            (engine.name.clone(), weight * engine.trust)
        })
        .collect()
}

/// Baseline upstream weights (ddg definitions and wikidata 2).
fn old_weights() -> HashMap<String, f64> {
    HashMap::from([("ddg definitions".into(), 2.0), ("wikidata".into(), 2.0)])
}

/// The baseline ranking: `dedup_key`, `compute_score` (upstream's
/// formula, an agreement bonus, freshness) and the same-host penalty.
mod current {
    use super::*;

    pub fn dedup_key(url: &str) -> String {
        let Ok(parsed) = url::Url::parse(url.trim()) else {
            return url.trim().to_lowercase();
        };
        let host = parsed
            .host_str()
            .unwrap_or_default()
            .strip_prefix("www.")
            .unwrap_or_else(|| parsed.host_str().unwrap_or_default())
            .to_lowercase();
        let mut path = percent_encoding::percent_decode_str(parsed.path())
            .decode_utf8_lossy()
            .to_string();
        while path.len() > 1 && path.ends_with('/') {
            path.pop();
        }
        let mut query: Vec<String> = parsed
            .query_pairs()
            .filter(|(key, _)| !key.to_lowercase().starts_with("utm_"))
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        query.sort();
        format!("{host}{path}?{}", query.join("&"))
    }

    pub fn rank(query: &Recorded) -> Vec<SearchResult> {
        let weights = old_weights();
        let weight = |name: &str| weights.get(name).copied().unwrap_or(1.0);
        let trust = |name: &str| if name == "duckduckgo" { 1.1 } else { 1.0 };
        let mut merged: Vec<SearchResult> = Vec::new();
        let mut keys: HashMap<String, usize> = HashMap::new();
        for answer in &query.engines {
            for (index, mut result) in results_of(answer).into_iter().enumerate() {
                result.engines.insert(answer.name.clone());
                result.positions.push(index + 1);
                match keys.get(&dedup_key(&result.url)) {
                    Some(&at) => {
                        merged[at].engines.insert(answer.name.clone());
                        merged[at].positions.push(index + 1);
                    }
                    None => {
                        keys.insert(dedup_key(&result.url), merged.len());
                        merged.push(result);
                    }
                }
            }
        }
        for result in &mut merged {
            let mut factor: f64 = result.engines.iter().map(|e| weight(e)).product();
            factor *= result.positions.len() as f64;
            let mut score: f64 = result.positions.iter().map(|p| factor / *p as f64).sum();
            let trust_sum: f64 = result.engines.iter().map(|e| trust(e)).sum();
            score *= 1.0 + 0.4 * (trust_sum - 1.0).max(0.0);
            result.score = score;
        }
        let by_score = |a: &SearchResult, b: &SearchResult| b.score.total_cmp(&a.score);
        merged.sort_by(by_score);
        let mut hosts: HashMap<String, usize> = HashMap::new();
        for result in &mut merged {
            let count = hosts.entry(host(&result.url)).or_insert(0);
            *count += 1;
            if *count > 1 {
                result.score /= 1.0 + 0.25 * (*count - 1) as f64;
            }
        }
        merged.sort_by(by_score);
        merged
    }
}

/// SearXNG (`searx/results.py`): results are equal by template, netloc, path,
/// query, fragment and image; `calculate_score`; the grouping of
/// `get_ordered_results` by category, template and image.
mod upstream {
    use super::*;

    fn key(result: &SearchResult) -> String {
        let template = serde_json::to_value(&result.kind).unwrap()["template"].to_string();
        let Ok(url) = url::Url::parse(&result.url) else {
            return result.url.clone();
        };
        let netloc = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_string(),
        };
        format!(
            "{template}|{netloc}|{}|{}|{}|{:?}",
            url.path(),
            url.query().unwrap_or_default(),
            url.fragment().unwrap_or_default(),
            result.img_src
        )
    }

    pub fn rank(query: &Recorded) -> Vec<SearchResult> {
        let weights = old_weights();
        let weight = |name: &str| weights.get(name).copied().unwrap_or(1.0);
        let mut merged: Vec<SearchResult> = Vec::new();
        let mut keys: HashMap<String, usize> = HashMap::new();
        for answer in &query.engines {
            for (index, mut result) in results_of(answer).into_iter().enumerate() {
                result.engines.insert(answer.name.clone());
                let key = key(&result);
                match keys.get(&key) {
                    Some(&at) => {
                        merged[at].engines.insert(answer.name.clone());
                        merged[at].positions.push(index + 1);
                    }
                    None => {
                        result.positions = vec![index + 1];
                        keys.insert(key, merged.len());
                        merged.push(result);
                    }
                }
            }
        }
        for result in &mut merged {
            let mut factor: f64 = result.engines.iter().map(|e| weight(e)).product();
            factor *= result.positions.len() as f64;
            result.score = result.positions.iter().map(|p| factor / *p as f64).sum();
        }
        merged.sort_by(|a, b| b.score.total_cmp(&a.score));

        // pass 2: group the results by category, template and image
        let mut grouped: Vec<SearchResult> = Vec::new();
        let mut groups: HashMap<String, (usize, usize)> = HashMap::new();
        for result in merged {
            let template = serde_json::to_value(&result.kind).unwrap()["template"].to_string();
            let image = if result.img_src.is_some() || result.thumbnail.is_some() {
                "img_src"
            } else {
                ""
            };
            let category = format!("general:{template}:{image}");
            match groups.get(&category).copied() {
                Some((index, count)) if count > 0 && grouped.len() - index < 20 => {
                    grouped.insert(index, result);
                    for group in groups.values_mut() {
                        if group.0 >= index {
                            group.0 += 1;
                        }
                    }
                    groups.get_mut(&category).unwrap().1 -= 1;
                }
                _ => {
                    grouped.push(result);
                    groups.insert(category, (grouped.len(), 8));
                }
            }
        }
        grouped
    }
}

fn new_rank(
    query: &Recorded,
    weights: &HashMap<String, f64>,
    tuning: &Tuning,
) -> Vec<SearchResult> {
    let mut merged: Vec<SearchResult> = Vec::new();
    let mut keys: HashMap<String, usize> = HashMap::new();
    for answer in &query.engines {
        ranking::merge_results(&mut merged, &mut keys, &answer.name, results_of(answer));
    }
    let infoboxes = infoboxes_of(query);
    let weight = |name: &str| weights.get(name).copied().unwrap_or(1.0);
    let context = Context {
        query: &query.q,
        weight: &weight,
        clicks: &|_| 0.0,
        infoboxes: &infoboxes,
        answers: &[],
    };
    ranking::rank(&mut merged, &context, tuning);
    merged
}

/// The measures of one ranking over the corpus.
#[derive(Debug, Default, Clone)]
struct Metrics {
    ndcg10: f64,
    mrr: f64,
    top3: f64,
    /// Queries with the same page twice in the first ten.
    dup_queries: usize,
    /// The mean (and the largest) number of results of one host in the first ten.
    host_mean: f64,
    host_max: usize,
    /// The mean number of noise results (grade 0) in the first five.
    noise5: f64,
    /// Non-entity queries with Wikipedia/Wikidata first.
    wiki1: f64,
}

fn measure(
    queries: &[Recorded],
    grades: &HashMap<String, HashMap<String, u8>>,
    rank: &dyn Fn(&Recorded) -> Vec<SearchResult>,
) -> Metrics {
    let mut m = Metrics::default();
    let (mut wanted_queries, mut non_entity) = (0usize, 0usize);
    for query in queries {
        let judged = grades.get(&query.q);
        let grade = |url: &str| -> u8 {
            judged
                .and_then(|g| g.get(&page_key(url)).copied())
                .unwrap_or(1)
        };
        let ranked = rank(query);
        let top: Vec<&SearchResult> = ranked.iter().take(10).collect();

        // nDCG@10: a page seen before gains nothing
        let mut seen = HashSet::new();
        let mut dcg = 0.0;
        for (i, result) in top.iter().enumerate() {
            if seen.insert(page_key(&result.url)) {
                dcg += gain(grade(&result.url)) / (i as f64 + 2.0).log2();
            }
        }
        if seen.len() < top.len() {
            m.dup_queries += 1;
        }
        // the ideal: every page of the pool (all engines), best first
        let mut pool: HashMap<String, u8> = HashMap::new();
        for answer in &query.engines {
            for item in &answer.results {
                pool.insert(page_key(&item.url), grade(&item.url));
            }
        }
        let mut ideal: Vec<u8> = pool.into_values().collect();
        ideal.sort_unstable_by(|a, b| b.cmp(a));
        let idcg: f64 = ideal
            .iter()
            .take(10)
            .enumerate()
            .map(|(i, g)| gain(*g) / (i as f64 + 2.0).log2())
            .sum();
        m.ndcg10 += if idcg > 0.0 { dcg / idcg } else { 1.0 };

        if judged.is_some_and(|g| g.values().any(|grade| *grade == 3)) {
            wanted_queries += 1;
            if let Some(at) = ranked.iter().position(|r| grade(&r.url) == 3) {
                m.mrr += 1.0 / (at as f64 + 1.0);
                if at < 3 {
                    m.top3 += 1.0;
                }
            }
        }
        let mut hosts: HashMap<String, usize> = HashMap::new();
        for result in &top {
            *hosts.entry(host(&result.url)).or_insert(0) += 1;
        }
        let crowd = hosts.values().copied().max().unwrap_or(0);
        m.host_mean += crowd as f64;
        m.host_max = m.host_max.max(crowd);
        m.noise5 += top.iter().take(5).filter(|r| grade(&r.url) == 0).count() as f64;
        if query.intent != "entity" {
            non_entity += 1;
            let first = top.first().map(|r| host(&r.url)).unwrap_or_default();
            if first.ends_with("wikipedia.org") || first == "wikidata.org" {
                m.wiki1 += 1.0;
            }
        }
    }
    let n = queries.len() as f64;
    m.ndcg10 /= n;
    m.host_mean /= n;
    m.noise5 /= n;
    m.mrr /= wanted_queries.max(1) as f64;
    m.top3 /= wanted_queries.max(1) as f64;
    m.wiki1 /= non_entity.max(1) as f64;
    m
}

fn gain(grade: u8) -> f64 {
    (2f64).powi(grade as i32) - 1.0
}

fn row(name: &str, m: &Metrics) -> String {
    format!(
        "| {name:<28} | {:.3} | {:.3} | {:>4.0}% | {:>3} | {:.2} / {} | {:.2} | {:>4.0}% |",
        m.ndcg10,
        m.mrr,
        m.top3 * 100.0,
        m.dup_queries,
        m.host_mean,
        m.host_max,
        m.noise5,
        m.wiki1 * 100.0
    )
}

/// `RANKING_SHOW=<words>` prints the first ten of each ranking for the
/// queries that contain the words (`RANKING_SHOW=*`: all), with the grades.
fn show(queries: &[Recorded], grades: &HashMap<String, HashMap<String, u8>>) {
    let Some(filter) = std::env::var("RANKING_SHOW").ok().filter(|f| !f.is_empty()) else {
        return;
    };
    let weights = deploy_weights();
    let tuning = Tuning::default();
    for query in queries
        .iter()
        .filter(|q| filter == "*" || q.q.contains(&filter))
    {
        let judged = grades.get(&query.q);
        let grade = |url: &str| {
            judged
                .and_then(|g| g.get(&page_key(url)).copied())
                .unwrap_or(1)
        };
        for (name, ranked) in [
            ("current", current::rank(query)),
            ("upstream", upstream::rank(query)),
            ("new", new_rank(query, &weights, &tuning)),
        ] {
            println!("== {} [{name}]", query.q);
            for (i, result) in ranked.iter().take(10).enumerate() {
                let engines: Vec<&str> = result.engines.iter().map(String::as_str).collect();
                println!(
                    "  {:>2} g{} {:>7.3} {:<70} {}",
                    i + 1,
                    grade(&result.url),
                    result.score,
                    result.url.chars().take(70).collect::<String>(),
                    engines.join(",")
                );
            }
        }
        let lists: Vec<Vec<String>> = query
            .engines
            .iter()
            .map(|e| e.suggestions.clone())
            .collect();
        println!(
            "== {} related: {:?}",
            query.q,
            ranking::suggestions(&lists, &query.q)
        );
    }
}

/// The rankings to compare: the two baselines, the new one, and the new one
/// with one rule turned off (or another setting) at a time.
fn variants() -> Vec<(&'static str, Tuning, Weights)> {
    let base = Tuning::default();
    let with = |change: &dyn Fn(&mut Tuning)| {
        let mut tuning = base.clone();
        change(&mut tuning);
        tuning
    };
    use Weights::{Deploy, Flat, UpstreamDefaults};
    vec![
        ("new", base.clone(), Deploy),
        ("new, upstream defaults", base.clone(), UpstreamDefaults),
        ("new, all weights 1", base.clone(), Flat),
        ("rrf k=1", with(&|t| t.rrf_k = 1.0), Deploy),
        ("rrf k=2", with(&|t| t.rrf_k = 2.0), Deploy),
        ("rrf k=5", with(&|t| t.rrf_k = 5.0), Deploy),
        ("rrf k=10", with(&|t| t.rrf_k = 10.0), Deploy),
        ("rrf k=60", with(&|t| t.rrf_k = 60.0), Deploy),
        (
            "navigational boost 2",
            with(&|t| t.navigational = 2.0),
            Deploy,
        ),
        (
            "navigational boost 5",
            with(&|t| t.navigational = 5.0),
            Deploy,
        ),
        (
            "no navigational boost",
            with(&|t| t.navigational = 1.0),
            Deploy,
        ),
        (
            "wikipedia may be first",
            with(&|t| t.reference_not_first = false),
            Deploy,
        ),
        ("host cap 2", with(&|t| t.host_cap = 2), Deploy),
        ("host cap 4", with(&|t| t.host_cap = 4), Deploy),
        ("no host cap", with(&|t| t.host_cap = 0), Deploy),
    ]
}

/// The engine weights a variant uses.
#[derive(Clone, Copy, PartialEq)]
enum Weights {
    /// `deploy/settings.yml`
    Deploy,
    /// upstream defaults
    UpstreamDefaults,
    /// every engine 1
    Flat,
}

#[test]
fn the_new_ranking_beats_the_current_one_and_upstream() {
    let queries = corpus();
    let grades = judgments();
    assert!(queries.len() >= 40, "{} queries", queries.len());
    for query in &queries {
        let judged = grades.get(&query.q);
        let judged = judged.unwrap_or_else(|| panic!("no judgments for {:?}", query.q));
        // a judged URL that no engine returned is a typo
        let pool: HashSet<String> = query
            .engines
            .iter()
            .flat_map(|answer| answer.results.iter().map(|item| page_key(&item.url)))
            .collect();
        for url in judged.keys() {
            assert!(
                pool.contains(url),
                "{}: {url} is not in the corpus",
                query.q
            );
        }
    }
    let weights = deploy_weights();
    let old = old_weights();

    show(&queries, &grades);
    let current = measure(&queries, &grades, &current::rank);
    let upstream = measure(&queries, &grades, &upstream::rank);
    println!("| ranking                      | nDCG@10 | MRR(3) | top-3 | dup | host crowd mean/max | noise@5 | wiki #1 |");
    println!("{}", row("current miyami", &current));
    println!("{}", row("upstream calculate_score", &upstream));
    let mut new = Metrics::default();
    let flat = HashMap::new();
    for (name, tuning, which) in variants() {
        let weights = match which {
            Weights::Deploy => &weights,
            Weights::UpstreamDefaults => &old,
            Weights::Flat => &flat,
        };
        let metrics = measure(&queries, &grades, &|q| new_rank(q, weights, &tuning));
        println!("{}", row(name, &metrics));
        if name == "new" {
            new = metrics;
        }
    }

    // the gains are locked in
    assert!(
        new.ndcg10 >= current.ndcg10 && new.ndcg10 >= upstream.ndcg10,
        "{new:?}"
    );
    assert!(
        new.top3 >= current.top3 && new.top3 >= upstream.top3,
        "{new:?}"
    );
    assert!(new.mrr >= current.mrr && new.mrr >= upstream.mrr, "{new:?}");
    assert_eq!(new.dup_queries, 0, "the same page twice in the first ten");
    assert!(new.host_max <= 3, "{new:?}");
    assert!(
        new.wiki1 <= 0.05,
        "Wikipedia first on non-entity queries: {new:?}"
    );
    assert!(new.noise5 <= current.noise5.min(upstream.noise5), "{new:?}");
}

#[test]
fn related_searches_are_clean_on_the_corpus() {
    for query in corpus() {
        let lists: Vec<Vec<String>> = query
            .engines
            .iter()
            .map(|e| e.suggestions.clone())
            .collect();
        let related = ranking::suggestions(&lists, &query.q);
        assert!(
            related.len() <= ranking::MAX_SUGGESTIONS,
            "{}: {related:?}",
            query.q
        );
        let mut seen = HashSet::new();
        for text in &related {
            let lower = text.to_lowercase();
            assert_ne!(lower, query.q.to_lowercase(), "the query itself");
            assert!(!lower.ends_with(" category"), "{text}");
            assert!(seen.insert(lower), "{}: twice {text}", query.q);
        }
    }
}
