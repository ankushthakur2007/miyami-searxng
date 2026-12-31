//! External bangs (`!!g rust`), a port of upstream `searx/external_bang.py`.
//!
//! The definitions are upstream's `searx/data/external_bangs.json`: a trie
//! whose keys are parts of the bang names; a leaf is `url \x01 rank`, the
//! query goes where the URL has `\x02`.  The trie is parsed on first use.

use std::collections::{HashMap, HashSet, VecDeque};

use once_cell::sync::Lazy;
use serde::Deserialize;

/// The key of the definition of a node that also has longer bangs below it.
pub const LEAF_KEY: &str = "\u{10}";

/// A node of the trie.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Node {
    /// A bang definition (`url \x01 rank`).
    Leaf(String),
    /// The rest of the bang names below this part.
    Branch(HashMap<String, Node>),
}

#[derive(Deserialize)]
struct Data {
    trie: Node,
}

/// The bangs miyami had that upstream does not know (upstream wins for the
/// names it defines).
const MIYAMI_BANGS: &[(&str, &str)] = &[
    ("ghs", "https://github.com/search?q=\u{2}\u{1}0"),
    ("presearch", "https://presearch.com/search?q=\u{2}\u{1}0"),
];

/// The trie of all external bangs (upstream's and miyami's).
pub static EXTERNAL_BANGS: Lazy<Node> = Lazy::new(|| {
    let data: Data = serde_json::from_str(include_str!("../data/external_bangs.json"))
        .expect("data/external_bangs.json is valid");
    let mut trie = data.trie;
    for (bang, definition) in MIYAMI_BANGS {
        insert(&mut trie, bang, definition);
    }
    trie
});

/// Add a bang that the trie does not define yet, along the path `get_node`
/// takes.
fn insert(node: &mut Node, bang: &str, definition: &str) {
    match node {
        Node::Branch(map) if bang.is_empty() => {
            map.entry(LEAF_KEY.to_string())
                .or_insert_with(|| Node::Leaf(definition.to_string()));
        }
        Node::Branch(map) => {
            let prefix = bang
                .char_indices()
                .map(|(index, c)| &bang[..index + c.len_utf8()])
                .find(|prefix| map.contains_key(*prefix));
            match prefix {
                Some(prefix) => insert(
                    map.get_mut(prefix).expect("the key exists"),
                    &bang[prefix.len()..],
                    definition,
                ),
                None => {
                    map.insert(bang.to_string(), Node::Leaf(definition.to_string()));
                }
            }
        }
        Node::Leaf(old) if !bang.is_empty() => {
            let old = std::mem::take(old);
            *node = Node::Branch(HashMap::from([
                (LEAF_KEY.to_string(), Node::Leaf(old)),
                (bang.to_string(), Node::Leaf(definition.to_string())),
            ]));
        }
        Node::Leaf(_) => {}
    }
}

/// Walk the trie along `bang`: the node reached, the part of the bang that
/// led to it and the rest that matched no key (upstream `get_node`).
pub fn get_node<'a>(trie: &'a Node, bang: &str) -> (&'a Node, String, String) {
    let mut node = trie;
    let mut before = String::new();
    let mut after = String::new();
    for letter in bang.chars() {
        after.push(letter);
        if let Node::Branch(map) = node {
            if let Some(next) = map.get(&after) {
                node = next;
                before.push_str(&after);
                after.clear();
            }
        }
    }
    (node, before, after)
}

/// The definition of `bang` and the names one step further down the trie
/// (upstream `get_bang_definition_and_ac`).
fn definition_and_ac<'a>(trie: &'a Node, bang: &str) -> (Option<&'a str>, Vec<String>) {
    let (node, before, after) = get_node(trie, bang);
    match node {
        Node::Branch(map) if !after.is_empty() => (
            None,
            map.keys()
                .filter(|key| key.starts_with(&after))
                .map(|key| format!("{before}{key}"))
                .collect(),
        ),
        Node::Branch(map) => (
            map.get(LEAF_KEY).and_then(|leaf| match leaf {
                Node::Leaf(definition) => Some(definition.as_str()),
                Node::Branch(_) => None,
            }),
            map.keys()
                .filter(|key| *key != LEAF_KEY)
                .map(|key| format!("{before}{key}"))
                .collect(),
        ),
        // a leaf with a rest is no bang (upstream iterates the characters of
        // the definition, which never yields a bang either)
        Node::Leaf(_) if !after.is_empty() => (None, Vec::new()),
        Node::Leaf(definition) => (Some(definition), Vec::new()),
    }
}

/// The URL and the rank of a definition; without a query the URL is the home
/// page of the site (upstream `resolve_bang_definition`).
pub fn resolve_bang_definition(definition: &str, query: &str) -> (String, i64) {
    let (url, rank) = definition.split_once('\u{1}').unwrap_or((definition, ""));
    let url = match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    };
    let url = if query.is_empty() {
        // scheme://netloc
        match url.split_once("://") {
            Some((scheme, rest)) => {
                let netloc = rest.split(['/', '?', '#']).next().unwrap_or_default();
                format!("{scheme}://{netloc}")
            }
            None => "://".to_string(),
        }
    } else {
        url.replace('\u{2}', &quote_plus(query))
    };
    (url, rank.trim().parse().unwrap_or(0))
}

/// Python's `urllib.parse.quote_plus`.
fn quote_plus(value: &str) -> String {
    sxn_core::util::encode_query(value).replace("%20", "+")
}

