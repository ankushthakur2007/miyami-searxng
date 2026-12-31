//! The software modules: repositories (upstream `gitea.py`, `gitlab.py`,
//! `sourcehut.py`, `huggingface.py`, `ollama.py`), packages (`npm.py`,
//! `pkg_go_dev.py`, `lib_rs.py`, `metacpan.py`, `alpinelinux.py`,
//! `voidlinux.py`, `cachy_os.py`) and documentation (`microsoft_learn.py`,
//! `nvd.py`).

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json as object, Value};
use sxn_core::engine::{EngineResult, SearchContext};
use sxn_core::model::{Package, SearchResult};
use sxn_core::util::html_to_text;

use super::{
    array, humanize_bytes, iso_date, json, number, package, parse_date, quote_plus, select,
    select_first, select_text, string, strings, timestamp, urlencode, MiscEngine, Request,
};
use crate::html::absolute;
use crate::xpath::{self, node_text};

/// The first non-empty string at the JSON pointers.
fn first_of(value: &Value, pointers: &[&str]) -> String {
    let mut found = pointers.iter().map(|pointer| string(value, pointer));
    found.find(|text| !text.is_empty()).unwrap_or_default()
}

/// The architecture named in a query, and the query without it (upstream
/// `ARCH_RE.search(query)` then `query.replace(arch, '')`).
fn arch_of(query: &str, archs: &Regex) -> (Option<String>, String) {
    match archs.find(query) {
        Some(arch) => {
            let arch = arch.as_str();
            (
                Some(arch.to_string()),
                query.replace(arch, "").trim().to_string(),
            )
        }
        None => (None, query.to_string()),
    }
}

// gitea

pub(super) fn gitea_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let args = [
        ("q", ctx.query.clone()),
        ("limit", engine.setting("page_size", "10")),
        ("sort", engine.setting("sort", "updated")),
        ("order", engine.setting("order", "desc")),
        ("page", ctx.pageno.to_string()),
    ];
    let base_url = engine.base_url("");
    Request::get(format!(
        "{base_url}/api/v1/repos/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn gitea(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for item in array(&answer, "/data") {
        let content = [string(item, "/language"), string(item, "/description")];
        let content: Vec<String> = content.into_iter().filter(|c| !c.is_empty()).collect();
        let fields = Package {
            package_name: string(item, "/name"),
            maintainer: string(item, "/owner/username"),
            tags: strings(item, "/topics"),
            popularity: string(item, "/stars_count"),
            homepage: string(item, "/website"),
            source_code_url: string(item, "/clone_url"),
            ..Default::default()
        };
        let url = string(item, "/html_url");
        let mut result = package(
            url,
            &string(item, "/full_name"),
            &content.join(" / "),
            fields,
        );
        let thumbnail = first_of(item, &["/avatar_url", "/owner/avatar_url"]);
        result.thumbnail = Some(thumbnail).filter(|url| !url.is_empty());
        result.published_date = iso_date(&first_of(item, &["/updated_at", "/created_at"]));
        results.push(result);
    }
    Ok(results)
}

// gitlab

pub(super) fn gitlab_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let args = [
        ("search", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
    ];
    let base_url = engine.base_url("");
    let api_path = engine.setting("api_path", "api/v4/projects");
    Request::get(format!("{base_url}/{api_path}?{}", urlencode(&args)))
}

pub(super) fn gitlab(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for item in answer.as_array().map_or(&[][..], Vec::as_slice) {
        let name = string(item, "/name");
        let fields = Package {
            package_name: name.clone(),
            maintainer: string(item, "/namespace/name"),
            tags: strings(item, "/tag_list"),
            popularity: string(item, "/star_count"),
            homepage: string(item, "/readme_url"),
            source_code_url: string(item, "/http_url_to_repo"),
            ..Default::default()
        };
        let url = string(item, "/web_url");
        let mut result = package(url, &name, &string(item, "/description"), fields);
        result.thumbnail = Some(string(item, "/avatar_url")).filter(|url| !url.is_empty());
        let updated = first_of(item, &["/last_activity_at", "/created_at"]);
        result.published_date = iso_date(&updated);
        results.push(result);
    }
    Ok(results)
}

// sourcehut

