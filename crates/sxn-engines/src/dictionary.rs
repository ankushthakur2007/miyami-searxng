//! The dictionaries and translators (upstream `online_dictionary` processor
//! with the engines lingva, dictzone, translated (MyMemory), libretranslate,
//! mozhi and deepl) and the dictionary engine wordnik.
//!
//! A dictionary engine only answers `<from>-<to> <text>` (`en-de house`,
//! `english-german house`); the answer is a translations answer.

use std::time::Duration;

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use scraper::ElementRef;
use serde::Deserialize;
use serde_json::{json, Value};
use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Answer, AnswerKind, Translation};
use sxn_core::settings::EngineSettings;
use sxn_core::util::{encode_query, html_to_text};

use crate::general::Base;
use crate::html;

/// A language of a dictionary query (upstream `FromToType`).
#[derive(Debug, Clone, PartialEq)]
pub struct Lang {
    /// `en`
    pub code: String,
    /// `english`
    pub name: String,
}

/// A dictionary query (upstream `DictParams`).
#[derive(Debug, Clone, PartialEq)]
pub struct DictQuery {
    pub from: Lang,
    pub to: Lang,
    /// The text without the languages.
    pub query: String,
}

/// SearXNG's languages (upstream `sxng_locales`: tag, native and English name).
static LANGUAGES: Lazy<Vec<(&'static str, &'static str, &'static str)>> = Lazy::new(|| {
    let locales = sxn_core::preferences::SXNG_LOCALES.iter();
    locales
        .map(|[tag, native, _, english]| (*tag, *native, *english))
        .collect()
});

impl Lang {
    /// upstream `_get_lang_descr`: a code of two letters or the native or
    /// English name of a language.  The code is the language of the tag
    /// (upstream cuts the tag to two letters: `fil` would be `fi`).
    pub fn find(lang: &str) -> Option<Self> {
        let lang = lang.to_lowercase();
        let found = if lang.len() == 2 {
            LANGUAGES
                .iter()
                .find(|(tag, _, _)| tag.split('-').next() == Some(lang.as_str()))
        } else {
            LANGUAGES.iter().find(|(_, native, english)| {
                native.to_lowercase() == lang || english.to_lowercase() == lang
            })
        }?;
        Some(Self {
            code: found.0.split('-').next()?.to_string(),
            name: found.2.to_lowercase(),
        })
    }
}

impl DictQuery {
    /// upstream `OnlineDictionaryProcessor.get_params`
    pub fn parse(query: &str) -> Option<Self> {
        static SYNTAX: Lazy<Regex> =
            Lazy::new(|| Regex::new(r"(?i)^.*?([a-z]+)-([a-z]+) (.+)$").unwrap());
        let found = SYNTAX.captures(query)?;
        Some(Self {
            from: Lang::find(&found[1])?,
            to: Lang::find(&found[2])?,
            query: found[3].to_string(),
        })
    }

    /// `en-de `: the prefix of the suggestions.
    fn prefix(&self) -> String {
        format!("{}-{} ", self.from.code, self.to.code)
    }
}

/// A request: the URL, a JSON body (POST), a form (POST); neither: GET.
type Request = (String, Option<Value>, Vec<(String, String)>);

/// The translator behind a dictionary engine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Translator {
    Lingva,
    Dictzone,
    MyMemory,
    LibreTranslate,
    Mozhi,
    DeepL,
}

/// A dictionary engine (`engine_type: online_dictionary`).
pub struct Dictionary {
    base: Base,
    translator: Translator,
}

