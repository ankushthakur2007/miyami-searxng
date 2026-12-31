//! Plugins (upstream `searx/plugins`).
//!
//! A plugin sees every result of a search (`on_result`, it may change or
//! drop the result) and adds answers after the search (`post_search`).  The
//! plugins listed in the settings are loaded; `active` is their default and
//! every user can switch them on and off in the preferences.

mod calculator;
mod hostnames;
pub mod numbers;
mod time_zone;
mod tor_check;
mod unit_converter;

use std::net::IpAddr;

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;
use sxn_core::http::HttpClient;
use sxn_core::model::{Answer, ResultKind, SearchResponse, SearchResult};
use sxn_core::preferences::Preferences;
use sxn_core::settings::Settings;

pub use calculator::evaluate;

/// What the preferences show of a plugin (upstream `PluginInfo`).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct PluginInfo {
    /// The id of the plugin (the form field is `plugin_<id>`).
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// The tab of the preferences: `general`, `ui`, `privacy` or `query`
    /// (the special queries); none: not shown.
    pub preference_section: Option<&'static str>,
    /// Short examples of the queries.
    pub examples: &'static [&'static str],
    /// The first word of the query that runs the plugin; none: any query.
    pub keywords: &'static [&'static str],
}

/// A plugin in the list of the preferences.
#[derive(Debug, Clone, Serialize)]
pub struct PluginEntry {
    #[serde(flatten)]
    pub info: PluginInfo,
    /// The default of the instance (`active` in the settings).
    pub default_on: bool,
    /// The plugin runs for this user.
    pub active: bool,
}

/// What a plugin knows of the search.
pub struct PluginRequest<'a> {
    /// The query without bangs (upstream `search_query.query`).
    pub query: &'a str,
    pub pageno: usize,
    /// The locale of the interface (`en`, `de-DE`).
    pub locale: &'a str,
    /// The address of the client (the one the limiter sees).
    pub client_ip: Option<IpAddr>,
    pub user_agent: &'a str,
    /// The URL of the DOI resolver of the user (upstream `get_doi_resolver`).
    pub doi_resolver: Option<&'a str>,
    /// The client of the plugins that fetch something.
    pub http: &'a HttpClient,
}

/// A plugin.
#[async_trait]
pub trait Plugin: Send + Sync {
    fn info(&self) -> PluginInfo;

    /// Every result of the search: `false` drops it.
    fn on_result(&self, _request: &PluginRequest<'_>, _result: &mut SearchResult) -> bool {
        true
    }

    /// The whole response, after `on_result` (infoboxes, order).
    fn on_response(&self, _request: &PluginRequest<'_>, _response: &mut SearchResponse) {}

    /// The answers of the plugin (only called for its keywords).
    async fn post_search(&self, _request: &PluginRequest<'_>) -> Vec<Answer> {
        Vec::new()
    }
}

/// The plugins of the instance.
pub struct PluginRegistry {
    /// The plugins and their default (`active`).
    plugins: Vec<(Box<dyn Plugin>, bool)>,
}

impl PluginRegistry {
    /// The plugins of the settings: upstream's `plugins:` map (every listed
    /// plugin is loaded, `active` is the default) or miyami's older
    /// `search.plugins` list (the listed plugins, active).
    pub fn from_settings(settings: &Settings) -> Self {
        let listed: Vec<(String, bool)> = if settings.plugins.is_empty() {
            let names = &settings.search.plugins;
            names
                .iter()
                .map(|name| (name.to_lowercase(), true))
                .collect()
        } else {
            let plugins = &settings.plugins;
            plugins
                .iter()
                .map(|plugin| (plugin.name.to_lowercase(), plugin.enabled))
                .collect()
        };
        let mut plugins: Vec<(Box<dyn Plugin>, bool)> = Vec::new();
        for (name, active) in listed {
            let plugin: Box<dyn Plugin> = match name.as_str() {
                "calculator" => Box::new(calculator::Calculator),
                "hash_plugin" => Box::new(HashPlugin),
                "self_info" => Box::new(SelfInfo),
                "time_zone" => Box::new(time_zone::TimeZone::default()),
                "tor_check" => Box::new(tor_check::TorCheck::default()),
                "unit_converter" => Box::new(unit_converter::UnitConverter),
                "tracker_url_remover" => Box::new(TrackerUrlRemover),
                "oa_doi_rewrite" => Box::new(OaDoiRewrite),
                "infinite_scroll" | "infinitescroll" => Box::new(InfiniteScroll),
                // upstream `init`: without Tor there are no onion results
                "ahmia_filter" if settings.outgoing.using_tor_proxy => Box::new(AhmiaFilter),
                "ahmia_filter" => continue,
                // upstream `init`: no `hostnames:` section, no plugin
                "hostnames" => match hostnames::Hostnames::from_settings(&settings.hostnames) {
                    Some(plugin) => Box::new(plugin),
                    None => continue,
                },
                other => {
                    tracing::warn!("plugin {other} is not implemented, it is not loaded");
                    continue;
                }
            };
            if plugins.iter().any(|(p, _)| p.info().id == plugin.info().id) {
                tracing::warn!("plugin {name} is listed twice");
                continue;
            }
            plugins.push((plugin, active));
        }
        Self { plugins }
    }