pub(super) fn sourcehut_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let args = [
        ("search", ctx.query.clone()),
        ("page", ctx.pageno.to_string()),
        (
            "sort",
            engine.setting("sourcehut_sort_order", "recently-updated"),
        ),
    ];
    let base_url = engine.base_url("https://sr.ht/projects");
    let mut request = Request::get(format!("{base_url}?{}", urlencode(&args)));
    let useragent = ctx.http.searxng_useragent().to_string();
    request.headers.push(("User-Agent", useragent));
    request
}

pub(super) fn sourcehut(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let base_url = engine.base_url("https://sr.ht/projects");
    let package_html = xpath::parse_html(body);
    let root = xpath::html_element(package_html.as_document());
    let mut results = Vec::new();
    let items = "(//div[@class='event-list'])[1]/div[contains(@class, 'event')]";
    for item in select(root, items) {
        let tags = select(item, "./div[contains(@class, 'tags')]/a/text()");
        let tags = tags.iter().map(node_text);
        let maintainer = select_text(item, "./h4/a[1]");
        let fields = Package {
            package_name: select_text(item, "./h4/a[2]"),
            maintainer: maintainer.trim_start_matches('~').to_string(),
            tags: tags
                .map(|tag| tag.trim_start_matches('#').to_string())
                .collect(),
            ..Default::default()
        };
        // upstream appends the path to the projects page
        let url = absolute(&base_url, &select_text(item, "./h4/a[2]/@href"));
        let title = select_text(item, "./h4");
        results.push(package(url, &title, &select_text(item, "./p"), fields));
    }
    results
}

// npm

pub(super) fn npm_request(ctx: &SearchContext) -> Request {
    const PAGE_SIZE: usize = 25;
    let args = [
        ("from", ((ctx.pageno.max(1) - 1) * PAGE_SIZE).to_string()),
        ("q", ctx.query.clone()),
        ("size", PAGE_SIZE.to_string()),
    ];
    Request::get(format!(
        "https://api.npms.io/v2/search?{}",
        urlencode(&args)
    ))
}

pub(super) fn npm(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for entry in array(&answer, "/results") {
        let item = &entry["package"];
        let flags = entry["flags"]
            .as_object()
            .into_iter()
            .flat_map(|f| f.keys());
        let mut tags: Vec<String> = flags.cloned().collect();
        tags.extend(strings(item, "/keywords"));
        let name = string(item, "/name");
        let fields = Package {
            package_name: name.clone(),
            version: string(item, "/version"),
            maintainer: string(item, "/author/name"),
            tags,
            homepage: string(item, "/links/homepage"),
            source_code_url: string(item, "/links/repository"),
            ..Default::default()
        };
        let url = string(item, "/links/npm");
        let mut result = package(url, &name, &string(item, "/description"), fields);
        result.published_date = iso_date(&string(item, "/date"));
        results.push(result);
    }
    Ok(results)
}

// pkg.go.dev

pub(super) fn pkg_go_dev_request(ctx: &SearchContext) -> Request {
    let args = [("q", ctx.query.clone())];
    Request::get(format!("https://pkg.go.dev/v1/search?{}", urlencode(&args)))
}

pub(super) fn pkg_go_dev(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for item in array(&answer, "/items") {
        let path = string(item, "/packagePath");
        let fields = Package {
            package_name: path.clone(),
            version: string(item, "/version"),
            ..Default::default()
        };
        let url = format!("https://pkg.go.dev/{path}");
        results.push(package(url, &path, &string(item, "/synopsis"), fields));
    }
    Ok(results)
}

// lib.rs

pub(super) fn lib_rs_request(ctx: &SearchContext) -> Request {
    Request::get(format!(
        "https://lib.rs/search?q={}",
        quote_plus(&ctx.query)
    ))
}

