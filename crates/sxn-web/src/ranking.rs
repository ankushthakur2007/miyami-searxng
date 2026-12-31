//! The order of the results: merge the answers of the engines, rank them,
//! and clean up the related searches.
//!
//! Every rule here was measured on a recorded corpus of real searches
//! (`tests/ranking.rs`, data in `tests/ranking/`): nDCG@10, the rank of the
//! wanted result, duplicates, host crowding, Wikipedia in the first slot.

use std::collections::{HashMap, HashSet};

use sxn_core::model::{Answer, Infobox, ResultKind, SearchResult};
use sxn_core::util::dedup_key;

/// What the ranking knows about the search.
pub struct Context<'a> {
    /// The words of the query (without bangs and operators).
    pub query: &'a str,
    /// How much an engine's results are worth (`weight` times `trust` of the
    /// settings).
    pub weight: &'a dyn Fn(&str) -> f64,
    /// The click-through prior of a URL (0: never clicked).
    pub clicks: &'a dyn Fn(&str) -> f64,
    /// The infoboxes of the search.
    pub infoboxes: &'a [Infobox],
    /// The answers of the search (a Wikipedia abstract links its article).
    pub answers: &'a [Answer],
}

/// The knobs of the ranking: `Tuning::default()` is the measured choice, the
/// evaluator turns them off one by one.
#[derive(Debug, Clone)]
pub struct Tuning {
    /// Reciprocal-rank fusion: an engine's result at position `p` is worth
    /// `weight * (k + 1) / (k + p)` (its weight for its first result).
    pub rrf_k: f64,
    /// Multiplier of the results of the site the query names ("tokio",
    /// "reddit rust", "python docs") or the infobox gives as the official
    /// website.
    pub navigational: f64,
    /// A Wikipedia/Wikidata page is not first unless the query is its subject
    /// and no infobox shows it already.
    pub reference_not_first: bool,
    /// At most this many results of one host in the first ten (0: no cap).
    pub host_cap: usize,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            rrf_k: 3.0,
            navigational: 3.0,
            reference_not_first: true,
            host_cap: 3,
        }
    }
}

/// The first page of the results: the host cap applies to it.
const FIRST_PAGE: usize = 10;
/// How much a fresh result is worth more than an old one.
const FRESHNESS_BONUS: f64 = 0.3;
/// The number of days after which the freshness bonus is half of the maximum.
const FRESHNESS_HALFLIFE: f64 = 45.0;
/// The words that make a query a question, not the name of a site.
const QUESTION_WORDS: &[&str] = &[
    "how",
    "what",
    "why",
    "when",
    "where",
    "who",
    "which",
    "vs",
    "versus",
    "difference",
    "best",
    "is",
    "are",
    "does",
    "can",
];
/// The words that do not change what a related search asks for.
const STOPWORDS: &[&str] = &[
    "a", "an", "the", "of", "in", "on", "for", "to", "and", "or", "with", "by", "at", "from", "de",
    "la", "le", "el", "der", "die", "das",
];
/// The related searches shown at most.
pub const MAX_SUGGESTIONS: usize = 8;
/// The score left to a result of one engine that shares no word with the
/// query (an engine answering another search): after the first page.
const OFF_TOPIC: f64 = 0.1;

/// Merge the results of one engine into the global list.
///
/// `keys` holds the key of every result in `merged` (key -> position), so the
/// lookup does not walk the whole list again for every result.
pub fn merge_results(
    merged: &mut Vec<SearchResult>,
    keys: &mut HashMap<String, usize>,
    engine: &str,
    results: Vec<SearchResult>,
) {
    for (index, mut result) in results.into_iter().enumerate() {
        let position = index + 1;
        result.engines.insert(engine.to_string());
        result.positions.push(position);
        result.ranks.push((engine.to_string(), position));
        if result.engine.is_empty() {
            result.engine = engine.to_string();
        }
        result.title = clean_text(&result.title);
        result.content = clean_text(&result.content);
        let key = dedup_key(&result.url);
        match keys.get(&key).copied() {
            Some(position) => merge_into(&mut merged[position], result),
            None => {
                keys.insert(key, merged.len());
                merged.push(result);
            }
        }
    }
}