    /// Does the plugin run for this user (upstream `user_plugins`)?  What the
    /// user switched on wins over what he switched off, then the default.
    fn runs(id: &str, default_on: bool, preferences: &Preferences) -> bool {
        preferences.enabled_plugins.contains(id)
            || (default_on && !preferences.disabled_plugins.contains(id))
    }

    /// Is the plugin `id` loaded and on for this user?
    pub fn is_active(&self, id: &str, preferences: &Preferences) -> bool {
        self.plugins
            .iter()
            .any(|(plugin, on)| plugin.info().id == id && Self::runs(id, *on, preferences))
    }

    /// The plugins for the preferences page (upstream `PluginStorage.info`).
    pub fn list(&self, preferences: &Preferences) -> Vec<PluginEntry> {
        self.plugins
            .iter()
            .map(|(plugin, on)| {
                let info = plugin.info();
                PluginEntry {
                    info,
                    default_on: *on,
                    active: Self::runs(info.id, *on, preferences),
                }
            })
            .collect()
    }

    /// The ids of the loaded plugins.
    pub fn names(&self) -> Vec<String> {
        let plugins = self.plugins.iter();
        plugins.map(|(p, _)| p.info().id.to_string()).collect()
    }

    /// Run the plugins of the user on a finished search.
    pub async fn run(
        &self,
        preferences: &Preferences,
        request: &PluginRequest<'_>,
        response: &mut SearchResponse,
    ) {
        let active: Vec<&dyn Plugin> = self
            .plugins
            .iter()
            .filter(|(plugin, on)| Self::runs(plugin.info().id, *on, preferences))
            .map(|(plugin, _)| plugin.as_ref())
            .collect();
        // the first plugin that drops a result ends it (upstream `on_result`)
        response
            .results
            .retain_mut(|result| active.iter().all(|p| p.on_result(request, result)));
        for plugin in &active {
            plugin.on_response(request, response);
        }
        // a plugin with keywords only answers a query that starts with one
        let keyword = request.query.split_whitespace().next();
        for plugin in &active {
            let info = plugin.info();
            if !info.keywords.is_empty() && keyword.is_some_and(|k| !info.keywords.contains(&k)) {
                continue;
            }
            // upstream `extend(f"plugin: {plugin.id}", results)` into its AnswerSet
            for mut answer in plugin.post_search(request).await {
                answer.engine = format!("plugin: {}", info.id);
                crate::search::push_answer(&mut response.answers, answer);
            }
        }
    }
}

/// A plain answer.
fn answer(text: String) -> Answer {
    Answer {
        answer: text,
        ..Default::default()
    }
}

/// The digests of a text (`sha256 some text`).
pub struct HashPlugin;

const HASHES: &[&str] = &["md5", "sha1", "sha224", "sha256", "sha384", "sha512"];

#[async_trait]
impl Plugin for HashPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "hash_plugin",
            name: "Hash plugin",
            description: "Converts strings to different hash digests. Available functions: md5, sha1, sha224, sha256, sha384, sha512.",
            preference_section: Some("query"),
            examples: &["sha512 The quick brown fox jumps over the lazy dog"],
            keywords: HASHES,
        }
    }

    async fn post_search(&self, request: &PluginRequest<'_>) -> Vec<Answer> {
        if request.pageno > 1 {
            return Vec::new();
        }
        let Some((function, text)) = request.query.split_once(' ') else {
            return Vec::new();
        };
        let text = text.trim();
        match digest(&function.to_lowercase(), text) {
            Some(hex) if !text.is_empty() => {
                let label = crate::i18n::tr(request.locale, "hash digest", "hash digest");
                vec![answer(format!("{function} {label}: {hex}"))]
            }
            _ => Vec::new(),
        }
    }
}

