//! The unit converter (upstream `plugins/unit_converter.py` and
//! `searx/wikidata_units.py` over `searx/data/wikidata_units.json`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use sxn_core::model::Answer;

use super::{numbers, Plugin, PluginInfo, PluginRequest};

/// Converts between units (`10 km in mi`).
pub struct UnitConverter;

#[async_trait]
impl Plugin for UnitConverter {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "unit_converter",
            name: "Unit converter plugin",
            description: "Convert between units",
            preference_section: Some("general"),
            examples: &[],
            keywords: &[],
        }
    }

    async fn post_search(&self, request: &PluginRequest<'_>) -> Vec<Answer> {
        if request.pageno > 1 {
            return Vec::new();
        }
        convert(request.query, request.locale)
            .into_iter()
            .map(super::answer)
            .collect()
    }
}

/// The words between the measure and the target unit.
const CONVERT_KEYWORDS: [&str; 3] = ["in", "to", "as"];

/// The conversions of a query, one for every keyword in it (upstream).
pub fn convert(query: &str, locale: &str) -> Vec<String> {
    let parts: Vec<&str> = query.split(' ').collect();
    if parts.len() < 3 {
        return Vec::new();
    }
    let mut answers = Vec::new();
    for part in &parts {
        for keyword in CONVERT_KEYWORDS {
            if *part != keyword {
                continue;
            }
            let Some((from, to)) = query.split_once(keyword) else {
                continue;
            };
            answers.extend(parse_and_convert(from.trim(), to.trim(), locale));
        }
    }
    answers
}

/// `1,000.5 km` and `mi` -> `621.7130636845 mi`
fn parse_and_convert(from: &str, to: &str, locale: &str) -> Option<String> {
    static MEASURE: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"^(?P<sign>[-+]?)\s*(?P<number>[\d.,]*)(?P<e>[eE][-+]?\d+)?\s*(?P<unit>\S+)")
            .unwrap()
    });
    if from.is_empty() || to.is_empty() {
        return None;
    }
    let measured = MEASURE.captures(from)?;
    let unit = &measured["unit"];

    // the symbols are not unique: the from-unit and the to-unit must measure
    // the same thing (the last such pair wins, like upstream)
    let sources = UNITS.iter().filter(|u| u.symbol == unit);
    let mut found = None;
    for source in sources {
        for target in UNITS.iter().filter(|u| u.symbol == to) {
            if source.si_name == target.si_name {
                found = Some((source.to_si, target.from_si, &target.origin));
            }
        }
    }
    let (to_si, from_si, symbol) = found?;

    let exponent = measured.name("e").map_or("", |e| e.as_str());
    let number = format!("{}{}{exponent}", &measured["sign"], &measured["number"]);
    let value = numbers::parse(&number, locale)?;
    let value = from_si.apply(to_si.apply(value)?)?;
    let text = if exponent.is_empty() {
        numbers::format(value, locale, 10)
    } else {
        // a measure in the scientific notation gets an answer in it
        numbers::format_scientific(value, locale)
    };
    Some(format!("{text} {symbol}"))
}

/// A conversion from or to the SI unit.
#[derive(Debug, Clone, Copy)]
enum Conversion {
    Factor(f64),
    CelsiusToSi,
    CelsiusFromSi,
    FahrenheitToSi,
    FahrenheitFromSi,
    BeaufortToSi,
    BeaufortFromSi,
}

/// The wind speeds (m/s) of the Beaufort scale 0..16.
const BEAUFORT: [f64; 17] = [
    0.2, 1.5, 3.3, 5.4, 7.9, 10.7, 13.8, 17.1, 20.7, 24.4, 28.4, 32.6, 32.7, 41.1, 45.8, 50.8, 55.6,
];

impl Conversion {
    fn apply(self, value: f64) -> Option<f64> {
        Some(match self {
            Conversion::Factor(factor) => value * factor,
            Conversion::CelsiusToSi => value + 273.15,
            Conversion::CelsiusFromSi => value - 273.15,
            Conversion::FahrenheitToSi => (value + 459.67) * 5.0 / 9.0,
            Conversion::FahrenheitFromSi => value * 9.0 / 5.0 - 459.67,
            Conversion::BeaufortToSi => {
                // Python's round(): half to even
                let index = value.round_ties_even();
                if !(0.0..=16.0).contains(&index) {
                    return None;
                }
                BEAUFORT[index as usize]
            }
            Conversion::BeaufortFromSi => {
                if !(0.0..=55.6).contains(&value) {
                    return None;
                }
                BEAUFORT.iter().position(|mps| *mps >= value).unwrap_or(16) as f64
            }
        })
    }
}