/// Merge a duplicate into the result that came first.
pub fn merge_into(existing: &mut SearchResult, result: SearchResult) {
    for name in result.engines.iter() {
        existing.engines.insert(name.clone());
    }
    existing.positions.extend(result.positions.iter().copied());
    existing.ranks.extend(result.ranks);
    // upstream `merge_two_main_results`: the longer text wins (unless it is
    // a page's template markup), the missing fields are filled in, https
    // wins over http
    let clean = |text: &str| !is_markup(text);
    if (result.content.len() > existing.content.len() && clean(&result.content))
        || (!clean(&existing.content) && clean(&result.content) && !result.content.is_empty())
    {
        existing.content = result.content;
    }
    if result.title.len() > existing.title.len() {
        existing.title = result.title;
    }
    existing.published_date = existing.published_date.take().or(result.published_date);
    existing.img_src = existing.img_src.take().or(result.img_src);
    existing.thumbnail = existing.thumbnail.take().or(result.thumbnail);
    existing.iframe_src = existing.iframe_src.take().or(result.iframe_src);
    existing.metadata = existing.metadata.take().or(result.metadata);
    // a typed duplicate is not lost to a plain one (upstream keeps
    // both as two results)
    if existing.kind == ResultKind::Default {
        existing.kind = result.kind;
    }
    if existing.url.starts_with("http://") && result.url.starts_with("https://") {
        existing.url = result.url;
    }
}

/// A snippet that is not the page's text: wiki template fields ("|
/// education = Graz | module = |") or an encyclopedia's citation notice.
fn is_markup(text: &str) -> bool {
    (text.matches(" = ").count() >= 2 && text.matches(" | ").count() >= 2)
        || text.contains("every effort has been made to follow citation style rules")
}

/// The spaces that stripped highlight tags leave ("Rust ( programming
/// language )", "Paris , France") and a doubled site name ("The Rust
/// Programming Language - The Rust Programming Language").
pub fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.split_whitespace().peekable();
    while let Some(word) = chars.next() {
        out.push_str(word);
        let next = chars.peek();
        let glued = word.ends_with('(')
            || next.is_some_and(|next| next.starts_with([',', '.', ')', ':', ';', '!', '?']));
        if next.is_some() && !glued {
            out.push(' ');
        }
    }
    for separator in [" - ", " | ", " — "] {
        if let Some((head, tail)) = out.split_once(separator) {
            if head == tail {
                return head.to_string();
            }
        }
    }
    out
}

/// Score and sort the merged results (the best first).
pub fn rank(results: &mut Vec<SearchResult>, context: &Context<'_>, tuning: &Tuning) {
    let query = Query::new(context.query);
    let official = official_hosts(context.infoboxes);
    // the query names an entity ("marie curie"): its official website is the
    // site, not a host that spells the name (mariecurie.org.uk)
    let entity = context.infoboxes.iter().any(|infobox| {
        let label = infobox
            .content
            .get("label")
            .and_then(|label| label.as_str());
        label.is_some_and(|label| words(label) == query.words)
    });
    // the site the query names, or the paper it names by its title
    // ("attention is all you need")
    let target = |result: &SearchResult| {
        let host = host_of(&result.url).unwrap_or_default();
        official.contains(&host)
            || (query.navigational && !entity && query.names_page(&host, result))
            || (matches!(result.kind, ResultKind::Paper(_)) && words(&result.title) == query.words)
    };
    for result in results.iter_mut() {
        result.score = score(result, context, &target, tuning);
        if !query.overlaps(result) && result.engines.len() <= 1 {
            result.score *= OFF_TOPIC;
        }
        // no engine had the page's text: no snippet rather than its markup
        if is_markup(&result.content) {
            result.content.clear();
        }
    }
    // a priority of the hostnames plugin moves a result to the top or the
    // bottom, the score orders the rest
    results.sort_by(|a, b| bucket(a).cmp(&bucket(b)).then(b.score.total_cmp(&a.score)));
    if tuning.reference_not_first {
        reference_not_first(results, context, &query, &target);
    }
    if tuning.host_cap > 0 {
        cap_hosts(results, tuning.host_cap);
    }
}

/// The priority of the hostnames plugin: high first, low last.
fn bucket(result: &SearchResult) -> u8 {
    match result.priority.as_deref() {
        Some("high") => 0,
        Some("low") => 2,
        _ => 1,
    }
}

/// The score of a result.
fn score(
    result: &SearchResult,
    context: &Context<'_>,
    target: &dyn Fn(&SearchResult) -> bool,
    tuning: &Tuning,
) -> f64 {
    // each engine votes once, with its best position
    let mut votes: HashMap<&str, f64> = HashMap::new();
    for (engine, position) in &result.ranks {
        let vote =
            (context.weight)(engine) * (tuning.rrf_k + 1.0) / (tuning.rrf_k + *position as f64);
        let best = votes.entry(engine).or_insert(0.0);
        *best = best.max(vote);
    }
    let mut score: f64 = votes.values().sum();
    if target(result) {
        score *= tuning.navigational;
    }
    if let Some(age_days) = result.published_date.as_deref().and_then(age_in_days) {
        score *= 1.0 + FRESHNESS_BONUS * (-age_days / FRESHNESS_HALFLIFE).exp();
    }
    // the click-through prior: a result that people click is worth more
    score * (1.0 + (context.clicks)(&result.url))
}

