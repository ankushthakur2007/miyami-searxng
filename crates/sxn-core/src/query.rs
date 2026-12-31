//! Raw text query parsing (upstream `searx/query.py`).
//!
//! Supports the upstream syntax:
//!
//! * `!engine` / `!shortcut`  – force an engine
//! * `!category`              – force a whole category
//! * `!!bang`                 – external bang (redirect to another site)
//! * `!!`                     – "feeling lucky" (redirect to first result)
//! * `:lang` / `:lang-COUNTRY` / `:english` / `:new_zealand` – force the
//!   search language
//! * `<3` / `<850`            – force the timeout (seconds / milliseconds)
//!
//! The last part of the query (unless the query ends with a space) gets
//! autocomplete suggestions: engines, categories and shortcuts for `!`,
//! external bangs for `!!`, languages for `:` and timeouts for `<`.

use once_cell::sync::Lazy;

use crate::model::EngineRef;

/// Lookup service used while parsing bangs.
pub trait BangContext {
    /// Resolve an engine shortcut (`ddg` -> `duckduckgo`).
    fn resolve_shortcut(&self, shortcut: &str) -> Option<String>;
    /// Is there an engine with this name?
    fn has_engine(&self, name: &str) -> bool;
    /// All known category names.
    fn categories(&self) -> &[String];
    /// All engines belonging to a category.
    fn category_engines(&self, category: &str) -> Vec<EngineRef>;
    /// Is this an external bang (`!!gh`)?
    fn is_external_bang(&self, bang: &str) -> bool;
    /// The external bangs that start with `bang`, the most used first.
    fn external_bang_autocomplete(&self, bang: &str) -> Vec<String>;
    /// All engine names (for the autocompletion of `!`).
    fn engine_names(&self) -> Vec<String>;
    /// All engine shortcuts (for the autocompletion of `!`).
    fn shortcuts(&self) -> Vec<String>;
}

/// Upstream `searx/sxng_locales.py`, lowercased: id, name, country, English name.
static LOCALES: Lazy<Vec<[String; 4]>> = Lazy::new(|| {
    include_str!("../data/sxng_locales.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t').map(str::to_lowercase);
            Some([
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            ])
        })
        .collect()
});

/// Parsed representation of the raw query.
#[derive(Debug, Clone, Default)]
pub struct RawTextQuery {
    /// Cleaned query (without the bang/timeout/language parts).
    pub query: String,
    /// Full query including the special parts.
    pub full_query: String,
    /// Engines explicitly requested by the user.
    pub enginerefs: Vec<EngineRef>,
    /// Languages requested by the user (last one wins).
    pub languages: Vec<String>,
    /// Timeout in seconds.
    pub timeout_limit: Option<f64>,
    /// External bang (`!!gh`).
    pub external_bang: Option<String>,
    /// Redirect to the first result (`!!`).
    pub redirect_to_first_result: bool,
    /// The query contained at least one bang.
    pub specific: bool,
    /// Autocomplete suggestions for the last part.
    pub autocomplete_list: Vec<String>,
    /// The special parts (bangs, language, timeout) of the raw query.
    pub special_parts: Vec<String>,
    /// The other parts (the words of the query).
    pub user_parts: Vec<String>,
    /// The last part: is it special, its index in its list.
    autocomplete_location: Option<(bool, usize)>,
}

impl RawTextQuery {
    /// Parse a raw query string.
    pub fn parse(raw: &str, ctx: &dyn BangContext) -> Self {
        let mut out = Self::default();
        let words: Vec<&str> = raw.split_whitespace().collect();
        // upstream splits on `(\s+)`: a trailing space ends the last part
        let complete_last = !raw.ends_with(char::is_whitespace);
        for (index, part) in words.iter().enumerate() {
            let autocomplete = complete_last && index + 1 == words.len();
            let special = out.parse_part(part, ctx, autocomplete);
            let list = if special {
                &mut out.special_parts
            } else {
                &mut out.user_parts
            };
            list.push(part.to_string());
            out.autocomplete_location = Some((special, list.len() - 1));
        }
        out.query = out.user_parts.join(" ");
        out.full_query = out.full_query_with(&out.query);
        out
    }

    /// The special parts of the query followed by `query` (upstream
    /// `changeQuery(query).getFullQuery()`).
    pub fn full_query_with(&self, query: &str) -> String {
        let query: Vec<&str> = query.split_whitespace().collect();
        format!("{} {}", self.special_parts.join(" "), query.join(" "))
            .trim()
            .to_string()
    }

