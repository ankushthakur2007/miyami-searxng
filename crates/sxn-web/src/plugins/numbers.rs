//! Numbers in the notation of the interface locale (babel's
//! `parse_decimal` / `format_decimal` for the plugins and answerers).

/// The decimal and group symbol of a locale (`en`, `de-DE`, `fr_CH`).
///
/// shortcut: the symbols of the common CLDR locales, any other locale writes
/// `1,234.5`; use the CLDR data when a missing locale is reported.
pub fn symbols(locale: &str) -> (char, char) {
    let locale = locale.to_lowercase().replace('_', "-");
    let language = locale.split('-').next().unwrap_or_default();
    match locale.as_str() {
        "de-ch" | "de-li" | "it-ch" => return ('.', '’'),
        "es-mx" | "es-us" | "es-419" => return ('.', ','),
        "pt-pt" => return (',', '\u{a0}'),
        _ => {}
    }
    match language {
        "fr" => (',', '\u{202f}'),
        "bg" | "be" | "cs" | "et" | "fi" | "hu" | "kk" | "lt" | "lv" | "nb" | "nn" | "no"
        | "pl" | "ru" | "sk" | "sq" | "sv" | "uk" => (',', '\u{a0}'),
        "az" | "bs" | "ca" | "da" | "de" | "el" | "es" | "eu" | "gl" | "hr" | "id" | "is"
        | "it" | "mk" | "nl" | "pt" | "ro" | "sl" | "sr" | "tr" | "vi" => (',', '.'),
        _ => ('.', ','),
    }
}

/// A number written in the notation of the locale (babel `parse_decimal`,
/// not strict: the group symbols are left out).
pub fn parse(text: &str, locale: &str) -> Option<f64> {
    let (decimal, group) = symbols(locale);
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        if c == decimal {
            plain.push('.');
        } else if c == group || (group.is_whitespace() && c == ' ') {
            continue;
        } else {
            plain.push(c);
        }
    }
    plain.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// A number in the notation of the locale with at most `fraction` digits
/// after the decimal symbol and the groups of thousands (babel's
/// `#,##0.###` with as many `#` as `fraction`).
pub fn format(value: f64, locale: &str, fraction: usize) -> String {
    let (decimal, group) = symbols(locale);
    let text = format!("{:.*}", fraction, value.abs());
    let (integer, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let fraction = fraction.trim_end_matches('0');
    let mut out = String::new();
    if value < 0.0 && (integer.bytes().any(|b| b != b'0') || !fraction.is_empty()) {
        out.push('-');
    }
    for (index, digit) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index).is_multiple_of(3) {
            out.push(group);
        }
        out.push(digit);
    }
    if !fraction.is_empty() {
        out.push(decimal);
        out.push_str(fraction);
    }
    out
}

/// A number in the scientific notation of the locale (babel
/// `format_scientific`: `1.5E3`).
pub fn format_scientific(value: f64, locale: &str) -> String {
    let (decimal, _) = symbols(locale);
    let text = format!("{value:.10E}");
    let (mantissa, exponent) = text.split_once('E').unwrap_or((&text, "0"));
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    format!("{}E{exponent}", mantissa.replace('.', &decimal.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_the_locale() {
        assert_eq!(parse("1,234.5", "en"), Some(1234.5));
        assert_eq!(parse("1.234,5", "de-DE"), Some(1234.5));
        // babel (not strict): the group symbol is left out
        assert_eq!(parse("1.5", "de"), Some(15.0));
        assert_eq!(parse("abc", "en"), None);
        assert_eq!(format(1234567.891, "en", 3), "1,234,567.891");
        assert_eq!(format(1234.5, "de", 3), "1.234,5");
        assert_eq!(format(-0.0001, "en", 3), "0");
        assert_eq!(format(-2.5, "en", 3), "-2.5");
        assert_eq!(format(1000.0, "fr", 2), "1\u{202f}000");
        assert_eq!(format_scientific(1500.0, "en"), "1.5E3");
        assert_eq!(format_scientific(0.00025, "de"), "2,5E-4");
    }
}