/// A Wikipedia (or Wikidata) page in the first slot moves behind a relevant
/// non-reference page in the same first-page priority bucket,
/// unless the query is its subject and no infobox or answer shows it
/// already.  The site the query names stays first ("wikipedia" ->
/// www.wikipedia.org), and another reference page does not take its place.
fn reference_not_first(
    results: &mut [SearchResult],
    context: &Context<'_>,
    query: &Query,
    target: &dyn Fn(&SearchResult) -> bool,
) {
    let Some(first) = results.first() else {
        return;
    };
    let host = host_of(&first.url).unwrap_or_default();
    if !is_reference_host(&host) || target(first) {
        return;
    }
    let subject = query.is_subject(&first.title);
    let key = dedup_key(&first.url);
    let article = words(subject_of(&first.title));
    // the infobox shows the article: it links it, or it is its entity
    let shown = context.infoboxes.iter().any(|infobox| {
        let label = infobox
            .content
            .get("label")
            .and_then(|label| label.as_str());
        dedup_key(&infobox.id) == key
            || infobox.urls.iter().any(|link| dedup_key(&link.url) == key)
            || label.is_some_and(|label| words(label) == article)
    }) || context.answers.iter().any(|answer| {
        answer
            .url
            .as_deref()
            .is_some_and(|url| dedup_key(url) == key)
    });
    if !subject || shown {
        let next = results
            .iter()
            .take(FIRST_PAGE)
            .take_while(|result| bucket(result) == bucket(first))
            .skip(1)
            .position(|result| {
                !is_reference_host(&host_of(&result.url).unwrap_or_default())
                    && query.overlaps(result)
            });
        if let Some(index) = next {
            results[..=index + 1].rotate_right(1);
        }
    }
}

/// The hosts of the official websites of the infoboxes (Wikidata's
/// "official website").
fn official_hosts(infoboxes: &[Infobox]) -> Vec<String> {
    let properties = infoboxes
        .iter()
        .filter_map(|infobox| infobox.content.get("properties")?.as_array())
        .flatten();
    properties
        .filter(|property| {
            property.get("name").and_then(|n| n.as_str()) == Some("official website")
        })
        .filter_map(|property| host_of(property.get("value")?.as_str()?))
        .collect()
}

/// The subject of an article title: "Rust" for "Rust (programming language)
/// - Wikipedia", "Tesla" for "Tesla, Inc.".
fn subject_of(title: &str) -> &str {
    let head = title.split(" - ").next().unwrap_or(title);
    head.split(['(', ',']).next().unwrap_or(head)
}

fn is_reference_host(host: &str) -> bool {
    host == "wikipedia.org"
        || host.ends_with(".wikipedia.org")
        || host == "wikidata.org"
        || host.ends_with(".wikidata.org")
}

/// At most `cap` results of one host in the first page: the others move to
/// just after it (in their order).
fn cap_hosts(results: &mut Vec<SearchResult>, cap: usize) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut top = Vec::with_capacity(FIRST_PAGE);
    let mut moved = Vec::new();
    let mut rest = Vec::new();
    for result in results.drain(..) {
        if top.len() >= FIRST_PAGE {
            rest.push(result);
            continue;
        }
        let count = counts
            .entry(host_of(&result.url).unwrap_or_default())
            .or_insert(0);
        *count += 1;
        if *count > cap {
            moved.push(result);
        } else {
            top.push(result);
        }
    }
    results.extend(top);
    results.extend(moved);
    results.extend(rest);
}

/// The host of a URL as the merge sees it (no `www.`, no mobile host).
fn host_of(url: &str) -> Option<String> {
    let key = dedup_key(url);
    let host = key.split(['/', '?']).next()?;
    (!host.is_empty()).then(|| host.to_string())
}

/// The age of a result in days (the date is "YYYY-MM-DD" or "YYYY-MM-DDTHH:MM:SS").
fn age_in_days(date: &str) -> Option<f64> {
    let day = date.split(['T', ' ']).next()?;
    let parsed = jiff::civil::Date::strptime("%Y-%m-%d", day).ok()?;
    let today = jiff::tz::TimeZone::UTC
        .to_datetime(jiff::Timestamp::now())
        .date();
    Some((today.duration_since(parsed).as_secs() / 86_400) as f64)
}

/// The lowercase words of a text.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// What the ranking reads from the query.
struct Query {
    words: Vec<String>,
    /// The words without spaces ("kagi search" -> "kagisearch").
    joined: String,
    /// A short query without a question word may name a site.
    navigational: bool,
}

impl Query {
    fn new(query: &str) -> Self {
        let words = words(query);
        let navigational = !words.is_empty()
            && words.len() <= 3
            && !words
                .iter()
                .any(|word| QUESTION_WORDS.contains(&word.as_str()));
        Self {
            joined: words.concat(),
            words,
            navigational,
        }
    }