    /// The full query with its last part replaced by `text` (upstream
    /// `get_autocomplete_full_query`).
    pub fn autocomplete_full_query(&self, text: &str) -> String {
        let (mut special, mut user) = (self.special_parts.clone(), self.user_parts.clone());
        match self.autocomplete_location {
            Some((true, index)) => special[index] = text.to_string(),
            Some((false, index)) => user[index] = text.to_string(),
            None => user.push(text.to_string()),
        }
        format!("{} {}", special.join(" "), user.join(" "))
            .trim()
            .to_string()
    }

    fn add_autocomplete(&mut self, value: String) {
        if !self.autocomplete_list.contains(&value) {
            self.autocomplete_list.push(value);
        }
    }

    /// Parse one part; `true` if it is special (upstream `PARSER_CLASSES`).
    fn parse_part(&mut self, part: &str, ctx: &dyn BangContext, autocomplete: bool) -> bool {
        if let Some(value) = part.strip_prefix('<') {
            return self.parse_timeout(value, autocomplete);
        }
        if let Some(value) = part.strip_prefix(':') {
            return self.parse_language(value, autocomplete);
        }
        if let Some(value) = part.strip_prefix("!!").filter(|value| !value.is_empty()) {
            return self.parse_external_bang(value, ctx, autocomplete);
        }
        if part == "!!" {
            self.redirect_to_first_result = true;
            return true;
        }
        if let Some(value) = part.strip_prefix('!') {
            return self.parse_bang(value, ctx, autocomplete);
        }
        false
    }

    fn parse_timeout(&mut self, value: &str, autocomplete: bool) -> bool {
        if value.is_empty() {
            if autocomplete {
                for suggestion in ["<3", "<850"] {
                    self.add_autocomplete(suggestion.to_string());
                }
            }
            return false;
        }
        if !value.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        let Ok(raw) = value.parse::<u64>() else {
            return false;
        };
        // below 100 the unit is the second, else the millisecond
        self.timeout_limit = Some(if raw < 100 {
            raw as f64
        } else {
            raw as f64 / 1000.0
        });
        true
    }

    fn parse_language(&mut self, raw: &str, autocomplete: bool) -> bool {
        let value = raw.to_lowercase().replace('_', "-");
        let found = !value.is_empty() && self.find_language(&value);
        if autocomplete && !found {
            self.language_autocomplete(&value);
        }
        found
    }

    /// Upstream `LanguageParser._parse`: a locale id, a language name in its
    /// own language or in English, a country, or any valid language code.
    fn find_language(&mut self, value: &str) -> bool {
        let mut found = false;
        let country_value = value.replace('-', " ");
        for [id, name, country, english] in LOCALES.iter() {
            if (value == id || value == name || value == english || country_value == *country)
                && !self.languages.iter().any(|language| language == value)
            {
                found = true;
                self.languages.push(region_upper(id));
                // the first match is not necessarily the best one
                if value == id {
                    break;
                }
            }
        }
        // a valid, yet not selectable language
        if is_valid_language_code(value) || value == "auto" {
            let value = region_upper(value);
            if !self.languages.contains(&value) {
                self.languages.push(value);
                found = true;
            }
        }
        found
    }

    fn language_autocomplete(&mut self, value: &str) {
        if value.is_empty() {
            // miyami offers every locale (upstream: `search.languages` has
            // ten or more), so these are examples
            for example in [":en", ":en_us", ":english", ":united_kingdom"] {
                self.autocomplete_list.push(example.to_string());
            }
            return;
        }
        let country_value = value.replace('-', " ");
        for [id, name, country, english] in LOCALES.iter() {
            if id.starts_with(value) {
                if value.chars().count() <= 2 {
                    let language = id.split('-').next().unwrap_or_default();
                    self.add_autocomplete(format!(":{language}"));
                } else {
                    self.add_autocomplete(format!(":{id}"));
                }
            }
            if name.starts_with(value) || english.starts_with(value) {
                self.add_autocomplete(format!(":{name}"));
            }
            if country.starts_with(&country_value) {
                self.add_autocomplete(format!(":{}", country.replace(' ', "_")));
            }
        }
    }

    fn parse_external_bang(
        &mut self,
        raw: &str,
        ctx: &dyn BangContext,
        autocomplete: bool,
    ) -> bool {
        let value = raw.to_lowercase();
        let found = ctx.is_external_bang(&value);
        if autocomplete {
            let mut suggestions = ctx.external_bang_autocomplete(&value);
            if suggestions.is_empty() {
                suggestions = vec!["g".into(), "ddg".into(), "bing".into()];
            }
            for bang in suggestions {
                self.add_autocomplete(format!("!!{bang}"));
            }
        }
        if found {
            self.external_bang = Some(value);
        }
        found
    }