/// The address and the user agent of the client (`ip`, `user-agent`).
pub struct SelfInfo;

#[async_trait]
impl Plugin for SelfInfo {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "self_info",
            name: "Self Information",
            description: r#"Displays your IP if the query is "ip" and your user agent if the query is "user-agent"."#,
            preference_section: Some("query"),
            examples: &[],
            keywords: &["ip", "user-agent"],
        }
    }

    async fn post_search(&self, request: &PluginRequest<'_>) -> Vec<Answer> {
        if request.pageno > 1 {
            return Vec::new();
        }
        let query = request.query.to_lowercase();
        let mut answers = Vec::new();
        // upstream's msgids, in the interface locale
        let tr = |msgid| crate::i18n::tr(request.locale, msgid, msgid);
        if let Some(ip) = request.client_ip.filter(|_| query.starts_with("ip")) {
            answers.push(answer(format!("{}{ip}", tr("Your IP is: "))));
        }
        if query.starts_with("user-agent") {
            let agent = request.user_agent;
            answers.push(answer(format!("{}{agent}", tr("Your user-agent is: "))));
        }

        answers
    }
}

/// Loads the next page at the end of the results (the work is done by
/// `app.js`, see `results.html`).
pub struct InfiniteScroll;

#[async_trait]
impl Plugin for InfiniteScroll {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "infiniteScroll",
            name: "Infinite scroll",
            description:
                "Automatically loads the next page when scrolling to bottom of the current page",
            preference_section: Some("ui"),
            examples: &[],
            keywords: &[],
        }
    }
}

/// Removes the tracker arguments (the ClearURLs rules) from the URLs of the
/// results and of the infoboxes, the URLs stay otherwise untouched.
pub struct TrackerUrlRemover;

#[async_trait]
impl Plugin for TrackerUrlRemover {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "tracker_url_remover",
            name: "Tracker URL remover",
            description: "Remove trackers arguments from the returned URL",
            preference_section: Some("privacy"),
            examples: &[],
            keywords: &[],
        }
    }

    fn on_result(&self, _request: &PluginRequest<'_>, result: &mut SearchResult) -> bool {
        use sxn_core::util::remove_tracker_args;
        result.url = remove_tracker_args(&result.url);
        for url in [
            &mut result.img_src,
            &mut result.thumbnail,
            &mut result.iframe_src,
        ]
        .into_iter()
        .flatten()
        {
            *url = remove_tracker_args(url);
        }
        true
    }

    fn on_response(&self, _request: &PluginRequest<'_>, response: &mut SearchResponse) {
        let infoboxes = response.infoboxes.iter_mut();
        for link in infoboxes.flat_map(|infobox| infobox.urls.iter_mut()) {
            link.url = sxn_core::util::remove_tracker_args(&link.url);
        }
    }
}

/// Rewrites the links to a DOI to the DOI resolver of the user (open access
/// versions instead of paywalls).
pub struct OaDoiRewrite;