/// The definition of `bang` and every bang that starts with it, the most
/// used first (upstream `get_bang_definition_and_autocomplete`).
pub fn get_bang_definition_and_autocomplete(
    trie: &Node,
    bang: &str,
) -> (Option<String>, Vec<String>) {
    let (definition, first) = definition_and_ac(trie, bang);
    let mut found: Vec<(String, i64)> = Vec::new();
    let mut queued: HashSet<String> = first.iter().cloned().collect();
    let mut current: VecDeque<String> = first.into();
    while let Some(candidate) = current.pop_front() {
        let (candidate_definition, more) = definition_and_ac(trie, &candidate);
        if let Some(candidate_definition) = candidate_definition.filter(|d| !d.is_empty()) {
            let (_, rank) = resolve_bang_definition(candidate_definition, "");
            found.push((candidate.clone(), rank));
        }
        for bang in more {
            if queued.insert(bang.clone()) {
                current.push_back(bang);
            }
        }
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    (
        definition.map(str::to_string),
        found.into_iter().map(|(bang, _)| bang).collect(),
    )
}

/// Is `bang` an external bang?
pub fn is_external_bang(bang: &str) -> bool {
    definition_and_ac(&EXTERNAL_BANGS, bang).0.is_some()
}

/// The URL an external bang redirects to (upstream `get_bang_url`).
pub fn get_bang_url(bang: &str, query: &str) -> Option<String> {
    let (definition, _) = definition_and_ac(&EXTERNAL_BANGS, bang);
    definition.map(|definition| resolve_bang_definition(definition, query).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream's `TEST_DB` of `tests/unit/test_external_bangs.py`.
    fn test_db() -> Node {
        let leaf = |url: &str| format!("{url}\u{2}\u{1}0");
        serde_json::from_value(serde_json::json!({
            "exam": {"ple": leaf("//example.com/"), LEAF_KEY: leaf("//wikipedia.org/wiki/")},
            "sea": {
                LEAF_KEY: leaf("sea"),
                "rch": {LEAF_KEY: leaf("search"), "ing": leaf("searching")},
                "s": {"on": leaf("season"), "capes": leaf("seascape")},
            },
        }))
        .unwrap()
    }

    #[test]
    fn get_node_walks_the_trie() {
        let db = test_db();
        let (node, before, after) = get_node(&db, "example");
        assert!(matches!(node, Node::Leaf(url) if url.starts_with("//example.com/")));
        assert_eq!((before.as_str(), after.as_str()), ("example", ""));
        let (node, before, after) = get_node(&db, "examp");
        assert!(matches!(node, Node::Branch(_)));
        assert_eq!((before.as_str(), after.as_str()), ("exam", "p"));
        let (_, before, after) = get_node(&db, "examples");
        assert_eq!((before.as_str(), after.as_str()), ("example", "s"));
    }

    #[test]
    fn resolve_builds_the_url() {
        let (url, rank) = resolve_bang_definition("//example.com/\u{2}\u{1}42", "a b&c");
        assert_eq!((url.as_str(), rank), ("https://example.com/a+b%26c", 42));
        let (url, rank) = resolve_bang_definition("http://example.com/\u{2}\u{1}0", "text");
        assert_eq!((url.as_str(), rank), ("http://example.com/text", 0));
        // no query: the home page
        let (url, _) = resolve_bang_definition("//example.com/search?q=\u{2}\u{1}", "");
        assert_eq!(url, "https://example.com");
    }

    #[test]
    fn autocomplete_follows_upstream() {
        let db = test_db();
        let (definition, ac) = get_bang_definition_and_autocomplete(&db, "exam");
        assert!(definition.unwrap().starts_with("//wikipedia.org"));
        assert_eq!(ac, ["example"]);
        let (definition, ac) = get_bang_definition_and_autocomplete(&db, "example");
        assert!(definition.unwrap().starts_with("//example.com"));
        assert!(ac.is_empty());
        let (definition, ac) = get_bang_definition_and_autocomplete(&db, "examp");
        assert_eq!((definition, ac), (None, vec!["example".to_string()]));
        let (definition, ac) = get_bang_definition_and_autocomplete(&db, "sea");
        assert!(definition.unwrap().starts_with("sea"));
        assert_eq!(ac, ["search", "searching", "seascapes", "season"]);
    }

    #[test]
    fn the_upstream_data() {
        assert_eq!(
            get_bang_url("g", "test").as_deref(),
            Some("https://www.google.com/search?q=test")
        );
        let (definition, ac) = get_bang_definition_and_autocomplete(&EXTERNAL_BANGS, "duckduckgo");
        assert!(definition.unwrap().starts_with("//duckduckgo.com/?q="));
        assert!(ac.is_empty());
        // a region bang
        assert_eq!(
            get_bang_url("g.de", "rust lang").as_deref(),
            Some("https://www.google.de/#q=rust+lang")
        );
        // upstream's wa is wolfram alpha, the wayback machine is wayback
        assert!(get_bang_url("wa", "x")
            .unwrap()
            .contains("wolframalpha.com"));
        assert_eq!(
            get_bang_url("wayback", "example.org").as_deref(),
            Some("https://web.archive.org/web/*/example.org")
        );
        assert!(!is_external_bang("notfoundbang"));
        // the most used bangs come first
        let (_, ac) = get_bang_definition_and_autocomplete(&EXTERNAL_BANGS, "g");
        assert_eq!(ac.first().map(String::as_str), Some("google"));
    }

    #[test]
    fn miyami_bangs_are_added() {
        assert_eq!(
            get_bang_url("ghs", "rust").as_deref(),
            Some("https://github.com/search?q=rust")
        );
        assert_eq!(
            get_bang_url("presearch", "").as_deref(),
            Some("https://presearch.com")
        );
        // the upstream bangs on the same path are still there
        assert!(get_bang_url("gh", "x")
            .unwrap()
            .starts_with("https://github.com/"));
        assert!(is_external_bang("pr"));
    }
}
