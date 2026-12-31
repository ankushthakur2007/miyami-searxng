//! The Tor check (upstream `plugins/tor_check.py`): is the address of the
//! client a Tor exit node?  The list of the exit nodes is fetched at most
//! once per hour.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sxn_core::http::HttpClient;
use sxn_core::model::Answer;

use super::{answer, Plugin, PluginInfo, PluginRequest};

/// The list of the Tor exit nodes.
const EXIT_LIST: &str = "https://check.torproject.org/exit-addresses";
const KEYWORDS: &[&str] = &["tor-check", "tor_check", "torcheck", "tor", "tor check"];
const MAX_AGE: Duration = Duration::from_secs(3600);

type ExitNodes = Arc<HashSet<String>>;

/// Checks if the address of the request is a Tor exit node.
#[derive(Default)]
pub struct TorCheck {
    exit_nodes: Mutex<Option<(Instant, ExitNodes)>>,
}

#[async_trait]
impl Plugin for TorCheck {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "tor_check",
            name: "Tor check plugin",
            description: "This plugin checks if the address of the request is a Tor exit-node, and informs the user if it is; like check.torproject.org, but from SearXNG.",
            preference_section: Some("query"),
            examples: &[],
            keywords: KEYWORDS,
        }
    }

    async fn post_search(&self, request: &PluginRequest<'_>) -> Vec<Answer> {
        let query = request.query.to_lowercase();
        if request.pageno > 1 || !KEYWORDS.contains(&query.as_str()) {
            return Vec::new();
        }
        let Some(nodes) = self.exit_nodes(request.http).await else {
            let msgid = "Could not download the list of Tor exit-nodes from";
            let text = crate::i18n::tr(request.locale, msgid, msgid);
            return vec![answer(format!("{text} {EXIT_LIST}"))];
        };
        let Some(ip) = request.client_ip else {
            return Vec::new();
        };
        vec![answer(verdict(&nodes, &ip.to_string(), request.locale))]
    }
}

impl TorCheck {
    /// The exit nodes, fetched again when the list is older than an hour.
    async fn exit_nodes(&self, http: &HttpClient) -> Option<ExitNodes> {
        if let Some((fetched, nodes)) = self.exit_nodes.lock().ok()?.as_ref() {
            if fetched.elapsed() < MAX_AGE {
                return Some(nodes.clone());
            }
        }
        let nodes: ExitNodes = Arc::new(parse(&http.get_text(EXIT_LIST).await.ok()?));
        *self.exit_nodes.lock().ok()? = Some((Instant::now(), nodes.clone()));
        Some(nodes)
    }
}

/// The addresses of the `ExitAddress <ip> <date>` lines.
fn parse(list: &str) -> HashSet<String> {
    list.lines()
        .filter_map(|line| line.strip_prefix("ExitAddress "))
        .filter_map(|rest| rest.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// The answer in the interface locale (upstream's msgids).
fn verdict(nodes: &HashSet<String>, ip: &str, locale: &str) -> String {
    let msgid = if nodes.contains(ip) {
        "You are using Tor and it looks like you have the external IP address"
    } else {
        "You are not using Tor and you have the external IP address"
    };
    format!("{} {ip}", crate::i18n::tr(locale, msgid, msgid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exit_list_is_parsed() {
        let nodes = parse(
            "ExitNode 0011BD2485AD45D984EC4159C88FC066E5E3300E\nPublished 2026-12-05 01:00:00\nExitAddress 162.247.74.201 2026-12-05 01:02:03\nLastStatus x\nExitAddress 185.220.101.4 2026-12-05 02:00:00\n",
        );
        assert_eq!(nodes.len(), 2);
        assert!(verdict(&nodes, "185.220.101.4", "en").starts_with("You are using Tor"));
        assert!(verdict(&nodes, "10.0.0.1", "").starts_with("You are not using Tor"));
        assert!(verdict(&nodes, "10.0.0.1", "de").ends_with(" 10.0.0.1"));
        assert!(!verdict(&nodes, "10.0.0.1", "de").starts_with("You are"));
    }
}