#[async_trait]
impl Plugin for OaDoiRewrite {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "oa_doi_rewrite",
            name: "Open Access DOI rewrite",
            description: "Avoid paywalls by redirecting to open-access versions of publications when available",
            preference_section: None,
            examples: &[],
            keywords: &[],
        }
    }

    fn on_result(&self, request: &PluginRequest<'_>, result: &mut SearchResult) -> bool {
        let Some(resolver) = request.doi_resolver.filter(|url| !url.is_empty()) else {
            return true;
        };
        if let Some(mut doi) = extract_doi(&result.url).filter(|doi| doi.len() < 50) {
            for suffix in ["/", ".pdf", ".xml", "/full", "/meta", "/abstract"] {
                if let Some(stripped) = doi.strip_suffix(suffix) {
                    doi = stripped.to_string();
                }
            }
            result.url = format!("{resolver}{doi}");
            if let ResultKind::Paper(paper) = &mut result.kind {
                if paper.doi.is_empty() {
                    paper.doi = doi;
                }
            }
        }
        true
    }
}

/// The DOI in the path or in an argument of an URL.
fn extract_doi(url: &str) -> Option<String> {
    static DOI: Lazy<Regex> = Lazy::new(|| Regex::new(r"10\.\d{4,9}/[^\s]+").unwrap());
    let url = url::Url::parse(url).ok()?;
    if let Some(found) = DOI.find(url.path()) {
        return Some(found.as_str().to_string());
    }
    url.query_pairs()
        .find_map(|(_, value)| DOI.find(&value).map(|found| found.as_str().to_string()))
}

/// Drops the onion results of Ahmia's blacklist (md5 of the host name).
pub struct AhmiaFilter;

/// The blacklist of upstream (`searx/data/ahmia_blacklist.txt`, sorted).
static AHMIA_BLACKLIST: Lazy<Vec<&'static str>> = Lazy::new(|| {
    include_str!("../../data/ahmia_blacklist.txt")
        .lines()
        .collect()
});

#[async_trait]
impl Plugin for AhmiaFilter {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "ahmia_filter",
            name: "Ahmia blacklist",
            description: "Filter out onion results that appear in Ahmia's blacklist.",
            preference_section: Some("general"),
            examples: &[],
            keywords: &[],
        }
    }

    fn on_result(&self, _request: &PluginRequest<'_>, result: &mut SearchResult) -> bool {
        let url = url::Url::parse(&result.url).ok();
        let Some(host) = url.as_ref().and_then(|url| url.host_str()) else {
            return true;
        };
        // upstream: `is_onion` (the results of the onion engines)
        if !host.ends_with(".onion") {
            return true;
        }
        AHMIA_BLACKLIST
            .binary_search(&md5_hex(host.as_bytes()).as_str())
            .is_err()
    }
}

/// Compute a hash of the given algorithm.
pub fn digest(algorithm: &str, payload: &str) -> Option<String> {
    use sha2::Digest;
    fn hex(digest: &[u8]) -> String {
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }
    let bytes = payload.as_bytes();
    Some(match algorithm {
        // MD5 is not part of the sha2 crate, use a small local implementation
        "md5" => md5_hex(bytes),
        "sha1" => hex(&sha1::Sha1::digest(bytes)),
        "sha224" => hex(&sha2::Sha224::digest(bytes)),
        "sha256" => hex(&sha2::Sha256::digest(bytes)),
        "sha384" => hex(&sha2::Sha384::digest(bytes)),
        "sha512" => hex(&sha2::Sha512::digest(bytes)),
        _ => return None,
    })
}