    fn parse_bang(&mut self, raw: &str, ctx: &dyn BangContext, autocomplete: bool) -> bool {
        let value = raw.replace(['-', '_'], " ").to_lowercase();
        let found = !value.is_empty() && self.apply_bang(&value, ctx);
        if found {
            self.specific = true;
        }
        if autocomplete {
            self.bang_autocomplete(&value, ctx);
        }
        found
    }

    /// An engine shortcut, an engine name or a category.
    fn apply_bang(&mut self, value: &str, ctx: &dyn BangContext) -> bool {
        let name = ctx
            .resolve_shortcut(value)
            .unwrap_or_else(|| value.to_string());
        if ctx.has_engine(&name) {
            self.enginerefs.push(EngineRef::new(name, "none"));
            return true;
        }
        if ctx.categories().contains(&name) {
            self.enginerefs.extend(ctx.category_engines(&name));
            return true;
        }
        false
    }

    fn bang_autocomplete(&mut self, value: &str, ctx: &dyn BangContext) {
        if value.is_empty() {
            // shortcut: upstream leaves out the examples the user disabled
            for example in ["images", "wikipedia", "osm"] {
                self.add_autocomplete(format!("!{example}"));
            }
            return;
        }
        for category in ctx.categories() {
            if category.starts_with(value) {
                self.add_autocomplete(format!("!{}", category.replace(' ', "_")));
            }
        }
        for engine in ctx.engine_names() {
            if engine.starts_with(value) {
                self.add_autocomplete(format!("!{}", engine.replace(' ', "_")));
            }
        }
        for shortcut in ctx.shortcuts() {
            if shortcut.starts_with(value) {
                self.add_autocomplete(format!("!{shortcut}"));
            }
        }
    }
}

/// `en-us` -> `en-US` (an id with one region part).
fn region_upper(value: &str) -> String {
    match value.split('-').collect::<Vec<_>>()[..] {
        [language, region] => format!("{}-{}", language.to_lowercase(), region.to_uppercase()),
        _ => value.to_string(),
    }
}

