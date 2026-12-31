//! The currency converter (upstream `engines/currency_convert.py` and the
//! `online_currency` processor): `10 usd in eur`, `10 dollars to euro`.

use std::collections::HashMap;

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use sxn_core::engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
use sxn_core::model::Answer;
use sxn_core::settings::EngineSettings;

use crate::general::Base;

/// The currency converter of DuckDuckGo.
pub struct Currency {
    base: Base,
}

impl Currency {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            base: Base::new(settings),
        }
    }

    /// The answer of a DuckDuckGo response (JSONP) for the conversion.
    pub fn parse(&self, body: &str, conversion: &Conversion) -> EngineResult<EngineResponse> {
        #[derive(Deserialize)]
        struct Spice {
            to: Vec<Rate>,
        }
        #[derive(Deserialize)]
        struct Rate {
            mid: f64,
        }
        // `ddg_spice_currency(\n{...});`
        let json = match (body.find('{'), body.rfind('}')) {
            (Some(start), Some(end)) if start < end => &body[start..=end],
            _ => return Err(EngineError::Parse("no JSONP payload".into())),
        };
        let spice: Spice =
            serde_json::from_str(json).map_err(|e| EngineError::Parse(e.to_string()))?;
        let Some(rate) = spice.to.first().map(|rate| rate.mid) else {
            return Ok(EngineResponse::default());
        };
        let Conversion {
            amount,
            from,
            to,
            from_name,
            to_name,
        } = conversion;
        let answer = Answer {
            answer: format!(
                "{} {from} = {} {to} (1 {from_name} : {} {to_name})",
                py_float(*amount),
                py_float(amount * rate),
                py_float(rate)
            ),
            url: Some(format!("https://duckduckgo.com/?q={from}+to+{to}")),
            engine: self.base.name().to_string(),
            ..Default::default()
        };
        Ok(EngineResponse {
            answers: vec![answer],
            ..Default::default()
        })
    }
}

#[async_trait]
impl Engine for Currency {
    fn name(&self) -> &str {
        self.base.name()
    }
    fn engine_type(&self) -> &str {
        "currency_convert"
    }
    fn categories(&self) -> &[String] {
        self.base.categories()
    }
    fn weight(&self) -> f64 {
        self.base.weight()
    }
    fn accepts_query(&self, query: &str) -> bool {
        Conversion::parse(query, "en").is_some()
    }

    async fn search(&self, ctx: &SearchContext) -> EngineResult<EngineResponse> {
        let language = ctx.locale.as_deref().unwrap_or("en");
        let Some(conversion) = Conversion::parse(&ctx.query, language) else {
            return Ok(EngineResponse::default());
        };
        let url = format!(
            "https://duckduckgo.com/js/spice/currency/1/{}/{}",
            conversion.from, conversion.to
        );
        let body = ctx.http.get_text(&url).await?;
        self.parse(&body, &conversion)
    }
}

/// A conversion of the query (upstream `CurrenciesParams`).
#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    pub amount: f64,
    /// ISO 4217 codes.
    pub from: String,
    pub to: String,
    /// The names in the language of the interface.
    pub from_name: String,
    pub to_name: String,
}

impl Conversion {
    /// upstream `OnlineCurrencyProcessor.get_params`; `locale` is the locale
    /// of the interface (`de-DE`), the names are in its language.
    pub fn parse(query: &str, locale: &str) -> Option<Self> {
        static SYNTAX: Lazy<Regex> = Lazy::new(|| {
            Regex::new(r"(?i)^.*?(\d+(?:\.\d+)?) ([^.0-9]+) (?:in|to) ([^.0-9]+)").unwrap()
        });
        let found = SYNTAX.captures(query)?;
        let amount: f64 = found[1].parse().ok()?;
        let from = iso4217(&found[2])?;
        let to = iso4217(&found[3])?;
        let language = locale.split(['-', '_']).next().unwrap_or("en");
        let name = |code: &str| {
            let names = CURRENCIES.iso4217.get(code);
            let name = names.and_then(|names| names.get(language));
            name.cloned().unwrap_or_else(|| code.to_string())
        };
        Some(Self {
            amount,
            from_name: name(&from),
            to_name: name(&to),
            from,
            to,
        })
    }
}

/// The ISO 4217 code of a code or a name (`usd`, `$`, `euros`).
fn iso4217(currency: &str) -> Option<String> {
    let currency = if currency == "$" { "$ us" } else { currency };
    if CURRENCIES.iso4217.contains_key(currency) {
        return Some(currency.to_string());
    }
    match CURRENCIES.names.get(&normalize_name(currency)) {
        // more alternatives: the last one (upstream)
        Some(Names::Many(codes)) => codes.last().cloned(),
        Some(Names::One(code)) => Some(code.clone()),
        // better than upstream: a code in lower case (`eur` is no name)
        None => {
            let code = currency.to_uppercase();
            CURRENCIES.iso4217.contains_key(&code).then_some(code)
        }
    }
}

/// upstream `_normalize_name`
fn normalize_name(name: &str) -> String {
    static SPACES: Lazy<Regex> = Lazy::new(|| Regex::new(" +").unwrap());
    let name = name.trim().to_lowercase().replace('-', " ");
    let name = SPACES.replace_all(&name, " ");
    icu_normalizer::DecomposingNormalizerBorrowed::new_nfkd()
        .normalize(&name)
        .to_lowercase()
}

/// A float like Python's `str(float)`: `10.0`, `9.235798015`.
///
/// shortcut: Python switches to the exponent notation at 1e16 and below
/// 1e-4, these amounts are written in full here.
fn py_float(value: f64) -> String {
    let text = value.to_string();
    if value.is_finite() && !text.contains('.') {
        format!("{text}.0")
    } else {
        text
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Names {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Currencies {
    /// The names of a currency in every language.
    iso4217: HashMap<String, HashMap<String, String>>,
    /// The ISO 4217 code(s) of a name.
    names: HashMap<String, Names>,
}

/// upstream `searx/data/currencies.json`
static CURRENCIES: Lazy<Currencies> = Lazy::new(|| {
    serde_json::from_str(include_str!("../data/currencies.json"))
        .expect("the embedded currencies.json is valid")
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_is_parsed_like_upstream() {
        let parsed = Conversion::parse("10 usd in eur", "en").unwrap();
        assert_eq!(parsed.amount, 10.0);
        assert_eq!((parsed.from.as_str(), parsed.to.as_str()), ("USD", "EUR"));
        assert_eq!(parsed.from_name, "United States dollar");
        assert_eq!(parsed.to_name, "euro");
        let parsed = Conversion::parse("convert 2.5 euros to yen", "de-DE").unwrap();
        assert_eq!(
            (parsed.amount, parsed.from.as_str(), parsed.to.as_str()),
            (2.5, "EUR", "JPY")
        );
        assert_eq!(parsed.from_name, "Euro");
        // the last of the alternatives, like upstream
        assert_eq!(
            Conversion::parse("1 dollar to EUR", "en").unwrap().from,
            "AUD"
        );
        assert_eq!(Conversion::parse("1 $ to EUR", "en").unwrap().from, "USD");
        assert_eq!(Conversion::parse("1 chf to jpy", "en").unwrap().to, "JPY");
        for query in ["usd in eur", "10 usd", "10 foo in bar", "10 usd in"] {
            assert!(Conversion::parse(query, "en").is_none(), "{query}");
        }
    }

    #[test]
    fn floats_are_written_like_python() {
        assert_eq!(py_float(10.0), "10.0");
        assert_eq!(py_float(9.235798015), "9.235798015");
    }
}