/// A small MD5 implementation (the `md5` crate would pull in another dependency).
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut k = [0u32; 64];
    for (index, value) in k.iter_mut().enumerate() {
        *value = ((index as f64 + 1.0).sin().abs() * 4294967296.0) as u32;
    }

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    let mut message = input.to_vec();
    let bit_length = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_length.to_le_bytes());

    for chunk in message.chunks(64) {
        let mut m = [0u32; 16];
        for (index, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                chunk[index * 4],
                chunk[index * 4 + 1],
                chunk[index * 4 + 2],
                chunk[index * 4 + 3],
            ]);
        }

        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | ((!b) & d), i),
                1 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::new();
    for value in [a0, b0, c0, d0] {
        for byte in value.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A request of the first page in English.
    pub(crate) fn request<'a>(query: &'a str, http: &'a HttpClient) -> PluginRequest<'a> {
        PluginRequest {
            query,
            pageno: 1,
            locale: "en",
            client_ip: Some("192.0.2.1".parse().unwrap()),
            user_agent: "test agent",
            doi_resolver: Some("https://oadoi.org/"),
            http,
        }
    }

    fn http() -> HttpClient {
        HttpClient::new(&Default::default()).unwrap()
    }

    fn answers(plugin: &dyn Plugin, query: &str) -> Vec<String> {
        let http = http();
        let request = request(query, &http);
        let future = plugin.post_search(&request);
        let answers = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future);
        answers.into_iter().map(|answer| answer.answer).collect()
    }

    #[test]
    fn the_query_plugins_answer_like_upstream() {
        assert_eq!(
            answers(&HashPlugin, "md5 abc"),
            ["md5 hash digest: 900150983cd24fb0d6963f7d28e17f72"]
        );
        assert!(answers(&HashPlugin, "md5").is_empty());
        assert_eq!(answers(&SelfInfo, "ip"), ["Your IP is: 192.0.2.1"]);
        assert_eq!(
            answers(&SelfInfo, "user-agent"),
            ["Your user-agent is: test agent"]
        );
        assert_eq!(answers(&calculator::Calculator, "2+2"), ["2+2 = 4"]);
        assert_eq!(
            answers(&unit_converter::UnitConverter, "1 km in m"),
            ["1,000 m"]
        );
    }

    #[test]
    fn the_user_switches_the_plugins() {
        let settings = Settings::from_yaml(
            "use_default_settings: false\nplugins:\n  searx.plugins.calculator.SXNGPlugin:\n    active: true\n  searx.plugins.oa_doi_rewrite.SXNGPlugin:\n    active: false\n  searx.plugins.unknown.SXNGPlugin:\n    active: true\n",
        )
        .unwrap();
        let registry = PluginRegistry::from_settings(&settings);
        assert_eq!(registry.names(), ["calculator", "oa_doi_rewrite"]);
        let mut preferences = Preferences::default();
        assert!(registry.is_active("calculator", &preferences));
        assert!(!registry.is_active("oa_doi_rewrite", &preferences));
        preferences.disabled_plugins.insert("calculator".into());
        preferences.enabled_plugins.insert("oa_doi_rewrite".into());
        let list = registry.list(&preferences);
        assert!(list[0].default_on && !list[0].active);
        assert!(!list[1].default_on && list[1].active);
    }

    #[test]
    fn a_doi_link_goes_to_the_resolver() {
        let http = http();
        let request = request("x", &http);
        let mut result = SearchResult::new(
            "https://www.example.org/doi/10.1000/xyz123.pdf",
            String::new(),
            String::new(),
        );
        assert!(OaDoiRewrite.on_result(&request, &mut result));
        assert_eq!(result.url, "https://oadoi.org/10.1000/xyz123");
    }

    #[test]
    fn hashes_are_computed() {
        assert_eq!(
            digest("sha256", "abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            digest("md5", "abc").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }

    #[test]
    fn the_ahmia_blacklist_is_sorted() {
        assert!(AHMIA_BLACKLIST.len() > 60_000);
        assert!(AHMIA_BLACKLIST.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_doi_is_found_in_the_path_or_in_an_argument() {
        assert_eq!(
            extract_doi("https://example.org/doi/10.1000/xyz123.pdf").as_deref(),
            Some("10.1000/xyz123.pdf")
        );
        assert_eq!(
            extract_doi("https://example.org/view?id=10.1234%2Fabc").as_deref(),
            Some("10.1234/abc")
        );
        assert_eq!(extract_doi("https://example.org/10.12/short"), None);
    }
}