    /// Does the query name the host ("tokio" -> tokio.rs, "python docs" ->
    /// docs.python.org)?  The top-level domain does not count.
    fn names(&self, host: &str) -> bool {
        let mut labels: Vec<&str> = host.split('.').collect();
        labels.pop();
        // a second-level public suffix (co.uk, com.au)
        if labels.len() > 1
            && labels.last().is_some_and(|label| {
                ["co", "com", "org", "net", "ac", "gov", "edu"].contains(label)
            })
        {
            labels.pop();
        }
        // the registered name, not a subdomain: "rust" does not name
        // rust.facepunch.com (a game), "python docs" names docs.python.org
        labels.last().is_some_and(|label| {
            let label = label.replace('-', "");
            label.len() > 1 && (label == self.joined || self.words.contains(&label))
        })
    }

    /// Is the result a page of the site the query names: a label of its
    /// host is the query or one of its words, and the other words are in
    /// the host, the path or the title ("python docs" -> docs.python.org,
    /// "reddit rust" -> reddit.com/r/rust; not docker.com's home page for
    /// "docker compose healthcheck").
    fn names_page(&self, host: &str, result: &SearchResult) -> bool {
        if !self.names(host) {
            return false;
        }
        let labels: Vec<String> = host
            .split('.')
            .map(|label| label.replace('-', ""))
            .collect();
        if labels.contains(&self.joined) {
            return true;
        }
        let page = words(&format!("{} {}", result.url, result.title));
        self.words.iter().all(|word| {
            labels.contains(word) || page.iter().any(|other| other.starts_with(word.as_str()))
        })
    }

    /// Does the result share a word with the query (in its title, address or
    /// text)?  A query without words matches everything.
    fn overlaps(&self, result: &SearchResult) -> bool {
        let words: Vec<&String> = self
            .words
            .iter()
            .filter(|w| w.chars().count() > 1)
            .collect();
        if words.is_empty() {
            return true;
        }
        let text = format!("{} {} {}", result.title, result.url, result.content).to_lowercase();
        words.iter().any(|word| text.contains(word.as_str()))
    }

    /// Is the article (a Wikipedia title) about the query: "Albert Einstein"
    /// for "albert einstein", "Tesla, Inc." for "tesla"; not "Rust
    /// (programming language)" for "rust programming language".
    fn is_subject(&self, title: &str) -> bool {
        !self.words.is_empty() && words(subject_of(title)) == self.words
    }
}