/// Upstream `VALID_LANGUAGE_CODE`: `^[a-z]{2,3}(-[a-zA-Z]{2})?$`.
fn is_valid_language_code(value: &str) -> bool {
    let (language, region) = match value.split_once('-') {
        Some((language, region)) => (language, Some(region)),
        None => (value, None),
    };
    (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|region| {
            region.len() == 2 && region.bytes().all(|b| b.is_ascii_alphabetic())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ctx {
        categories: Vec<String>,
    }

    impl Ctx {
        fn new() -> Self {
            Self {
                categories: vec!["general".into(), "images".into()],
            }
        }
    }

    impl BangContext for Ctx {
        fn resolve_shortcut(&self, shortcut: &str) -> Option<String> {
            match shortcut {
                "ddg" => Some("duckduckgo".into()),
                "g" => Some("google".into()),
                "gd" => Some("dummy engine".into()),
                _ => None,
            }
        }
        fn has_engine(&self, name: &str) -> bool {
            self.engine_names().iter().any(|engine| engine == name)
        }
        fn categories(&self) -> &[String] {
            &self.categories
        }
        fn category_engines(&self, category: &str) -> Vec<EngineRef> {
            match category {
                "images" => vec![EngineRef::new("google images", "images")],
                _ => vec![EngineRef::new("duckduckgo", "general")],
            }
        }
        fn is_external_bang(&self, name: &str) -> bool {
            matches!(name, "gh" | "dd")
        }
        fn external_bang_autocomplete(&self, name: &str) -> Vec<String> {
            ["dd", "ddg", "ddgi"]
                .into_iter()
                .filter(|bang| bang.starts_with(name) && *bang != name)
                .map(str::to_string)
                .collect()
        }
        fn engine_names(&self) -> Vec<String> {
            [
                "dummy engine",
                "dummy private engine",
                "duckduckgo",
                "google",
                "wikipedia",
            ]
            .map(str::to_string)
            .to_vec()
        }
        fn shortcuts(&self) -> Vec<String> {
            ["ddg", "g", "gd"].map(str::to_string).to_vec()
        }
    }

    fn parse(raw: &str) -> RawTextQuery {
        RawTextQuery::parse(raw, &Ctx::new())
    }

    #[test]
    fn plain_query() {
        let q = parse("hello world");
        assert_eq!(q.query, "hello world");
        assert!(q.enginerefs.is_empty());
        assert!(q.autocomplete_list.is_empty());
    }

    #[test]
    fn engine_bang() {
        let q = parse("!ddg rust");
        assert_eq!(q.query, "rust");
        assert_eq!(q.enginerefs.len(), 1);
        assert_eq!(q.enginerefs[0].name, "duckduckgo");
        assert!(q.specific);
    }

    #[test]
    fn bangs_anywhere_in_the_query() {
        for bang in ["!dummy_engine", "!gd", "!general"] {
            let q = parse(&format!("the query {bang}"));
            assert_eq!(q.full_query, format!("{bang} the query"));
            assert_eq!(q.special_parts, [bang]);
            assert!(q.specific, "{bang}");
        }
        assert_eq!(
            parse("the query !bang_not_found").full_query,
            "the query !bang_not_found"
        );
    }

    #[test]
    fn category_bang() {
        let q = parse("!images cats");
        assert_eq!(q.enginerefs.len(), 1);
        assert_eq!(q.enginerefs[0].category, "images");
    }

    #[test]
    fn language_and_timeout() {
        let q = parse("<3 :en-US rust");
        assert_eq!(q.timeout_limit, Some(3.0));
        assert_eq!(q.languages, vec!["en-US".to_string()]);
        assert_eq!(q.query, "rust");
        assert_eq!(parse("<350 x").timeout_limit, Some(0.35));
        assert_eq!(parse("<xxx x").query, "<xxx x");
    }

    #[test]
    fn languages_by_code_name_and_country() {
        assert_eq!(parse(":es-ES q").languages, ["es-ES"]);
        assert!(parse(":english q").languages.contains(&"en".to_string()));
        assert_eq!(parse(":all q").languages, ["all"]);
        assert_eq!(parse(":auto q").languages, ["auto"]);
        assert_eq!(parse(":united_kingdom q").languages, ["en-GB"]);
        let q = parse(":not_a_language the query");
        assert!(q.languages.is_empty());
        assert_eq!(q.query, ":not_a_language the query");
        assert_eq!(parse("the : query").full_query, "the : query");
    }

    #[test]
    fn feeling_lucky() {
        let q = parse("!! rust");
        assert!(q.redirect_to_first_result);
    }

    #[test]
    fn external_bangs() {
        let q = parse("!!gh the query");
        assert_eq!(q.external_bang.as_deref(), Some("gh"));
        assert_eq!(q.full_query, "!!gh the query");
        assert!(!q.specific);
        assert_eq!(parse("!!notfoundbang x").external_bang, None);
    }

    #[test]
    fn autocomplete_of_external_bangs() {
        let q = parse("the query !!dd");
        assert_eq!(q.full_query, "!!dd the query");
        assert_eq!(q.autocomplete_list, ["!!ddg", "!!ddgi"]);
        assert_eq!(q.autocomplete_full_query("!!ddg"), "!!ddg the query");
        // nothing starts with it: the examples
        assert_eq!(parse("!!zz").autocomplete_list, ["!!g", "!!ddg", "!!bing"]);
    }

    #[test]
    fn autocomplete_of_bangs() {
        assert_eq!(
            parse("the query !dum").autocomplete_list,
            ["!dummy_engine", "!dummy_private_engine"]
        );
        // only the last part is completed
        let q = parse("!dum the query");
        assert!(q.autocomplete_list.is_empty());
        assert_eq!(q.query, "!dum the query");
        assert_eq!(
            parse("the query !").autocomplete_list,
            ["!images", "!wikipedia", "!osm"]
        );
        // categories, engines, then shortcuts
        assert_eq!(
            parse("!g").autocomplete_list,
            ["!general", "!google", "!g", "!gd"]
        );
        // a trailing space ends the completion
        assert!(parse("!g ").autocomplete_list.is_empty());
    }

    #[test]
    fn autocomplete_of_languages_and_timeouts() {
        assert_eq!(
            parse("the query :").autocomplete_list,
            [":en", ":en_us", ":english", ":united_kingdom"]
        );
        assert_eq!(parse(":englis").autocomplete_list, [":english"]);
        assert_eq!(parse(":deutschla").autocomplete_list, [":deutschland"]);
        assert_eq!(parse(":new_zea").autocomplete_list, [":new_zealand"]);
        assert_eq!(
            parse(":zh-").autocomplete_list,
            [":zh-cn", ":zh-hk", ":zh-tw"]
        );
        let q = parse("the query <");
        assert_eq!(q.autocomplete_list, ["<3", "<850"]);
        assert_eq!(q.full_query, "the query <");
        assert_eq!(q.autocomplete_full_query("<3"), "the query <3");
    }

    #[test]
    fn a_suggestion_keeps_the_special_parts() {
        let q = parse(":de !ddg rust lan");
        assert_eq!(
            q.full_query_with("rust  language"),
            ":de !ddg rust language"
        );
    }
}