/// A unit of measure (upstream `symbol_to_si`).
struct Unit {
    /// The symbol in the query (or an alias of it).
    symbol: String,
    /// The Wikidata item of the SI unit.
    si_name: String,
    from_si: Conversion,
    to_si: Conversion,
    /// The symbol in the answer (the alias resolved).
    origin: String,
}

#[derive(Deserialize)]
struct WikidataUnit {
    si_name: Option<String>,
    symbol: Option<String>,
    to_si_factor: Option<f64>,
}

/// The units, in upstream's order: Wikidata, the additional units, the
/// aliases.
static UNITS: Lazy<Vec<Unit>> = Lazy::new(|| {
    // the keys of the file are sorted, a BTreeMap keeps upstream's order
    let data: BTreeMap<String, WikidataUnit> =
        serde_json::from_str(include_str!("../../data/wikidata_units.json"))
            .expect("the embedded wikidata_units.json is valid");
    let mut units: Vec<Unit> = data
        .into_values()
        .filter_map(|item| {
            let symbol = item.symbol.filter(|symbol| !symbol.is_empty())?;
            let factor = item.to_si_factor.filter(|factor| *factor != 0.0)?;
            Some(Unit {
                origin: symbol.clone(),
                symbol,
                si_name: item.si_name.unwrap_or_default(),
                from_si: Conversion::Factor(1.0 / factor),
                to_si: Conversion::Factor(factor),
            })
        })
        .collect();
    let additional = [
        (
            "°C",
            "Q11579",
            Conversion::CelsiusFromSi,
            Conversion::CelsiusToSi,
        ),
        (
            "°F",
            "Q11579",
            Conversion::FahrenheitFromSi,
            Conversion::FahrenheitToSi,
        ),
        (
            "Bft",
            "Q182429",
            Conversion::BeaufortFromSi,
            Conversion::BeaufortToSi,
        ),
        // better than upstream: the Wikidata units have no `mi` and no `kg`
        // (miyami's converter knew them before)
        (
            "mi",
            "Q11573",
            Conversion::Factor(1.0 / 1609.344),
            Conversion::Factor(1609.344),
        ),
        (
            "kg",
            "Q11570",
            Conversion::Factor(1.0),
            Conversion::Factor(1.0),
        ),
    ];
    for (symbol, si_name, from_si, to_si) in additional {
        units.push(Unit {
            symbol: symbol.into(),
            si_name: si_name.into(),
            from_si,
            to_si,
            origin: symbol.into(),
        });
    }
    // upstream `ALIAS_SYMBOLS` without `mi: L`: upstream has no `mi`, so its
    // `L` stays the litre; with miyami's `mi` it would turn a litre into a mile
    let aliases = |symbol: &str| -> &'static [&'static str] {
        match symbol {
            "°C" => &["C"],
            "°F" => &["F"],
            "Bft" => &["bft"],
            _ => &[],
        }
    };
    let mut alias_units = Vec::new();
    for unit in &units {
        for alias in aliases(&unit.symbol) {
            alias_units.push(Unit {
                symbol: alias.to_string(),
                si_name: unit.si_name.clone(),
                from_si: unit.from_si,
                to_si: unit.to_si,
                origin: unit.symbol.clone(),
            });
        }
    }
    units.extend(alias_units);
    units
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_like_upstream() {
        for (query, expected) in [
            ("10 km in mi", "6.2137119224 mi"),
            ("1 mi to km", "1.609344 km"),
            ("100 °C in °F", "212 °F"),
            ("100 C in F", "212 °F"),
            ("1,000.5 m in km", "1.0005 km"),
            ("1 kg as lb", "2.2046226218 lb"),
            ("-40 °C to °F", "-40 °F"),
            ("10 m/s in Bft", "5 Bft"),
            ("1.5e3 m in km", "1.5E0 km"),
        ] {
            assert_eq!(convert(query, "en"), [expected], "{query}");
        }
        // German notation
        assert_eq!(convert("1.000,5 m in km", "de"), ["1,0005 km"]);
        // no measure, no unit, different quantities, not three words
        for query in [
            "km in mi",
            "10 kg in km",
            "10 km",
            "10 foo in bar",
            "10 km in",
            // `L` is the litre (or the lambert), never a mile
            "1 L in m",
            "1 m in L",
        ] {
            assert!(convert(query, "en").is_empty(), "{query}");
        }
    }
}