/// The related searches: the engines' suggestions merged, cleaned and in
/// the order of how many engines suggest them.
///
/// Each entry of `lists` is one engine's list.  The query itself, its
/// spellings with other stop words, near-duplicates (case, spaces, plurals),
/// the encyclopedia's categories ("... Category") and numbered titles
/// ("274301 Wikipedia", a minor planet) are dropped; a disambiguator becomes
/// words of the search ("Rust (video game)" -> "Rust video game").
pub fn suggestions(lists: &[Vec<String>], query: &str) -> Vec<String> {
    let query_key = suggestion_key(query);
    let mut found: Vec<(String, String, usize)> = Vec::new();
    for list in lists {
        let mut voted: HashSet<String> = HashSet::new();
        for suggestion in list {
            let text = suggestion
                .replace(['(', ')'], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let lower = text.to_lowercase();
            let numbered = text
                .split(' ')
                .next()
                .is_some_and(|word| word.len() >= 5 && word.chars().all(|c| c.is_ascii_digit()));
            if text.is_empty()
                || numbered
                || lower.ends_with(" category")
                || lower.ends_with(" meaning")
            {
                continue;
            }
            let key = suggestion_key(&text);
            if key.is_empty() || key == query_key || !voted.insert(key.clone()) {
                continue;
            }
            match found.iter_mut().find(|(other, _, _)| *other == key) {
                Some((_, _, votes)) => *votes += 1,
                None => found.push((key, text, 1)),
            }
        }
    }
    // a refinement of the query ("rust belt") before a loose topic ("devops"
    // for "github"); stable: the first engine's order among equals
    let query_words: HashSet<&str> = query_key.split(' ').collect();
    let refines = |key: &str| key.split(' ').any(|word| query_words.contains(word));
    found.sort_by_key(|(key, _, votes)| (!refines(key), std::cmp::Reverse(*votes)));
    found
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .map(|(_, text, _)| text)
        .collect()
}

/// The corrections of the engines that differ from the query.
pub fn corrections(lists: &[Vec<String>], query: &str) -> Vec<String> {
    // only case and spaces: "extra" corrects "extras"
    let query_key = words(query).join(" ");
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for correction in lists.iter().flatten() {
        let text = correction.trim();
        let key = words(text).join(" ");
        if !key.is_empty() && key != query_key && seen.insert(key) {
            out.push(text.to_string());
        }
    }
    out
}

/// What a related search asks for: its words without stop words and plural
/// `s`, sorted.
fn suggestion_key(text: &str) -> String {
    let mut key: Vec<String> = words(text)
        .into_iter()
        .filter(|word| !STOPWORDS.contains(&word.as_str()))
        .map(|word| match word.strip_suffix('s') {
            Some(stem) if stem.len() > 2 => stem.to_string(),
            _ => word,
        })
        .collect();
    key.sort();
    key.dedup();
    key.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(url: &str, title: &str, content: &str) -> SearchResult {
        SearchResult::new(url, title, content)
    }

    #[test]
    fn equal_urls_are_merged() {
        let mut merged = Vec::new();
        let mut keys = HashMap::new();
        merge_results(
            &mut merged,
            &mut keys,
            "a",
            vec![
                result(
                    "http://www.example.com/page/?utm_source=x&b=2&a=1",
                    "t",
                    "short",
                ),
                result("https://other.org/", "other", ""),
            ],
        );
        let mut from_b = result("https://example.com/page?a=1&b=2", "a longer title", "");
        from_b.thumbnail = Some("https://example.com/t.png".into());
        merge_results(
            &mut merged,
            &mut keys,
            "b",
            vec![result("https://elsewhere.net/", "x", ""), from_b],
        );

        // www, the scheme, a trailing slash, utm_* and the order of the
        // parameters do not make a different result
        assert_eq!(merged.len(), 3);
        let page = &merged[0];
        let engines: Vec<&str> = page.engines.iter().map(String::as_str).collect();
        assert_eq!(engines, ["a", "b"]);
        // the position in each engine's list
        assert_eq!(page.positions, [1, 2]);
        assert_eq!(page.ranks, [("a".to_string(), 1), ("b".to_string(), 2)]);
        assert_eq!(page.engine, "a");
        // upstream merge: the longer text wins, missing fields are filled in,
        // https wins
        assert_eq!(page.title, "a longer title");
        assert_eq!(page.content, "short");
        assert_eq!(page.thumbnail.as_deref(), Some("https://example.com/t.png"));
        assert_eq!(page.url, "https://example.com/page?a=1&b=2");
        assert_eq!(merged[1].positions, [2]);
        assert_eq!(merged[2].positions, [1]);
    }

    #[test]
    fn a_typed_duplicate_keeps_its_template() {
        use sxn_core::model::Paper;
        let mut merged = Vec::new();
        let mut keys = HashMap::new();
        let mut paper = result("https://example.com/p", "p", "");
        paper.kind = ResultKind::Paper(Paper::default());
        let plain = || vec![result("https://example.com/p", "p", "")];
        merge_results(&mut merged, &mut keys, "a", plain());
        merge_results(&mut merged, &mut keys, "b", vec![paper.clone()]);
        merge_results(&mut merged, &mut keys, "c", plain());
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].kind, paper.kind);
    }

    #[test]
    fn a_different_path_is_a_different_result() {
        let mut merged = Vec::new();
        let mut keys = HashMap::new();
        let results = vec![
            result("https://example.com/a", "a", ""),
            result("https://example.com/b", "b", ""),
            result("https://example.com/a?page=2", "a2", ""),
        ];
        merge_results(&mut merged, &mut keys, "a", results);
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn titles_lose_the_holes_of_the_highlight_tags() {
        assert_eq!(
            clean_text("Rust ( programming language ) - Wikipedia"),
            "Rust (programming language) - Wikipedia"
        );
        assert_eq!(clean_text("Paris , France: All"), "Paris, France: All");
        assert_eq!(
            clean_text("The Rust Programming Language - The Rust Programming Language"),
            "The Rust Programming Language"
        );
        assert_eq!(clean_text("  a   b "), "a b");
    }

    /// A result of a test: url, title and (engine, position) ranks.
    type Ranked<'a> = (&'a str, &'a str, &'a [(&'a str, usize)]);

    fn ranked(urls: &[Ranked], query: &str) -> Vec<String> {
        ranked_with(urls, query, &[])
    }

    fn ranked_with(urls: &[Ranked], query: &str, infoboxes: &[Infobox]) -> Vec<String> {
        let mut results: Vec<SearchResult> = urls
            .iter()
            .map(|(url, title, ranks)| {
                let mut result = result(url, title, "");
                result.ranks = ranks.iter().map(|(e, p)| (e.to_string(), *p)).collect();
                result
            })
            .collect();
        let context = Context {
            query,
            weight: &|_| 1.0,
            clicks: &|_| 0.0,
            infoboxes,
            answers: &[],
        };
        rank(&mut results, &context, &Tuning::default());
        results.into_iter().map(|result| result.url).collect()
    }

    #[test]
    fn the_site_the_query_names_comes_first() {
        let order = ranked(
            &[
                (
                    "https://en.wikipedia.org/wiki/Tokio",
                    "Tokio",
                    &[("bing", 1)],
                ),
                ("https://tokio.rs/", "Tokio", &[("bing", 3)]),
            ],
            "tokio",
        );
        assert_eq!(order[0], "https://tokio.rs/");
        let query = Query::new("python docs");
        assert!(query.names("docs.python.org"));
        assert!(Query::new("kagi search").names("kagi.com"));
        assert!(Query::new("reddit rust").names("reddit.com"));
        // the top-level domain and questions do not count
        assert!(!Query::new("rust vs go").navigational);
        assert!(!Query::new("org").names("example.org"));
        assert!(Query::new("bbc").names("bbc.co.uk"));
        // a subdomain does not count
        assert!(!Query::new("rust").names("rust.facepunch.com"));
        assert!(Query::new("rust facepunch").names("rust.facepunch.com"));
    }

    #[test]
    fn wikipedia_is_not_first_when_the_infobox_shows_it() {
        let urls: &[Ranked] = &[
            (
                "https://en.wikipedia.org/wiki/Albert_Einstein",
                "Albert Einstein - Wikipedia",
                &[("bing", 1), ("wikipedia", 1), ("ddg definitions", 1)],
            ),
            (
                "https://www.nobelprize.org/einstein",
                "Albert Einstein – Facts",
                &[("bing", 2)],
            ),
        ];
        // the subject of the query, no infobox: first
        assert_eq!(ranked(urls, "albert einstein")[0], urls[0].0);
        // the infobox shows the article: second
        let infobox = Infobox {
            id: "https://en.wikipedia.org/wiki/Albert_Einstein".into(),
            engine: "wikipedia".into(),
            content: serde_json::Value::Null,
            urls: Vec::new(),
        };
        let order = ranked_with(urls, "albert einstein", &[infobox]);
        assert_eq!(order[1], urls[0].0);
        // not the subject ("einstein quotes"): second
        assert_eq!(ranked(urls, "einstein quotes")[1], urls[0].0);
    }

    #[test]
    fn consecutive_reference_pages_yield_to_a_relevant_result() {
        let urls: &[Ranked] = &[
            (
                "https://en.wikipedia.org/wiki/Albert_Einstein",
                "Albert Einstein - Wikipedia",
                &[("bing", 1), ("wikipedia", 1), ("ddg definitions", 1)],
            ),
            (
                "https://www.wikidata.org/wiki/Q937",
                "Albert Einstein - Wikidata",
                &[("bing", 2), ("ddg", 1)],
            ),
            (
                "https://www.nobelprize.org/einstein",
                "Albert Einstein quotes",
                &[("bing", 3)],
            ),
        ];
        assert_eq!(
            ranked(urls, "einstein quotes"),
            [urls[2].0, urls[0].0, urls[1].0]
        );
        assert_eq!(ranked(urls, "albert einstein")[0], urls[0].0);
        assert!(is_reference_host("www.wikidata.org"));
        assert!(!is_reference_host("notwikipedia.org"));
    }

    #[test]
    fn a_topical_query_boosts_only_the_pages_it_names() {
        let urls: &[Ranked] = &[
            (
                "https://www.docker.com/",
                "Docker: Accelerated Container Application Development",
                &[("bing", 1)],
            ),
            (
                "https://github.com/peter-evans/docker-compose-healthcheck",
                "docker-compose-healthcheck",
                &[("bing", 2), ("ddg", 2)],
            ),
            (
                "https://docs.docker.com/reference/compose-file/services/#healthcheck",
                "Services | Docker Docs",
                &[("bing", 3), ("ddg", 1)],
            ),
        ];
        let order = ranked(urls, "docker compose healthcheck");
        // the home page of the product is no answer to a question about it
        assert_eq!(order[2], "https://www.docker.com/");
        // the site's page about the rest of the query is
        let reddit = Query::new("reddit rust");
        let page = result(
            "https://www.reddit.com/r/rust/",
            "The Rust Programming Language",
            "",
        );
        assert!(reddit.names_page("reddit.com", &page));
        let home = result(
            "https://www.reddit.com/",
            "Reddit - The heart of the internet",
            "",
        );
        assert!(!reddit.names_page("reddit.com", &home));
        let kagi = result("https://kagi.com/", "Kagi Search", "");
        assert!(Query::new("kagi search").names_page("kagi.com", &kagi));
    }

    #[test]
    fn the_site_the_query_names_stays_first_even_on_wikipedia() {
        let urls: &[Ranked] = &[
            (
                "https://www.wikipedia.org/",
                "Wikipedia",
                &[("bing", 1), ("ddg", 1), ("mwmbl", 1)],
            ),
            (
                "https://en.wikipedia.org/wiki/Main_Page",
                "Wikipedia, the free encyclopedia",
                &[("bing", 2)],
            ),
            ("https://example.org/", "about Wikipedia", &[("bing", 3)]),
        ];
        let shown = [infobox("Wikipedia", Some("https://www.wikipedia.org/"))];
        assert_eq!(
            ranked_with(urls, "wikipedia", &shown)[0],
            "https://www.wikipedia.org/"
        );
    }

    #[test]
    fn wikipedia_is_not_first_when_an_answer_shows_it() {
        let mut results: Vec<SearchResult> = [
            (
                "https://en.wikipedia.org/wiki/Gmail",
                "Gmail - Wikipedia",
                1,
            ),
            ("https://mail.google.com/", "Gmail", 2),
        ]
        .iter()
        .map(|(url, title, position)| {
            let mut one = result(url, title, "");
            one.ranks = vec![("bing".into(), *position), ("ddg".into(), *position)];
            one
        })
        .collect();
        let answer = Answer {
            answer: "Gmail is a mailbox provider by Google.".into(),
            url: Some("https://en.wikipedia.org/wiki/Gmail".into()),
            ..Default::default()
        };
        let context = Context {
            query: "gmail",
            weight: &|_| 1.0,
            clicks: &|_| 0.0,
            infoboxes: &[],
            answers: std::slice::from_ref(&answer),
        };
        rank(&mut results, &context, &Tuning::default());
        assert_eq!(results[0].url, "https://mail.google.com/");
    }

    #[test]
    fn a_lone_result_without_a_query_word_leaves_the_first_page() {
        let urls: &[Ranked] = &[
            (
                "https://github.com/x/chatgpt-exporter",
                "ChatGPT exporter",
                &[("bing", 1)],
            ),
            (
                "https://example.com/cold-brew",
                "How to make cold brew",
                &[("ddg", 4)],
            ),
        ];
        assert_eq!(
            ranked(urls, "cold brew coffee")[0],
            "https://example.com/cold-brew"
        );
    }

    #[test]
    fn the_paper_the_query_names_comes_first() {
        use sxn_core::model::Paper;
        let mut results: Vec<SearchResult> = [
            (
                "https://a.example/1",
                "Attention Is All You Need: A Universal AR system",
                1,
            ),
            ("https://b.example/2", "Attention Is All You Need", 4),
        ]
        .iter()
        .map(|(url, title, position)| {
            let mut one = result(url, title, "");
            one.kind = ResultKind::Paper(Paper::default());
            one.ranks = vec![("arxiv".into(), *position)];
            one
        })
        .collect();
        let context = Context {
            query: "attention is all you need",
            weight: &|_| 1.0,
            clicks: &|_| 0.0,
            infoboxes: &[],
            answers: &[],
        };
        rank(&mut results, &context, &Tuning::default());
        assert_eq!(results[0].url, "https://b.example/2");
    }

    #[test]
    fn template_markup_does_not_win_the_snippet() {
        let mut merged = Vec::new();
        let mut keys = HashMap::new();
        let clean = "Nikola Tesla was a Serbian-American engineer.";
        let markup = "Nikola Tesla Museum | resting_place_coordinates = | education = Graz University | module = | institutions = |";
        assert!(is_markup("Paris While every effort has been made to follow citation style rules, there may be some discrepancies."));
        merge_results(
            &mut merged,
            &mut keys,
            "a",
            vec![result("https://x.example/", "t", clean)],
        );
        merge_results(
            &mut merged,
            &mut keys,
            "b",
            vec![result("https://x.example/", "t", markup)],
        );
        assert_eq!(merged[0].content, clean);
        // a clean text replaces markup that came first
        let mut merged = Vec::new();
        let mut keys = HashMap::new();
        merge_results(
            &mut merged,
            &mut keys,
            "b",
            vec![result("https://x.example/", "t", markup)],
        );
        merge_results(
            &mut merged,
            &mut keys,
            "a",
            vec![result("https://x.example/", "t", clean)],
        );
        assert_eq!(merged[0].content, clean);
    }

    #[test]
    fn a_host_has_few_results_on_the_first_page() {
        let mut urls: Vec<(String, String)> = (1..=5)
            .map(|i| (format!("https://big.example/{i}"), format!("big {i}")))
            .collect();
        urls.push(("https://small.example/".into(), "small".into()));
        let mut results: Vec<SearchResult> = urls
            .iter()
            .map(|(url, title)| result(url, title, ""))
            .collect();
        cap_hosts(&mut results, 2);
        let order: Vec<&str> = results.iter().map(|r| r.url.as_str()).collect();
        assert_eq!(
            order,
            [
                "https://big.example/1",
                "https://big.example/2",
                "https://small.example/",
                "https://big.example/3",
                "https://big.example/4",
                "https://big.example/5",
            ]
        );
    }

    fn infobox(label: &str, official: Option<&str>) -> Infobox {
        let properties: Vec<serde_json::Value> = official
            .map(|site| serde_json::json!({ "name": "official website", "value": site }))
            .into_iter()
            .collect();
        Infobox {
            id: "Q1".into(),
            engine: "wikidata".into(),
            content: serde_json::json!({ "label": label, "properties": properties }),
            urls: Vec::new(),
        }
    }

    #[test]
    fn an_entity_query_boosts_its_official_site_not_its_name() {
        let urls: &[Ranked] = &[
            (
                "https://www.britannica.com/curie",
                "Marie Curie",
                &[("bing", 1)],
            ),
            (
                "https://www.mariecurie.org.uk/",
                "Marie Curie charity",
                &[("bing", 2)],
            ),
        ];
        // a host that spells the query is the site it names
        assert_eq!(ranked(urls, "marie curie")[0], urls[1].0);
        // unless the query is an entity of the infobox
        let entity = [infobox("Marie Curie", None)];
        assert_eq!(ranked_with(urls, "marie curie", &entity)[0], urls[0].0);
        // the infobox's official website is the site
        let tesla: &[Ranked] = &[
            (
                "https://en.wikipedia.org/wiki/Tesla",
                "Tesla",
                &[("bing", 1), ("ddg", 1)],
            ),
            ("https://www.cnbc.com/tsla", "TSLA", &[("bing", 2)]),
            ("https://www.tesla.com/", "Tesla", &[("bing", 3)]),
        ];
        let official = [infobox("Tesla", Some("https://www.tesla.com/"))];
        assert_eq!(
            ranked_with(tesla, "tesla", &official)[0],
            "https://www.tesla.com/"
        );
    }

    #[test]
    fn a_priority_wins_over_the_score() {
        let mut results = vec![
            result("https://a.example/", "a", ""),
            result("https://b.example/", "b", ""),
        ];
        results[0].ranks = vec![("x".into(), 1)];
        results[1].ranks = vec![("x".into(), 9)];
        results[0].priority = Some("low".into());
        let context = Context {
            query: "q",
            weight: &|_| 1.0,
            clicks: &|_| 0.0,
            infoboxes: &[],
            answers: &[],
        };
        rank(&mut results, &context, &Tuning::default());
        assert_eq!(results[0].url, "https://b.example/");
    }

    #[test]
    fn a_fresh_result_gets_a_bonus() {
        let score_of = |date: Option<String>| {
            let mut one = result("https://a.example/", "a", "");
            one.ranks = vec![("x".into(), 1)];
            one.published_date = date;
            let context = Context {
                query: "",
                weight: &|_| 1.0,
                clicks: &|_| 0.0,
                infoboxes: &[],
                answers: &[],
            };
            score(&one, &context, &|_| false, &Tuning::default())
        };
        let today = jiff::tz::TimeZone::UTC
            .to_datetime(jiff::Timestamp::now())
            .date();
        let fresh = score_of(Some(today.strftime("%Y-%m-%d").to_string()));
        assert!((fresh - (1.0 + FRESHNESS_BONUS)).abs() < 1e-9, "{fresh}");
        // an old or an unreadable date gets (almost) nothing
        assert!(score_of(Some("2001-01-01".into())) < 1.0 + 1e-6);
        assert_eq!(score_of(Some("yesterday".into())), score_of(None));
    }

    #[test]
    fn refinements_come_before_loose_topics() {
        let lists = vec![
            vec![
                "Collaborative innovation network".to_string(),
                "GitLab".into(),
            ],
            vec![
                "github".to_string(),
                "github desktop".into(),
                "GitLab".into(),
            ],
        ];
        assert_eq!(
            suggestions(&lists, "github"),
            [
                "github desktop",
                "GitLab",
                "Collaborative innovation network"
            ]
        );
    }

    #[test]
    fn related_searches_are_merged_cleaned_and_capped() {
        let lists = vec![
            vec![
                "Rust".to_string(),
                "the rust".into(),
                "Rust (video game)".into(),
                "274301 Wikipedia".into(),
                "Rust  programming".into(),
                "Rust (programming language) Category".into(),
            ],
            vec![
                "rust programming".into(),
                "rust games".into(),
                "rust game".into(),
            ],
        ];
        let out = suggestions(&lists, "rust");
        // the query and its stop-word variant are dropped, the one two
        // engines suggest comes first, the plural is the same search
        assert_eq!(out, ["Rust programming", "Rust video game", "rust games"]);
        let many: Vec<String> = (0..20).map(|i| format!("rust {i}")).collect();
        assert_eq!(suggestions(&[many], "rust").len(), MAX_SUGGESTIONS);
        assert_eq!(
            corrections(&[vec!["Rust".into(), "rest".into()]], "rust"),
            ["rest"]
        );
        assert_eq!(corrections(&[vec!["extra".into()]], "extras"), ["extra"]);
    }
}
