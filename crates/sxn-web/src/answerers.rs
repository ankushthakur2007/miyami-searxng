//! Answerers (upstream `searx/answerers`): a query that starts with the
//! keyword of an answerer is answered without asking the engines.

use rand::Rng;
use serde::Serialize;
use sha2::Digest;
use sxn_core::model::Answer;

use crate::plugins::numbers;

/// What the preferences show of an answerer (upstream `AnswererInfo`); the
/// texts are upstream's msgids (`{func}`: the keywords).

#[derive(Debug, Clone, Serialize)]
pub struct AnswererInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub keywords: &'static [&'static str],
    pub examples: &'static [&'static str],
}

const STATISTICS: &[&str] = &["min", "max", "avg", "sum", "prod", "range"];

/// The answerers of the instance (upstream `STORAGE.info`).
pub fn list() -> Vec<AnswererInfo> {
    vec![
        AnswererInfo {
            name: "Random value generator",
            description: "Generate different random values",
            keywords: &["random"],
            examples: &[
                "random string",
                "random int",
                "random float",
                "random sha256",
                "random uuid",
                "random color",
            ],
        },
        AnswererInfo {
            name: "Statistics functions",
            // upstream's msgid; the preferences fill in the keywords
            description: "Compute {func} of the arguments",

            keywords: STATISTICS,
            examples: &["avg 123 548 2.04 24.2"],
        },
    ]
}

/// The answers to a query (upstream `AnswerStorage.ask`); `locale` is the
/// locale of the interface (the notation of the numbers).
pub fn ask(query: &str, locale: &str) -> Vec<Answer> {
    let parts: Vec<&str> = query.split_whitespace().collect();
    let Some(keyword) = parts.first() else {
        return Vec::new();
    };
    let text = match *keyword {
        "random" => random(&parts),
        keyword if STATISTICS.contains(&keyword) => statistics(&parts, locale),
        _ => None,
    };
    text.map(|answer| Answer {
        answer,
        engine: format!("answerer: {keyword}"),
        ..Default::default()
    })
    .into_iter()
    .collect()
}

/// `random string|int|float|sha256|uuid|color`
fn random(parts: &[&str]) -> Option<String> {
    let [_, kind] = parts else {
        return None;
    };
    let mut rng = rand::thread_rng();
    let characters = |rng: &mut rand::rngs::ThreadRng| -> String {
        const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let length = rng.gen_range(8..=32);
        (0..length)
            .map(|_| LETTERS[rng.gen_range(0..LETTERS.len())] as char)
            .collect()
    };
    Some(match *kind {
        "string" => characters(&mut rng),
        "int" => rng.gen_range(-(1i64 << 31)..=(1i64 << 31)).to_string(),
        "float" => rng.gen::<f64>().to_string(),
        "sha256" => sha2::Sha256::digest(characters(&mut rng).as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        "uuid" => {
            let mut bytes: [u8; 16] = rng.gen();
            bytes[6] = (bytes[6] & 0x0f) | 0x40;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..]
            )
        }
        "color" => format!("#{:06X}", rng.gen_range(0..=0xFF_FFFFu32)),
        _ => return None,
    })
}

/// `avg 1 2 3` -> `[en] avg(1, 2, 3) = 2 ` (upstream's answer, with its
/// trailing space).
fn statistics(parts: &[&str], locale: &str) -> Option<String> {
    let [function, arguments @ ..] = parts else {
        return None;
    };
    let locale = if locale.is_empty() { "en" } else { locale };
    let args: Vec<f64> = arguments
        .iter()
        .map(|number| numbers::parse(number, locale))
        .collect::<Option<_>>()?;
    let min = || args.iter().copied().fold(f64::INFINITY, f64::min);
    let max = || args.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let value = match *function {
        _ if args.is_empty() => return None,
        "min" => min(),
        "max" => max(),
        "avg" => args.iter().sum::<f64>() / args.len() as f64,
        "sum" => args.iter().sum(),
        "prod" => args.iter().product(),
        "range" => max() - min(),
        _ => return None,
    };
    let format = |value: f64| numbers::format(value, locale, 3);
    let listed: Vec<String> = args.iter().map(|arg| format(*arg)).collect();
    Some(format!(
        "[{}] {function}({}) = {} ",
        locale.replace('-', "_"),
        listed.join(", "),
        format(value)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statistics_follow_the_locale() {
        let answer = |query: &str, locale: &str| {
            let answers = ask(query, locale);
            answers.first().map(|answer| answer.answer.clone())
        };
        assert_eq!(
            answer("avg 123 548 2.04 24.2", "en").as_deref(),
            Some("[en] avg(123, 548, 2.04, 24.2) = 174.31 ")
        );
        assert_eq!(
            answer("sum 1,5 2", "de-DE").as_deref(),
            Some("[de_DE] sum(1,5, 2) = 3,5 ")
        );
        assert_eq!(
            answer("range 3 10 -1", "").as_deref(),
            Some("[en] range(3, 10, -1) = 11 ")
        );
        assert_eq!(
            answer("prod 2 3 4", "en").as_deref(),
            Some("[en] prod(2, 3, 4) = 24 ")
        );
        assert!(ask("max", "en").is_empty());
        assert!(ask("max 1 two", "en").is_empty());
        assert!(ask("maximum 1 2", "en").is_empty());
        assert_eq!(ask("max 1 2", "en")[0].engine, "answerer: max");
    }

    #[test]
    fn random_values_have_their_form() {
        let value = |kind: &str| ask(&format!("random {kind}"), "en")[0].answer.clone();
        let string = value("string");
        assert!(
            (8..=32).contains(&string.len()) && string.chars().all(|c| c.is_ascii_alphanumeric())
        );
        assert!(value("int").parse::<i64>().unwrap().abs() <= 1 << 31);
        assert!((0.0..1.0).contains(&value("float").parse::<f64>().unwrap()));
        assert_eq!(value("sha256").len(), 64);
        let uuid = value("uuid");
        assert_eq!((uuid.len(), &uuid[14..15]), (36, "4"));
        let color = value("color");
        assert!(color.starts_with('#') && color.len() == 7);
        assert!(ask("random", "en").is_empty());
        assert!(ask("random dice", "en").is_empty());
        assert!(ask("random int now", "en").is_empty());
    }
}