pub(super) fn lib_rs(body: &str) -> Vec<SearchResult> {
    let package_html = xpath::parse_html(body);
    let root = xpath::html_element(package_html.as_document());
    let mut results = Vec::new();
    for item in select(root, "/html/body/main/div/ol/li/a") {
        let name = select_text(item, r#"./div[@class="h"]/h4"#);
        let tags = select(
            item,
            r#"./div[@class="meta"]/span[contains(@class, "k")]/text()"#,
        );
        let fields = Package {
            package_name: name.clone(),
            version: select_text(
                item,
                r#"./div[@class="meta"]/span[contains(@class, "version")]"#,
            ),
            popularity: select_text(item, r#"./div[@class="meta"]/span[@class="downloads"]"#),
            tags: tags.iter().map(node_text).collect(),
            ..Default::default()
        };
        let url = format!("https://lib.rs{}", select_text(item, "./@href"));
        let content = select_text(item, r#"./div[@class="h"]/p"#);
        results.push(package(url, &name, &content, fields));
    }
    results
}

// metacpan

pub(super) fn metacpan_request(ctx: &SearchContext) -> Request {
    const PAGE_SIZE: usize = 20;
    // upstream's top-level `filter` is refused by the Elasticsearch of
    // metacpan ("Unknown key for a START_OBJECT in [filter]"): a bool query
    let query = object!({
        "query": {"bool": {
            "must": [{"multi_match": {
                "type": "most_fields",
                "fields": ["documentation", "documentation.*"],
                "analyzer": "camelcase",
                "query": ctx.query,
            }}],
            "filter": [
                {"exists": {"field": "documentation"}},
                {"term": {"status": "latest"}},
                {"term": {"indexed": true}},
                {"term": {"authorized": true}},
            ],
        }},
        "sort": [{"_score": {"order": "desc"}}, {"date": {"order": "desc"}}],
        "_source": ["documentation", "abstract"],
        "size": PAGE_SIZE,
        "from": (ctx.pageno.max(1) - 1) * PAGE_SIZE,
    });
    Request {
        url: "https://fastapi.metacpan.org/v1/file/_search".to_string(),
        headers: vec![("Content-Type", "application/json".to_string())],
        body: Some(query.to_string()),
    }
}

pub(super) fn metacpan(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for hit in array(&answer, "/hits/hits") {
        let module = string(hit, "/_source/documentation");
        let url = format!("https://metacpan.org/pod/{module}");
        let content = string(hit, "/_source/abstract");
        results.push(SearchResult::new(url, module, content));
    }
    Ok(results)
}

// alpine linux

/// The architectures of Alpine Linux.
static ALPINE_ARCHS: Lazy<Regex> =
    Lazy::new(|| Regex::new("x86_64|x86|aarch64|armhf|ppc64le|s390x|armv7|riscv64").unwrap());

pub(super) fn alpinelinux_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let (arch, query) = arch_of(&ctx.query, &ALPINE_ARCHS);
    let args = [
        ("name", format!("*{query}*")),
        ("page", ctx.pageno.to_string()),
        (
            "arch",
            arch.unwrap_or_else(|| engine.setting("alpine_arch", "x86_64")),
        ),
    ];
    let base_url = engine.base_url("https://pkgs.alpinelinux.org");
    Request::get(format!("{base_url}/packages?{}", urlencode(&args)))
}

pub(super) fn alpinelinux(engine: &MiscEngine, body: &str) -> Vec<SearchResult> {
    let base_url = engine.base_url("https://pkgs.alpinelinux.org");
    let package_html = xpath::parse_html(body);
    let root = xpath::html_element(package_html.as_document());
    let mut results = Vec::new();
    for row in select(root, "//table/tbody/tr") {
        if select(row, "./td").len() < 9 {
            continue;
        }
        let cell = |class: &str| select_text(row, &format!("./td[contains(@class, \"{class}\")]"));
        let name = cell("package");
        let fields = Package {
            package_name: name.clone(),
            version: cell("version"),
            homepage: select_text(row, r#"./td[contains(@class, "url")]/a/@href"#),
            maintainer: cell("maintainer"),
            license_name: cell("license"),
            tags: vec![cell("repo")],
            ..Default::default()
        };
        let href = select_text(row, r#"./td[contains(@class, "package")]/a/@href"#);
        let mut result = package(format!("{base_url}{href}"), &name, "", fields);
        result.published_date = iso_date(&cell("bdate"));
        results.push(result);
    }
    results
}

// void linux

/// The architectures of Void Linux (the longest first).
static VOID_ARCHS: Lazy<Regex> = Lazy::new(|| {
    Regex::new("aarch64-musl|armv6l-musl|armv7l-musl|x86_64-musl|aarch64|armv6l|armv7l|i686|x86_64")
        .unwrap()
});

pub(super) fn voidlinux_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let (arch, query) = arch_of(&ctx.query, &VOID_ARCHS);
    let arch = arch.unwrap_or_else(|| engine.setting("void_arch", "x86_64"));
    Request::get(format!(
        "https://xq-api.voidlinux.org/v1/query/{arch}?q={}",
        quote_plus(&query)
    ))
}

pub(super) fn voidlinux(body: &str) -> EngineResult<Vec<SearchResult>> {
    static SUBPACKAGE: Lazy<Regex> = Lazy::new(|| Regex::new("-(32bit|dbg)$").unwrap());
    let answer = json(body)?;
    // the packages of one template share its URL: one result for them
    let mut templates: Vec<(String, Vec<&Value>)> = Vec::new();
    for item in array(&answer, "/data") {
        let slug = SUBPACKAGE.replace(item["name"].as_str().unwrap_or_default(), "");
        let url = format!("https://github.com/void-linux/void-packages/tree/master/srcpkgs/{slug}");
        match templates.iter_mut().find(|(known, _)| *known == url) {
            Some((_, packages)) => packages.push(item),
            None => templates.push((url, vec![item])),
        }
    }
    let mut results = Vec::new();
    for (url, packages) in templates {
        let first = packages[0];
        let names: Vec<String> = packages.iter().map(|p| string(p, "/name")).collect();
        let size = humanize_bytes(number(first, "/filename_size").unwrap_or(0));
        let content = format!("{} - {size}", string(first, "/short_desc"));
        let fields = Package {
            package_name: names.join(" | "),
            version: format!(
                "v{}_{}",
                string(first, "/version"),
                string(first, "/revision")
            ),
            tags: packages.iter().map(|p| string(p, "/repository")).collect(),
            ..Default::default()
        };
        results.push(package(url, &names.join(" | "), &content, fields));
    }
    Ok(results)
}

// cachy os

pub(super) fn cachy_os_request(ctx: &SearchContext) -> Request {
    let args = [
        ("search", ctx.query.clone()),
        ("page_size", "15".to_string()),
        ("current_page", ctx.pageno.to_string()),
    ];
    let url = "https://packages.cachyos.org/api/search";
    Request::get(format!("{url}?{}", urlencode(&args)))
}

pub(super) fn cachy_os(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for item in array(&answer, "/packages") {
        let name = string(item, "/pkg_name");
        let arch = string(item, "/pkg_arch");
        let repo = string(item, "/repo_name");
        let fields = Package {
            package_name: name.clone(),
            version: string(item, "/pkg_version"),
            tags: vec![arch.clone()],
            ..Default::default()
        };
        let url = format!("https://packages.cachyos.org/package/{repo}/{arch}/{name}");
        let title = format!("{name} ({repo})");
        let mut result = package(url, &title, &string(item, "/pkg_desc"), fields);
        let built = number(item, "/pkg_builddate");
        result.published_date = built.and_then(|built| timestamp(built as i64));
        results.push(result);
    }
    Ok(results)
}

// hugging face

pub(super) fn huggingface_request(engine: &MiscEngine, ctx: &SearchContext) -> Request {
    let endpoint = engine.setting("huggingface_endpoint", "models");
    // upstream asks without a limit: 1000 results (700 KB) per search
    let args = [
        ("direction", "-1".to_string()),
        ("search", ctx.query.clone()),
        ("limit", "20".to_string()),
    ];
    let base_url = engine.base_url("https://huggingface.co");
    Request::get(format!("{base_url}/api/{endpoint}?{}", urlencode(&args)))
}

pub(super) fn huggingface(engine: &MiscEngine, body: &str) -> EngineResult<Vec<SearchResult>> {
    let endpoint = engine.setting("huggingface_endpoint", "models");
    let base_url = engine.base_url("https://huggingface.co");
    let answer = json(body)?;
    let mut results = Vec::new();
    for entry in answer.as_array().map_or(&[][..], Vec::as_slice) {
        let id = string(entry, "/id");
        let url = match endpoint.as_str() {
            "models" => format!("{base_url}/{id}"),
            endpoint => format!("{base_url}/{endpoint}/{id}"),
        };
        let mut contents = Vec::new();
        if let Some(likes) = number(entry, "/likes").filter(|n| *n > 0) {
            contents.push(format!("Likes: {likes}"));
        }
        if let Some(downloads) = number(entry, "/downloads").filter(|n| *n > 0) {
            contents.push(format!("Downloads: {}", thousands(downloads)));
        }
        let tags = strings(entry, "/tags");
        if !tags.is_empty() {
            contents.push(format!("Tags: {}", tags.join(", ")));
        }
        let description = string(entry, "/description");
        if !description.is_empty() {
            contents.push(format!("Description: {description}"));
        }
        let content = html_to_text(&contents.join(" | "));
        let mut result = SearchResult::new(url, id, content);
        result.published_date = iso_date(&string(entry, "/createdAt"));
        results.push(result);
    }
    Ok(results)
}

/// A number with `,` between the thousands (Python's `{:,}`).
fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

// ollama

pub(super) fn ollama_request(ctx: &SearchContext) -> Request {
    let args = [("q", ctx.query.clone())];
    Request::get(format!("https://ollama.com/search?{}", urlencode(&args)))
}

pub(super) fn ollama(body: &str) -> Vec<SearchResult> {
    let package_html = xpath::parse_html(body);
    let root = xpath::html_element(package_html.as_document());
    let mut results = Vec::new();
    // upstream's expressions (`//li[@x-test-model]`) no longer match the page
    for item in select(root, "//ul[@role='list']/li[a]") {
        let url = absolute("https://ollama.com", &select_first(item, "./a/@href"));
        let mut result =
            SearchResult::new(url, select_text(item, ".//h2"), select_text(item, ".//p"));
        let updated = select_first(item, ".//span[starts-with(@title, 'Updated ')]/@title");
        let updated = updated.trim_start_matches("Updated ");
        result.published_date = parse_date(updated, "%B %d, %Y");
        results.push(result);
    }
    results
}

// microsoft learn

pub(super) fn microsoft_learn_request(ctx: &SearchContext) -> Request {
    const PAGE_SIZE: usize = 10;
    let locale = match ctx.searxng_locale() {
        "all" => "en-us".to_string(),
        locale => locale.to_lowercase(),
    };
    let args = [
        ("search", ctx.query.clone()),
        ("locale", locale),
        ("scoringprofile", "semantic-answers".to_string()),
        ("facet", "category".to_string()),
        ("facet", "products".to_string()),
        ("facet", "tags".to_string()),
        ("$top", PAGE_SIZE.to_string()),
        ("$skip", ((ctx.pageno.max(1) - 1) * PAGE_SIZE).to_string()),
        ("expandScope", "true".to_string()),
        ("includeQuestion", "false".to_string()),
        ("applyOperator", "false".to_string()),
        ("partnerId", "LearnSite".to_string()),
    ];
    let url = "https://learn.microsoft.com/api/search";
    Request::get(format!("{url}?{}", urlencode(&args)))
}

pub(super) fn microsoft_learn(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let items = array(&answer, "/results").iter();
    let results = items.map(|item| {
        let content = string(item, "/description");
        SearchResult::new(string(item, "/url"), string(item, "/title"), content)
    });
    Ok(results.collect())
}

// national vulnerability database

pub(super) fn nvd_request(ctx: &SearchContext) -> Request {
    const PAGE_SIZE: usize = 10;
    let args = [
        ("resultType", "records".to_string()),
        ("keyword", ctx.query.clone()),
        ("rowCount", PAGE_SIZE.to_string()),
        ("offset", ((ctx.pageno.max(1) - 1) * PAGE_SIZE).to_string()),
    ];
    let url = "https://nvd.nist.gov/extensions/nudp/services/json/nvd/cve/search/results";
    let mut request = Request::get(format!("{url}?{}", urlencode(&args)));
    let referer = "https://nvd.nist.gov/vuln/search".to_string();
    request.headers.push(("Referer", referer));
    request
}

pub(super) fn nvd(body: &str) -> EngineResult<Vec<SearchResult>> {
    let answer = json(body)?;
    let mut results = Vec::new();
    for item in array(&answer, "/response/0/grid/vulnerabilities") {
        let cve = &item["cve"];
        let id = string(cve, "/id");
        let url = format!("https://nvd.nist.gov/vuln/detail/{id}");
        let content = string(cve, "/descriptions/0/value");
        let mut result = SearchResult::new(url, id, content);
        result.published_date = iso_date(&string(cve, "/published"));
        let cvss = cve.pointer("/metrics/cvssMetricV31/0/cvssData");
        let severity = cvss.map(|cvss| string(cvss, "/baseSeverity"));
        let score = cvss.map(|cvss| string(cvss, "/baseScore"));
        if let (Some(severity), Some(score)) = (severity, score) {
            if !severity.is_empty() && !score.is_empty() {
                let metadata = vec![
                    ("severity".to_string(), severity),
                    ("cvss score".to_string(), score),
                ];
                result.metadata = Some(metadata);
            }
        }
        results.push(result);
    }
    Ok(results)
}
