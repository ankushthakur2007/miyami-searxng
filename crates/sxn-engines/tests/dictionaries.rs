//! The currency converter and the dictionary engines on saved responses.
//!
//! currency_ddg.js, mymemory.json and wordnik.html are live captures; lingva
//! and dictzone may answer with a Cloudflare challenge and mozhi with
//! an error, libretranslate and deepl need a key: their fixtures follow the
//! documented responses.

use sxn_core::model::{AnswerKind, Translation};
use sxn_core::settings::{EngineSettings, Settings};
use sxn_engines::currency::{Conversion, Currency};
use sxn_engines::dictionary::{DictQuery, Dictionary, Translator, Wordnik};
use sxn_engines::EngineRegistry;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn settings(name: &str, engine: &str) -> EngineSettings {
    EngineSettings {
        name: name.into(),
        engine: engine.into(),
        categories: vec!["general".into()],
        ..Default::default()
    }
}

/// The translations of the only answer and its URL.
fn translations(response: sxn_core::engine::EngineResponse) -> (Vec<Translation>, Option<String>) {
    assert_eq!(response.answers.len(), 1, "{:?}", response.answers);
    let answer = response.answers.into_iter().next().unwrap();
    match answer.kind {
        AnswerKind::Translations { translations } => (translations, answer.url),
        other => panic!("not a translations answer: {other:?}"),
    }
}

fn dictionary(
    translator: Translator,
    engine: &str,
    file: &str,
    url: &str,
) -> (Vec<Translation>, Option<String>) {
    let query = DictQuery::parse("en-de house").unwrap();
    let response = Dictionary::new(settings(engine, engine), translator)
        .parse(&fixture(file), &query, url, "en")
        .unwrap();
    translations(response)
}

#[test]
fn the_currency_answer_is_upstreams() {
    let conversion = Conversion::parse("10 usd in eur", "en").unwrap();
    let response = Currency::new(settings("currency", "currency_convert"))
        .parse(&fixture("currency_ddg.js"), &conversion)
        .unwrap();
    let answer = &response.answers[0];
    assert!(
        answer.answer.starts_with("10.0 USD = 9.23579801"),
        "{}",
        answer.answer
    );
    assert!(
        answer
            .answer
            .ends_with(" EUR (1 United States dollar : 0.9235798015 euro)"),
        "{}",
        answer.answer
    );
    assert_eq!(
        answer.url.as_deref(),
        Some("https://duckduckgo.com/?q=USD+to+EUR")
    );
    assert_eq!(answer.engine, "currency");
}

#[test]
fn mymemory_translates_with_examples() {
    let (items, url) = dictionary(
        Translator::MyMemory,
        "mymemory translated",
        "mymemory.json",
        "",
    );
    assert_eq!(items[0].text, "Haus");
    assert_eq!(items[0].examples, ["house : einstallen", "house : Tante"]);
    assert_eq!(
        url.as_deref(),
        Some("https://mymemory.translated.net/search.php?q=house&lang=en&sl=en&tl=de")
    );
}

#[test]
fn lingva_has_definitions_and_suggestions() {
    let query = DictQuery::parse("en-de house").unwrap();
    let response = Dictionary::new(settings("lingva", "lingva"), Translator::Lingva)
        .parse(&fixture("lingva.json"), &query, "", "en")
        .unwrap();
    assert_eq!(
        response.suggestions,
        ["en-de house", "en-de residence", "en-de home"]
    );
    let (items, url) = translations(response);
    assert_eq!(url.as_deref(), Some("https://lingva.ml/en/de/house"));
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].text, "Haus");
    assert_eq!(items[0].definitions, ["a building for human habitation."]);
    assert_eq!(items[0].examples, ["my parents' house"]);
    assert_eq!(items[0].synonyms, ["residence", "home"]);
    assert_eq!(items[2].text, "Gebäude");
    assert_eq!(items[2].definitions, ["building", "house"]);
}

#[test]
fn dictzone_reads_the_table() {
    let url = "https://dictzone.com/english-german-dictionary/house";
    let (items, link) = dictionary(Translator::Dictzone, "dictzone", "dictzone.html", url);
    assert_eq!(link.as_deref(), Some(url));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].text, "house : das Haus // a big house");
    assert_eq!(
        items[0].synonyms,
        ["das Gebäude // an old building", "das Heim"]
    );
}

#[test]
fn mozhi_libretranslate_and_deepl_translate() {
    let url = "https://mozhi.aryak.me/api/translate?from=en&to=de&text=house&engine=google";
    let (items, link) = dictionary(Translator::Mozhi, "mozhi", "mozhi.json", url);
    assert_eq!(
        link.as_deref(),
        Some("https://mozhi.aryak.me/?from=en&to=de&text=house&engine=google")
    );
    let item = &items[0];
    assert_eq!(
        (item.text.as_str(), item.transliteration.as_str()),
        ("Haus", "")
    );
    assert_eq!(item.definitions, ["a building for human habitation"]);
    assert_eq!(item.examples, ["das Haus meiner Eltern"]);
    assert_eq!(item.synonyms, ["home", "residence"]);

    let (items, link) = dictionary(
        Translator::LibreTranslate,
        "libretranslate",
        "libretranslate.json",
        "",
    );
    assert_eq!((items[0].text.as_str(), link), ("Haus", None));
    assert_eq!(items[0].examples, ["Gebäude", "Heim"]);

    let (items, _) = dictionary(Translator::DeepL, "deepl", "deepl.json", "");
    assert_eq!(items[0].text, "Haus");
}

#[test]
fn wordnik_answers_one_definition_list_per_source() {
    let url = "https://www.wordnik.com/words/house";
    let response =
        Wordnik::new(settings("wordnik", "wordnik")).parse(&fixture("wordnik.html"), url);
    assert!(!response.answers.is_empty());
    let (items, link) = translations(sxn_core::engine::EngineResponse {
        answers: vec![response.answers[0].clone()],
        ..Default::default()
    });
    assert_eq!(link.as_deref(), Some(url));
    assert_eq!(
        items[0].text,
        "A structure serving as a dwelling for one or more persons, especially for a family."
    );
    assert!(items[0].definitions.len() > 10);
    assert!(items[0]
        .definitions
        .iter()
        .all(|line| !line.starts_with("noun")));
}

#[test]
fn the_engines_only_take_their_syntax() {
    let registry =
        EngineRegistry::from_settings(&Settings::from_yaml("use_default_settings: true").unwrap());
    for name in [
        "currency",
        "lingva",
        "dictzone",
        "mymemory translated",
        "wordnik",
    ] {
        assert!(registry.get(name).is_some(), "{name} is not loaded");
    }
    // inactive like upstream
    for name in ["deepl", "libretranslate"] {
        assert!(registry.get(name).is_none(), "{name} is loaded");
    }
    // disabled like upstream: loaded, but off by default
    assert!(registry.get("mozhi").is_some());
    assert!(!registry.enabled_by_default("mozhi"));
    let currency = registry.get("currency").unwrap();
    assert!(currency.accepts_query("10 usd in eur") && !currency.accepts_query("usd"));
    let lingva = registry.get("lingva").unwrap();
    assert!(lingva.accepts_query("en-de house") && !lingva.accepts_query("house"));
    assert!(registry.get("wordnik").unwrap().accepts_query("house"));
}