/// A translations answer.
fn translations(engine: &str, items: Vec<Translation>, url: Option<String>) -> EngineResponse {
    if items.is_empty() {
        return EngineResponse::default();
    }
    EngineResponse {
        answers: vec![Answer {
            url,
            engine: engine.to_string(),
            kind: AnswerKind::Translations {
                translations: items,
            },
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn item(text: impl Into<String>) -> Translation {
    Translation {
        text: text.into(),
        ..Default::default()
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> EngineResult<T> {
    serde_json::from_str(body).map_err(|error| EngineError::Parse(error.to_string()))
}

impl Dictionary {
    pub fn new(settings: EngineSettings, translator: Translator) -> Self {
        Self {
            base: Base::new(settings),
            translator,
        }
    }

    /// The base URL of the settings (the first mirror) or the default.
    fn base_url(&self, default: &str) -> String {
        let settings = &self.base.settings;
        let url = settings.base_url.clone().or_else(|| {
            let url = settings.extra.get("url").and_then(|url| url.as_str());
            url.map(str::to_string)
        });
        url.unwrap_or_else(|| default.to_string())
            .trim_end_matches('/')
            .to_string()
    }

    fn api_key(&self) -> Option<&str> {
        let key = self.base.settings.api_key.as_deref();
        key.filter(|key| !key.is_empty())
    }

    /// The request of the translator: method, URL, body.  None: no request
    /// (libretranslate.com without a key, deepl without a key).
    fn request(&self, query: &DictQuery) -> Option<Request> {
        let (from, to, text) = (&query.from.code, &query.to.code, &query.query);
        Some(match self.translator {
            Translator::Lingva => {
                let base = self.base_url("https://lingva.ml");
                let url = format!("{base}/api/v1/{from}/{to}/{}", encode_query(text));
                (url, None, Vec::new())
            }
            Translator::Dictzone => {
                let url = format!(
                    "https://dictzone.com/{}-{}-dictionary/{}",
                    query.from.name,
                    query.to.name,
                    encode_query(text)
                );
                (url, None, Vec::new())
            }
            Translator::MyMemory => {
                let mut url = format!(
                    "https://api.mymemory.translated.net/get?q={}&langpair={}",
                    encode_query(text),
                    encode_query(&format!("{from}|{to}"))
                );
                if let Some(key) = self.api_key() {
                    url.push_str(&format!("&key={}", encode_query(key)));
                }
                (url, None, Vec::new())
            }
            Translator::LibreTranslate => {
                let base = self.base_url("https://libretranslate.com");
                // upstream appends `/translate` to a base URL that already ends with it
                let base = base.trim_end_matches("/translate");
                if base.starts_with("https://libretranslate.com") && self.api_key().is_none() {
                    return None;
                }
                let mut body = json!({"q": text, "source": from, "target": to, "alternatives": 3});
                if let Some(key) = self.api_key() {
                    body["api_key"] = key.into();
                }
                (format!("{base}/translate"), Some(body), Vec::new())
            }
            Translator::Mozhi => {
                let base = self.base_url("https://mozhi.aryak.me");
                let engine = self.base.settings.extra.get("mozhi_engine");
                let engine = engine
                    .and_then(|engine| engine.as_str())
                    .unwrap_or("google");
                let url = format!(
                    "{base}/api/translate?from={from}&to={to}&text={}&engine={}",
                    encode_query(text),
                    encode_query(engine)
                );
                (url, None, Vec::new())
            }
            Translator::DeepL => {
                let form = vec![
                    ("auth_key".to_string(), self.api_key()?.to_string()),
                    ("text".to_string(), text.clone()),
                    ("target_lang".to_string(), to.clone()),
                ];
                let url = "https://api-free.deepl.com/v2/translate".to_string();
                (url, None, form)
            }
        })
    }

    /// The answer of the translator for a response.
    pub fn parse(
        &self,
        body: &str,
        query: &DictQuery,
        url: &str,
        locale: &str,
    ) -> EngineResult<EngineResponse> {
        let name = self.base.name();
        match self.translator {
            Translator::Lingva => {
                parse_lingva(name, body, query, &self.base_url("https://lingva.ml"))
            }
            Translator::Dictzone => Ok(translations(name, parse_dictzone(body), Some(url.into()))),
            Translator::MyMemory => parse_mymemory(name, body, query, locale),
            Translator::LibreTranslate => {
                #[derive(Deserialize)]
                struct Libre {
                    #[serde(default, rename = "translatedText")]
                    text: String,
                    #[serde(default)]
                    alternatives: Vec<String>,
                }
                let libre: Libre = parse_json(body)?;
                if libre.text.is_empty() {
                    return Ok(EngineResponse::default());
                }
                let mut translation = item(libre.text);
                translation.examples = libre.alternatives;
                Ok(translations(name, vec![translation], None))
            }
            Translator::Mozhi => parse_mozhi(name, body, url),
            Translator::DeepL => {
                #[derive(Deserialize)]
                struct DeepL {
                    #[serde(default)]
                    translations: Vec<Text>,
                }
                #[derive(Deserialize)]
                struct Text {
                    text: String,
                }
                let deepl: DeepL = parse_json(body)?;
                let items = deepl
                    .translations
                    .into_iter()
                    .map(|t| item(t.text))
                    .collect();
                Ok(translations(name, items, None))
            }
        }
    }
}

#[async_trait]
impl Engine for Dictionary {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        match self.translator {
            Translator::Lingva => "lingva",
            Translator::Dictzone => "dictzone",
            Translator::MyMemory => "translated",
            Translator::LibreTranslate => "libretranslate",
            Translator::Mozhi => "mozhi",
            Translator::DeepL => "deepl",
        }
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }
    fn accepts_query(&self, query: &str) -> bool {
        DictQuery::parse(query).is_some()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let Some(query) = DictQuery::parse(&ctx.query) else {
            return Ok(EngineResponse::default());
        };
        let Some((url, json_body, form)) = self.request(&query) else {
            return Ok(EngineResponse::default());
        };
        let body = if let Some(json_body) = json_body {
            let value: Value = ctx.http.post_json(&url, &json_body, &[]).await?;
            value.to_string()
        } else if !form.is_empty() {
            let form: Vec<(&str, &str)> =
                form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            ctx.http.post_form(&url, &form, &[]).await?
        } else {
            ctx.http.get_text(&url).await?
        };
        let mut response = self.parse(&body, &query, &url, ctx.searxng_locale())?;
        if self.translator == Translator::Dictzone {
            // the "autotranslate" of dictzone (its page loads it with JS); it
            // only works sometimes, so it gets one second (upstream)
            let auto = format!(
                "https://dictzone.com/trans/{}/{}_{}",
                encode_query(&query.query),
                query.from.code,
                query.to.code
            );
            let fetched = tokio::time::timeout(Duration::from_secs(1), ctx.http.get_text(&auto));
            if let Ok(Ok(text)) = fetched.await {
                let text = text.trim();
                if response.answers.is_empty() && !text.is_empty() {
                    response = translations(self.base.name(), vec![item(text)], Some(url));
                } else if let Some(AnswerKind::Translations {
                    translations: items,
                }) = response.answers.first_mut().map(|answer| &mut answer.kind)
                {
                    if !text.is_empty() {
                        items.insert(0, item(text));
                    }
                }
            }
        }
        Ok(response)
    }
}

/// upstream `lingva.response`
fn parse_lingva(
    engine: &str,
    body: &str,
    query: &DictQuery,
    base: &str,
) -> EngineResult<EngineResponse> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Lingva {
        translation: String,
        info: Option<Info>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Info {
        typo: Option<String>,
        definitions: Vec<Group<Definition>>,
        #[serde(rename = "extraTranslations")]
        extra_translations: Vec<Group<Word>>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Group<T> {
        list: Vec<T>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Definition {
        definition: String,
        example: String,
        synonyms: Vec<String>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Word {
        word: String,
        meanings: Vec<String>,
    }

    let lingva: Lingva = parse_json(body)?;
    if lingva.translation.is_empty() {
        return Ok(EngineResponse::default());
    }
    let prefix = query.prefix();
    let mut suggestions = Vec::new();
    let mut items = Vec::new();
    if let Some(info) = lingva.info {
        suggestions.extend(info.typo.map(|typo| format!("{prefix}{typo}")));
        for definition in info.definitions.into_iter().flat_map(|group| group.list) {
            let synonyms = definition.synonyms.iter();
            suggestions.extend(synonyms.map(|synonym| format!("{prefix}{synonym}")));
            items.push(Translation {
                text: lingva.translation.clone(),
                definitions: Some(definition.definition)
                    .into_iter()
                    .filter(|d| !d.is_empty())
                    .collect(),
                examples: Some(definition.example)
                    .into_iter()
                    .filter(|e| !e.is_empty())
                    .collect(),
                synonyms: definition.synonyms,
                ..Default::default()
            });
        }
        for word in info
            .extra_translations
            .into_iter()
            .flat_map(|group| group.list)
        {
            items.push(Translation {
                text: word.word,
                definitions: word.meanings,
                ..Default::default()
            });
        }
    }
    if items.is_empty() {
        items.push(item(lingva.translation));
    }
    let url = format!(
        "{base}/{}/{}/{}",
        query.from.code,
        query.to.code,
        encode_query(&query.query)
    );
    let mut response = translations(engine, items, Some(url));
    response.suggestions = suggestions;
    Ok(response)
}

/// The text of an element without its children `i`, `span` and `button`
/// (upstream `_clean_up_node`).
fn clean_text(element: &ElementRef<'_>) -> String {
    let mut text = String::new();
    for child in element.children() {
        if let Some(child) = ElementRef::wrap(child) {
            if !matches!(child.value().name(), "i" | "span" | "button") {
                text.push_str(&child.text().collect::<String>());
            }
        } else if let Some(value) = child.value().as_text() {
            text.push_str(value);
        }
        text.push(' ');
    }
    html_to_text(&text)
}

/// upstream `dictzone.response` (without the autotranslate)
pub fn parse_dictzone(body: &str) -> Vec<Translation> {
    let document = html::parse(body);
    let mut items = Vec::new();
    for row in html::select_all(&document, "table#r tr") {
        let cells: Vec<ElementRef<'_>> = row
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|cell| cell.value().name() == "td")
            .collect();
        let [from, to] = cells.as_slice() else {
            continue;
        };
        let mut text = clean_text(from);
        let mut synonyms = Vec::new();
        for (index, paragraph) in html::select_all_in(to, "p").iter().enumerate() {
            let sample = html::select_all_in(paragraph, "i.smpl");
            let sample: Vec<String> = sample.iter().map(html::text).collect();
            let mut line = clean_text(paragraph);
            if !sample.is_empty() {
                line.push_str(&format!(" // {}", sample.join(" ")));
            }
            if index == 0 {
                text.push_str(&format!(" : {line}"));
            } else {
                synonyms.push(line);
            }
        }
        items.push(Translation {
            text,
            synonyms,
            ..Default::default()
        });
    }
    items
}

/// upstream `translated.response` (MyMemory)
fn parse_mymemory(
    engine: &str,
    body: &str,
    query: &DictQuery,
    locale: &str,
) -> EngineResult<EngineResponse> {
    #[derive(Deserialize)]
    struct MyMemory {
        #[serde(rename = "responseData")]
        data: Data,
        #[serde(default)]
        matches: Vec<Match>,
    }
    #[derive(Deserialize)]
    struct Data {
        #[serde(rename = "translatedText")]
        text: String,
    }
    #[derive(Deserialize)]
    struct Match {
        #[serde(default)]
        segment: String,
        #[serde(default)]
        translation: String,
    }
    let memory: MyMemory = parse_json(body)?;
    let text = html_to_text(&memory.data.text);
    let mut examples: Vec<String> = Vec::new();
    for found in &memory.matches {
        let translation = html_to_text(&found.translation);
        let example = format!("{} : {translation}", html_to_text(&found.segment));
        if translation != text && !examples.contains(&example) {
            examples.push(example);
        }
    }
    let url = format!(
        "https://mymemory.translated.net/search.php?q={}&lang={}&sl={}&tl={}",
        encode_query(&query.query),
        encode_query(locale),
        query.from.code,
        query.to.code
    );
    let translation = Translation {
        text,
        examples,
        ..Default::default()
    };
    Ok(translations(engine, vec![translation], Some(url)))
}

/// upstream `mozhi.response`
fn parse_mozhi(engine: &str, body: &str, url: &str) -> EngineResult<EngineResponse> {
    #[derive(Deserialize)]
    struct Mozhi {
        #[serde(rename = "translated-text")]
        text: String,
        #[serde(default)]
        target_transliteration: String,
        #[serde(default)]
        word_choices: Option<Vec<Choice>>,
        #[serde(default)]
        source_synonyms: Option<Vec<String>>,
    }
    #[derive(Deserialize)]
    struct Choice {
        #[serde(default)]
        definition: String,
        #[serde(default)]
        examples_target: Vec<String>,
    }
    static UNSUPPORTED: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^Direction '.*' is not supported").unwrap());
    let mozhi: Mozhi = parse_json(body)?;
    let mut translation = item(mozhi.text);
    if !mozhi.target_transliteration.is_empty()
        && !UNSUPPORTED.is_match(&mozhi.target_transliteration)
    {
        translation.transliteration = mozhi.target_transliteration;
    }
    for choice in mozhi.word_choices.unwrap_or_default() {
        if !choice.definition.is_empty() {
            translation.definitions.push(choice.definition);
        }
        for example in choice.examples_target {
            let example = example.replace(['<', '>'], "");
            translation
                .examples
                .push(example.trim_start_matches(['-', ' ']).to_string());
        }
    }
    translation.synonyms = mozhi.source_synonyms.unwrap_or_default();
    // the instance without the API path
    let link = url::Url::parse(url).ok().map(|mut url| {
        url.set_path("");
        url.set_fragment(None);
        url.to_string()
    });
    Ok(translations(engine, vec![translation], link))
}

/// Wordnik: the definitions of a word (`categories: dictionaries`).
pub struct Wordnik {
    base: Base,
}

impl Wordnik {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }

    /// upstream `wordnik.response`: one answer per source.
    pub fn parse(&self, body: &str, url: &str) -> EngineResponse {
        let document = html::parse(body);
        let mut response = EngineResponse::default();
        for source in html::select_all(&document, "#define h3.source") {
            let list = source
                .next_siblings()
                .filter_map(ElementRef::wrap)
                .find(|sibling| sibling.value().name() == "ul");
            let mut translation = item("");
            let entries = list
                .iter()
                .flat_map(|list| list.children().filter_map(ElementRef::wrap));
            for entry in entries.filter(|entry| entry.value().name() == "li") {
                let abbr = html::first_text_in(&entry, "abbr").unwrap_or_default();
                let mut text = html::text(&entry);
                if !abbr.is_empty() {
                    text = text
                        .get(abbr.len()..)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                }
                if translation.text.is_empty() {
                    translation.text = text.clone();
                }
                translation.definitions.push(text);
            }
            let answer = translations(self.base.name(), vec![translation], Some(url.to_string()));
            response.answers.extend(answer.answers);
        }
        response
    }
}

#[async_trait]
impl Engine for Wordnik {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "wordnik"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let url = format!("https://www.wordnik.com/words/{}", encode_query(&ctx.query));
        let body = ctx.http.get_text(&url).await?;
        Ok(self.parse(&body, &url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_languages_are_found_like_upstream() {
        let lang = |code: &str, name: &str| Lang {
            code: code.into(),
            name: name.into(),
        };
        assert_eq!(Lang::find("uk"), Some(lang("uk", "ukrainian")));
        assert_eq!(Lang::find("EN"), Some(lang("en", "english")));
        assert_eq!(Lang::find("Español"), Some(lang("es", "spanish")));
        assert_eq!(Lang::find("spanish"), Some(lang("es", "spanish")));
        assert_eq!(Lang::find("filipino"), Some(lang("fil", "filipino")));
        assert_eq!(Lang::find("zz"), None);
    }

    #[test]
    fn the_query_is_parsed_like_upstream() {
        let query = DictQuery::parse("en-de good morning").unwrap();
        assert_eq!(
            (query.from.code.as_str(), query.to.code.as_str()),
            ("en", "de")
        );
        assert_eq!(query.query, "good morning");
        let query = DictQuery::parse("translate english-french house").unwrap();
        assert_eq!(
            (query.from.name.as_str(), query.to.code.as_str()),
            ("english", "fr")
        );
        assert_eq!(query.query, "house");
        for query in ["en-de", "house", "xx-yy house", "10 usd in eur"] {
            assert!(DictQuery::parse(query).is_none(), "{query}");
        }
    }

    #[test]
    fn the_engines_without_a_key_send_nothing() {
        let engine = |translator, base_url: Option<&str>, api_key: Option<&str>| {
            let settings = EngineSettings {
                name: "x".into(),
                base_url: base_url.map(str::to_string),
                api_key: api_key.map(str::to_string),
                ..Default::default()
            };
            let query = DictQuery::parse("en-de house").unwrap();
            Dictionary::new(settings, translator).request(&query)
        };
        let libre = Some("https://libretranslate.com/translate");
        assert!(engine(Translator::LibreTranslate, libre, None).is_none());
        let (url, body, _) = engine(Translator::LibreTranslate, libre, Some("k")).unwrap();
        assert_eq!(url, "https://libretranslate.com/translate");
        assert_eq!(body.unwrap()["api_key"], "k");
        let own = engine(
            Translator::LibreTranslate,
            Some("https://lt.example.org"),
            None,
        );
        assert_eq!(own.unwrap().0, "https://lt.example.org/translate");
        assert!(engine(Translator::DeepL, None, None).is_none());
        let (url, _, form) = engine(Translator::DeepL, None, Some("k")).unwrap();
        assert_eq!(url, "https://api-free.deepl.com/v2/translate");
        assert_eq!(form[2], ("target_lang".to_string(), "de".to_string()));
        let (url, _, _) = engine(Translator::Lingva, None, None).unwrap();
        assert_eq!(url, "https://lingva.ml/api/v1/en/de/house");
    }
}
