//! The languages of the interface (upstream `searx/locales.py` and
//! flask-babel): upstream's translations (`searx/translations/*/messages.po`,
//! copied to `data/translations` without the source references) are
//! embedded and parsed at the first use, in pure Rust.  The texts upstream
//! has no msgid for are miyami's own, in `data/translations/miyami`: they
//! only fill in what upstream's translation of a language lacks.  A new
//! msgid needs a translation in each of those files (a test counts them).
//!
//! A template calls `t(s="msgid")` (upstream `_()`); the page is rendered by
//! [`render`], which tells `t` and the filters the language of the page.
//! The search language (`:fr`, the language selector) is a different
//! setting: it never changes the language of the interface.
//!
//! Update the translations with (from the checkout):
//! `for d in searxng-upstream/searx/translations/*/; do grep -v -e '^#[:~|.]'
//! "$d/LC_MESSAGES/messages.po" > crates/sxn-web/data/translations/$(basename $d).po; done`
//! (then delete `en.po`: it holds no translation).

use std::cell::Cell;
use std::collections::HashMap;

use once_cell::sync::Lazy;
use sxn_core::preferences::LOCALE_NAMES;
use tera::Value;

use crate::plugins::numbers;

/// The .po files by upstream's folder name (`de`, `fa_IR`, `zh_Hans_CN`):
/// upstream's and miyami's.
macro_rules! po_files {
    ($($dir:literal),* $(,)?) => {
        &[$((
            $dir,
            include_str!(concat!("../data/translations/", $dir, ".po")),
            include_str!(concat!("../data/translations/miyami/", $dir, ".po")),
        )),*]
    };
}

const PO_FILES: &[(&str, &str, &str)] = po_files![
    "af",
    "ar",
    "bg",
    "bn",
    "bo",
    "ca",
    "cs",
    "cy",
    "da",
    "de",
    "dv",
    "el_GR",
    "eo",
    "es",
    "et",
    "eu",
    "fa_IR",
    "fil",
    "fi",
    "fr",
    "ga",
    "gl",
    "he",
    "hr",
    "hu",
    "ia",
    "id",
    "it",
    "ja",
    "ko",
    "lt",
    "lv",
    "ml",
    "ms",
    "nb_NO",
    "nl",
    "oc",
    "pa",
    "pap",
    "pl",
    "pt_BR",
    "pt",
    "ro",
    "ru",
    "si",
    "sk",
    "sl",
    "sr",
    "sv",
    "szl",
    "ta",
    "te",
    "th",
    "tr",
    "tt",
    "uk",
    "vi",
    "zh_Hans_CN",
    "zh_Hant_TW",
];

/// The languages written from right to left (upstream `RTL_LOCALES`: ar,
/// fa-IR, he; and the other RTL scripts).
const RTL_LANGUAGES: &[&str] = &["ar", "fa", "he", "ur", "dv", "ps", "yi", "ckb", "sd", "ug"];

/// A language of the browser without a locale of its own (babel's likely
/// subtags): Chinese is the simplified one, Norwegian is bokmål.
const LIKELY: &[(&str, &str)] = &[("zh", "zh-Hans-CN"), ("no", "nb-NO"), ("nn", "nb-NO")];

/// The translations of one language.
#[derive(Debug, Default)]
pub struct Catalog {
    /// msgid → the translated forms (one, or one per plural form).
    messages: HashMap<String, Vec<String>>,
    /// The `plural=` expression of the `Plural-Forms` header.
    plural: String,
}

impl Catalog {
    /// Parse a .po file; a fuzzy or untranslated entry is left out (like
    /// `pybabel compile`).
    pub fn parse(text: &str) -> Self {
        #[derive(Default)]
        struct Entry {
            msgid: String,
            forms: Vec<String>,
            fuzzy: bool,
        }
        enum Field {
            Id,
            Plural,
            Form(usize),
        }
        let mut catalog = Catalog::default();
        let mut entry = Entry::default();
        let mut field = Field::Id;
        let finish = |entry: Entry, catalog: &mut Catalog| {
            if entry.msgid.is_empty() {
                // the header
                let header = entry.forms.first().map(String::as_str).unwrap_or_default();
                if let Some(plural) = header
                    .lines()
                    .find_map(|line| line.strip_prefix("Plural-Forms:"))
                    .and_then(|forms| forms.split_once("plural="))
                {
                    catalog.plural = plural.1.trim().trim_end_matches(';').to_string();
                }
            } else if !entry.fuzzy && entry.forms.iter().any(|form| !form.is_empty()) {
                catalog.messages.insert(entry.msgid, entry.forms);
            }
        };
        for line in text.lines().map(str::trim) {
            let starts_entry =
                line.is_empty() || line.starts_with('#') || line.starts_with("msgid ");
            if starts_entry && !entry.forms.is_empty() {
                finish(std::mem::take(&mut entry), &mut catalog);
            }
            if line.starts_with("#,") && line.contains("fuzzy") {
                entry.fuzzy = true;
            }
            let (keyword, value) = match line.find('"') {
                Some(start) if line.ends_with('"') && line.len() > start + 1 => (
                    line[..start].trim(),
                    unescape(&line[start + 1..line.len() - 1]),
                ),
                _ => continue,
            };
            match keyword {
                "msgid" => field = Field::Id,
                "msgid_plural" => field = Field::Plural,
                "msgstr" => field = Field::Form(0),
                keyword => {
                    if let Some(index) = keyword
                        .strip_prefix("msgstr[")
                        .and_then(|rest| rest.strip_suffix(']'))
                        .and_then(|index| index.parse().ok())
                    {
                        field = Field::Form(index);
                    } else if !keyword.is_empty() {
                        // msgctxt and the like: not used by upstream
                        continue;
                    }
                }
            }
            match field {
                Field::Id => entry.msgid.push_str(&value),
                Field::Plural => {}
                Field::Form(index) => {
                    if entry.forms.len() <= index {
                        entry.forms.resize(index + 1, String::new());
                    }
                    entry.forms[index].push_str(&value);
                }
            }
        }
        if !entry.forms.is_empty() {
            finish(entry, &mut catalog);
        }
        catalog
    }

    /// The translation of `msgid`.
    pub fn get(&self, msgid: &str) -> Option<&str> {
        let form = self.messages.get(msgid)?.first()?;
        (!form.is_empty()).then_some(form.as_str())
    }

    /// The translation of `msgid` for the count `n` (upstream `ngettext`).
    pub fn get_plural(&self, msgid: &str, n: u64) -> Option<&str> {
        let forms = self.messages.get(msgid)?;
        let index = plural_index(&self.plural, n);
        let form = forms.get(index).or(forms.first())?;
        (!form.is_empty()).then_some(form.as_str())
    }
}

/// The escapes of a .po string.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The plural form of `n` by the C expression of `Plural-Forms` (`n != 1`,
/// `n==1 ? 0 : n%10>=2 && ... ? 1 : 2`); English's rule without one.
pub fn plural_index(expression: &str, n: u64) -> usize {
    if expression.trim().is_empty() {
        return usize::from(n != 1);
    }
    let mut parser = Expression {
        text: expression.as_bytes(),
        at: 0,
        n,
    };
    parser.ternary() as usize
}

/// A recursive descent over a plural expression that computes it at once
/// (both sides of a `?:` are computed, they have no side effects).
struct Expression<'a> {
    text: &'a [u8],
    at: usize,
    n: u64,
}

impl Expression<'_> {
    fn skip(&mut self) {
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    /// Consume `token` when it comes next.
    fn eat(&mut self, token: &str) -> bool {
        self.skip();
        let found = self.text[self.at..].starts_with(token.as_bytes());
        if found {
            self.at += token.len();
        }
        found
    }

    fn ternary(&mut self) -> u64 {
        let condition = self.binary(0);
        if !self.eat("?") {
            return condition;
        }
        let yes = self.ternary();
        self.eat(":");
        let no = self.ternary();
        if condition != 0 {
            yes
        } else {
            no
        }
    }

    /// The binary operators by precedence (C's order), the loosest first.
    fn binary(&mut self, level: usize) -> u64 {
        const LEVELS: &[&[&str]] = &[
            &["||"],
            &["&&"],
            &["==", "!="],
            &["<=", ">=", "<", ">"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        let Some(operators) = LEVELS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1);
        'next: loop {
            for operator in *operators {
                if self.eat(operator) {
                    let right = self.binary(level + 1);
                    left = match *operator {
                        "||" => u64::from(left != 0 || right != 0),
                        "&&" => u64::from(left != 0 && right != 0),
                        "==" => u64::from(left == right),
                        "!=" => u64::from(left != right),
                        "<=" => u64::from(left <= right),
                        ">=" => u64::from(left >= right),
                        "<" => u64::from(left < right),
                        ">" => u64::from(left > right),
                        "+" => left.wrapping_add(right),
                        "-" => left.wrapping_sub(right),
                        "*" => left.wrapping_mul(right),
                        "/" => left.checked_div(right).unwrap_or(0),
                        _ => left.checked_rem(right).unwrap_or(0),
                    };
                    continue 'next;
                }
            }
            return left;
        }
    }

    fn unary(&mut self) -> u64 {
        // `!=` is a binary operator, a lone `!` is a negation
        self.skip();
        if self.text.get(self.at) == Some(&b'!') && self.text.get(self.at + 1) != Some(&b'=') {
            self.at += 1;
            return u64::from(self.unary() == 0);
        }
        if self.eat("(") {
            let value = self.ternary();
            self.eat(")");
            return value;
        }
        if self.eat("n") {
            return self.n;
        }
        let start = self.at;
        while self.text.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at])
            .ok()
            .and_then(|digits| digits.parse().ok())
            .unwrap_or(0)
    }
}

/// The catalogs by upstream's folder name.
static CATALOGS: Lazy<HashMap<&'static str, Catalog>> = Lazy::new(|| {
    PO_FILES
        .iter()
        .map(|(dir, upstream, miyami)| {
            // both files have the same plural forms (a test compares them)
            let mut catalog = Catalog::parse(miyami);
            catalog.messages.extend(Catalog::parse(upstream).messages);
            (*dir, catalog)
        })
        .collect()
});

/// The catalog of an interface locale (`de`, `pt-BR`, `zh-Hans-CN`);
/// upstream `LOCALE_BEST_MATCH` for the locales without their own; none for
/// English.
pub fn catalog(locale: &str) -> Option<&'static Catalog> {
    let dir = match locale {
        "nl-BE" => "nl".to_string(),
        "zh-HK" => "zh_Hant_TW".to_string(),
        locale => locale.replace('-', "_"),
    };
    CATALOGS.get(dir.as_str())
}

/// The translation of `msgid` in `locale`, if there is one.
pub fn lookup(locale: &str, msgid: &str) -> Option<&'static str> {
    catalog(locale)?.get(msgid)
}

/// The text of `msgid` in `locale`: its translation, else `english`.
pub fn tr<'a>(locale: &str, msgid: &str, english: &'a str) -> &'a str {
    lookup(locale, msgid).unwrap_or(english)
}

/// A day in the short notation of the locale, with the whole year (CLDR's
/// `yMd`, all in digits: no names of months to translate).
///
/// shortcut: always the Gregorian calendar, like upstream; use a calendar
/// crate when `fa` or `th` asks for its own.
pub fn format_day(date: jiff::civil::Date, locale: &str) -> String {
    let pattern = match locale {
        "ar" | "bn" | "ca" | "cy" | "dv" | "el-GR" | "es" | "gl" | "id" | "it" | "ml" | "ms"
        | "nl-BE" | "pa" | "ta" | "te" | "th" | "zh-HK" => "%-d/%-m/%Y",
        "fr" | "ga" | "oc" | "pt" | "pt-BR" | "vi" => "%d/%m/%Y",
        "fil" => "%-m/%-d/%Y",
        "eu" | "fa-IR" | "ja" | "zh-Hant-TW" => "%Y/%-m/%-d",
        "zh-Hans-CN" => "%Y年%-m月%-d日",
        "ko" | "hu" => "%Y. %-m. %-d.",
        "da" | "et" | "fi" | "he" | "nb-NO" => "%-d.%-m.%Y",
        "de" | "pl" | "ro" | "ru" | "szl" | "tr" | "tt" | "uk" => "%d.%m.%Y",
        "bg" => "%-d.%m.%Y г.",
        "lv" => "%-d.%m.%Y.",
        "cs" | "sk" | "sl" => "%-d. %-m. %Y",
        "hr" | "sr" => "%-d. %-m. %Y.",
        "ia" | "nl" | "pap" => "%d-%m-%Y",
        "af" | "bo" | "eo" | "lt" | "si" | "sv" => "%Y-%m-%d",
        _ => "%-d %b %Y",
    };
    date.strftime(pattern).to_string()
}

/// Is the locale written from right to left?
pub fn is_rtl(locale: &str) -> bool {
    let language = locale.split(['-', '_']).next().unwrap_or_default();
    RTL_LANGUAGES.contains(&language)
}

/// The `lang` of the page (upstream `_get_locale_rfc5646`: browsers know
/// `zh-TW`, not `zh-Hant-TW`).
pub fn html_lang(locale: &str) -> String {
    match locale.split_once('-') {
        Some((language, rest)) => format!("{language}-{}", rest.rsplit('-').next().unwrap_or(rest)),
        None => locale.to_string(),
    }
}

/// The interface locale (a tag of `LOCALE_NAMES`) that fits a language of
/// the browser (`de-AT` → `de`, `zh-TW` → `zh-Hant-TW`, `fa` → `fa-IR`).
pub fn match_locale(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().replace('_', "-").to_ascii_lowercase();
    let mut subtags = tag.split('-');
    let language = subtags.next().filter(|language| !language.is_empty())?;
    let rest: Vec<&str> = subtags.collect();
    let tags = || LOCALE_NAMES.iter().map(|(tag, _)| *tag);
    let language_of = |tag: &str| tag.split('-').next().unwrap_or_default().to_string();
    tags()
        .find(|known| known.eq_ignore_ascii_case(&tag))
        // the language with its region or script (zh-tw → zh-Hant-TW)
        .or_else(|| {
            tags().find(|known| {
                language_of(known) == language
                    && known
                        .split('-')
                        .skip(1)
                        .any(|subtag| rest.contains(&subtag.to_ascii_lowercase().as_str()))
            })
        })
        .or_else(|| tags().find(|known| *known == language))
        .or_else(|| {
            let likely = LIKELY.iter().find(|(from, _)| *from == language);
            likely.map(|(_, to)| *to)
        })
        .or_else(|| tags().find(|known| language_of(known) == language))
}

/// The best interface locale of an `Accept-Language` header: its languages
/// by their q-value, the first one there is a locale for.
pub fn negotiate(accept_language: &str) -> Option<&'static str> {
    let mut languages: Vec<(f64, &str)> = accept_language
        .split(',')
        .filter_map(|entry| {
            let mut parts = entry.split(';').map(str::trim);
            let tag = parts.next().filter(|tag| !tag.is_empty() && *tag != "*")?;
            let q = parts
                .find_map(|part| part.strip_prefix("q="))
                .map_or(Some(1.0), |q| q.trim().parse::<f64>().ok())?;
            (q > 0.0).then_some((q, tag))
        })
        .collect();
    // stable: the order of the header among equal q-values
    languages.sort_by(|a, b| b.0.total_cmp(&a.0));
    languages.into_iter().find_map(|(_, tag)| match_locale(tag))
}

thread_local! {
    /// The locale of the page being rendered on this thread.
    static LOCALE: Cell<&'static str> = const { Cell::new("en") };
}

/// The locale of the page being rendered.
pub fn current() -> &'static str {
    LOCALE.with(Cell::get)
}

/// Render a template in the interface locale of its context (`locale`):
/// Tera renders synchronously, so `t` and the filters read it from this
/// thread.
pub fn render(tera: &tera::Tera, name: &str, context: &tera::Context) -> tera::Result<String> {
    let wanted = context
        .get("locale")
        .and_then(Value::as_str)
        .unwrap_or("en");
    let locale = LOCALE_NAMES
        .iter()
        .map(|(tag, _)| *tag)
        .find(|tag| *tag == wanted)
        .unwrap_or("en");
    let previous = LOCALE.with(|cell| cell.replace(locale));
    let html = tera.render(name, context);
    LOCALE.with(|cell| cell.set(previous));
    html
}

/// The Tera function `t` (upstream `_()` and `ngettext()`) in the locale of
/// the page:
/// - `s`: the msgid (upstream's English text);
/// - `en`: miyami's English text where it says the same as upstream's
///   msgid in other words (the translations of the msgid apply);
/// - `p` and `n`: the plural msgid and the count;
/// - `cap=true`: the first letter upper case (a label of a lower case msgid);
/// - every other argument fills its `{name}` / `%(name)s`, a number in the
///   notation of the locale.
pub fn t_function(args: &HashMap<String, Value>) -> tera::Result<Value> {
    let locale = current();
    let text = |name: &str| args.get(name).and_then(Value::as_str);
    // a value of the results (a metadata label) may be a number or null
    let msgid = match args.get("s") {
        Some(Value::String(msgid)) => msgid.clone(),
        Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
        None => return Err(tera::Error::msg("t: the msgid `s` is missing")),
    };
    let msgid = msgid.as_str();
    let english = text("en").unwrap_or(msgid);
    let translated = match args.get("n").and_then(Value::as_f64) {
        Some(count) => {
            catalog(locale).and_then(|catalog| catalog.get_plural(msgid, count.max(0.0) as u64))
        }
        None => lookup(locale, msgid),
    };
    let plural = args.get("n").and_then(Value::as_f64) != Some(1.0);
    let mut out = match (translated, text("p")) {
        (Some(text), _) => text.to_string(),
        (None, Some(plural_english)) if plural => plural_english.to_string(),
        (None, _) => english.to_string(),
    };
    if args.get("cap").and_then(Value::as_bool) == Some(true) {
        // a label of upstream's lower case msgid ("search", "show map")
        let mut chars = out.chars();
        out = chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        });
    }
    for (name, value) in args {
        if matches!(name.as_str(), "s" | "en" | "p" | "cap") {
            continue;
        }
        let value = match value {
            Value::Number(number) if number.is_f64() => {
                numbers::format(number.as_f64().unwrap_or_default(), locale, 3)
            }
            Value::Number(number) => {
                numbers::format(number.as_f64().unwrap_or_default(), locale, 0)
            }
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        out = out
            .replace(&format!("{{{name}}}"), &value)
            .replace(&format!("%({name})s"), &value);
    }
    // English in a page written from right to left: isolated (U+2068 ..
    // U+2069), its punctuation stays at its end ("Search the web.")
    if translated.is_none() && is_rtl(locale) && !out.is_empty() {
        out = format!("\u{2068}{out}\u{2069}");
    }
    Ok(Value::String(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_po_file_is_parsed() {
        let catalog = Catalog::parse(concat!(
            "msgid \"\"\nmsgstr \"\"\n\"Language: pl\\n\"\n",
            "\"Plural-Forms: nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && \"\n",
            "\"(n%100<10 || n%100>=20) ? 1 : 2);\\n\"\n\n",
            "#, python-format\nmsgid \"Go to %(search_page)s.\"\nmsgstr \"Idź do \"\n\"%(search_page)s.\"\n",
            "#, fuzzy\nmsgid \"Fuzzy\"\nmsgstr \"Rozmyte\"\n\n",
            "msgid \"Empty\"\nmsgstr \"\"\n\n",
            "msgid \"Say \\\"hi\\\"\"\nmsgstr \"Powiedz \\\"cześć\\\"\"\n",
            "msgid \"{n} file\"\nmsgid_plural \"{n} files\"\n",
            "msgstr[0] \"{n} plik\"\nmsgstr[1] \"{n} pliki\"\nmsgstr[2] \"{n} plików\"\n",
        ));
        assert_eq!(
            catalog.get("Go to %(search_page)s."),
            Some("Idź do %(search_page)s.")
        );
        assert_eq!(catalog.get("Say \"hi\""), Some("Powiedz \"cześć\""));
        // fuzzy and untranslated entries are left out
        assert_eq!(catalog.get("Fuzzy"), None);
        assert_eq!(catalog.get("Empty"), None);
        // the plural forms of Polish
        assert_eq!(catalog.get_plural("{n} file", 1), Some("{n} plik"));
        assert_eq!(catalog.get_plural("{n} file", 3), Some("{n} pliki"));
        assert_eq!(catalog.get_plural("{n} file", 5), Some("{n} plików"));
        assert_eq!(catalog.get_plural("{n} file", 22), Some("{n} pliki"));
        assert_eq!(catalog.get_plural("{n} file", 112), Some("{n} plików"));
    }

    #[test]
    fn plural_expressions_are_computed() {
        assert_eq!(plural_index("", 1), 0);
        assert_eq!(plural_index("", 2), 1);
        assert_eq!(plural_index("n != 1", 0), 1);
        assert_eq!(plural_index("(n > 1)", 1), 0);
        assert_eq!(plural_index("0", 7), 0);
        // Arabic: six forms
        let arabic =
            "n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 : n%100>=11 ? 4 : 5";
        let forms: Vec<usize> = [0, 1, 2, 5, 11, 100]
            .map(|n| plural_index(arabic, n))
            .into();
        assert_eq!(forms, [0, 1, 2, 3, 4, 5]);
        assert_eq!(plural_index("!(n == 1)", 1), 0);
        assert_eq!(plural_index("n % 0", 5), 0);
    }

    #[test]
    fn upstreams_translations_are_embedded() {
        assert_eq!(lookup("de", "Preferences"), Some("Einstellungen"));
        assert_eq!(lookup("ar", "Preferences"), Some("التفضيلات"));
        assert!(lookup("pt-BR", "Search language").is_some());
        // the locales without their own translation (upstream LOCALE_BEST_MATCH)
        assert_eq!(
            lookup("zh-HK", "Preferences"),
            lookup("zh-Hant-TW", "Preferences")
        );
        assert_eq!(lookup("nl-BE", "Preferences"), lookup("nl", "Preferences"));
        // English has no catalog: the msgid is the text
        assert_eq!(lookup("en", "Preferences"), None);
        assert_eq!(tr("de", "a msgid nobody translated", "English"), "English");
        // every locale of the preferences has a catalog, except English
        for (tag, _) in LOCALE_NAMES.iter() {
            assert!(*tag == "en" || catalog(tag).is_some(), "{tag}");
        }
    }

    /// The msgids that are not written as `t(s="…")` in a template.
    const OTHER_MSGIDS: &[&str] = &[
        // the tabs (`category_label`) and the metadata (`meta_label`)
        "books",
        "shopping",
        "Stars",
        "Downloads",
        "Duration",
        "Score",
        // `routes::error_page`
        "This instance does not answer this request.",
        "The address may be mistyped, or the page has moved. Search for what you were looking for instead.",
        "Something went wrong",
        "The instance could not build this page. Try again in a moment.",
    ];

    /// The msgids of the templates (and whether they have a plural), of the
    /// answerers and [`OTHER_MSGIDS`].
    fn used_msgids() -> HashMap<String, bool> {
        fn templates(dir: &std::path::Path, texts: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    templates(&path, texts);
                } else {
                    texts.push(std::fs::read_to_string(path).unwrap());
                }
            }
        }
        let mut texts = Vec::new();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/templates");
        templates(std::path::Path::new(dir), &mut texts);
        let call = regex::Regex::new(r#"\bt\(s=(?:"([^"]*)"|'([^']*)')\s*(, p=|[,)])"#).unwrap();
        let mut msgids: HashMap<String, bool> = OTHER_MSGIDS
            .iter()
            .map(|msgid| (msgid.to_string(), false))
            .collect();
        for answerer in crate::answerers::list() {
            msgids.insert(answerer.name.to_string(), false);
            msgids.insert(answerer.description.to_string(), false);
        }
        for text in &texts {
            for found in call.captures_iter(text) {
                let msgid = found.get(1).or(found.get(2)).unwrap().as_str();
                *msgids.entry(msgid.to_string()).or_default() |= &found[3] == ", p=";
            }
        }
        msgids
    }

    #[test]
    fn every_text_of_miyami_is_translated_into_every_locale() {
        let upstream: Vec<Catalog> = PO_FILES
            .iter()
            .map(|(_, text, _)| Catalog::parse(text))
            .collect();
        let placeholder = regex::Regex::new(r"\{\w+\}|%\(\w+\)s").unwrap();
        let placeholders = |text: &str| {
            let mut found: Vec<String> = placeholder
                .find_iter(text)
                .map(|found| found.as_str().to_string())
                .collect();
            found.sort();
            found
        };
        // the texts that are no placeholder only ("{amount} {unit}") and
        // that upstream has no msgid for
        let own: Vec<(String, bool)> = used_msgids()
            .into_iter()
            .filter(|(msgid, _)| {
                placeholder
                    .replace_all(msgid, "")
                    .contains(|c: char| !c.is_whitespace())
            })
            .filter(|(msgid, _)| !upstream.iter().any(|catalog| catalog.get(msgid).is_some()))
            .collect();
        assert!(own.len() > 120, "{}", own.len());
        for ((dir, _, text), upstream) in PO_FILES.iter().zip(&upstream) {
            let catalog = Catalog::parse(text);
            let forms: usize = text
                .split_once("nplurals=")
                .and_then(|(_, rest)| rest.split(';').next()?.parse().ok())
                .unwrap_or_else(|| panic!("{dir}: no Plural-Forms"));
            // the same rule as upstream's file (pap has none)
            assert!(
                upstream.plural == catalog.plural || upstream.plural.is_empty(),
                "{dir}"
            );
            assert!((0..1000).all(|n| plural_index(&catalog.plural, n) < forms));
            for (msgid, plural) in &own {
                let Some(translated) = catalog.messages.get(msgid) else {
                    panic!("{dir}: no translation of {msgid:?}");
                };
                let wanted = if *plural { forms } else { 1 };
                assert_eq!(translated.len(), wanted, "{dir}: the forms of {msgid:?}");
            }
            for (msgid, translated) in &catalog.messages {
                for form in translated {
                    assert_eq!(
                        placeholders(form),
                        placeholders(msgid),
                        "{dir}: the placeholders of {msgid:?}"
                    );
                    assert!(!form.is_empty(), "{dir}: {msgid:?}");
                    // some are written with `| safe`
                    assert!(!form.contains(['<', '>', '&']), "{dir}: {form:?}");
                }
            }
        }
    }

    #[test]
    fn upstreams_translation_comes_before_miyamis() {
        for (dir, upstream, miyami) in PO_FILES {
            let upstream = Catalog::parse(upstream);
            for msgid in Catalog::parse(miyami).messages.keys() {
                if let Some(text) = upstream.get(msgid) {
                    assert_eq!(CATALOGS[dir].get(msgid), Some(text), "{dir}: {msgid}");
                }
            }
        }
        // a gap of upstream's translation is filled
        assert_eq!(lookup("ja", "Results"), Some("検索結果"));
    }

    #[test]
    fn a_day_is_written_like_the_locale_does() {
        let day = jiff::civil::Date::new(2026, 3, 5).unwrap();
        assert_eq!(format_day(day, "en"), "5 Mar 2026");
        assert_eq!(format_day(day, ""), "5 Mar 2026");
        assert_eq!(format_day(day, "de"), "05.03.2026");
        assert_eq!(format_day(day, "fr"), "05/03/2026");
        assert_eq!(format_day(day, "ar"), "5/3/2026");
        assert_eq!(format_day(day, "ja"), "2026/3/5");
        assert_eq!(format_day(day, "zh-Hans-CN"), "2026年3月5日");
        assert_eq!(format_day(day, "sv"), "2026-03-05");
        // only a few locales write ISO 8601 themselves
        let iso: Vec<&str> = LOCALE_NAMES
            .iter()
            .map(|(tag, _)| *tag)
            .filter(|tag| format_day(day, tag) == "2026-03-05")
            .collect();
        assert_eq!(iso.len(), 6, "{iso:?}");
    }

    #[test]
    fn the_browser_language_picks_a_locale() {
        assert_eq!(negotiate("de-DE,de;q=0.9,en;q=0.8"), Some("de"));
        assert_eq!(negotiate("en-US,en;q=0.5"), Some("en"));
        assert_eq!(negotiate("zh-TW"), Some("zh-Hant-TW"));
        assert_eq!(negotiate("zh"), Some("zh-Hans-CN"));
        assert_eq!(negotiate("fa"), Some("fa-IR"));
        assert_eq!(negotiate("pt-BR"), Some("pt-BR"));
        assert_eq!(negotiate("pt-PT"), Some("pt"));
        // the q-values, not the order; a language without a locale is skipped
        assert_eq!(negotiate("en;q=0.3, ar;q=0.9"), Some("ar"));
        assert_eq!(negotiate("gsw, de;q=0.5"), Some("de"));
        assert_eq!(negotiate("xx, *"), None);
        assert_eq!(negotiate(""), None);
    }

    #[test]
    fn the_direction_and_the_lang_of_a_page() {
        assert!(is_rtl("ar"));
        assert!(is_rtl("fa-IR"));
        assert!(is_rtl("he"));
        assert!(is_rtl("dv"));
        assert!(!is_rtl("de"));
        assert_eq!(html_lang("zh-Hans-CN"), "zh-CN");
        assert_eq!(html_lang("pt-BR"), "pt-BR");
        assert_eq!(html_lang("de"), "de");
    }

    #[test]
    fn the_t_function_translates_and_fills_in() {
        let call = |locale: &'static str, args: Value| {
            let args: HashMap<String, Value> = serde_json::from_value(args).unwrap();
            let previous = LOCALE.with(|cell| cell.replace(locale));
            let out = t_function(&args).unwrap();
            LOCALE.with(|cell| cell.set(previous));
            out.as_str().unwrap().to_string()
        };
        assert_eq!(call("de", json!({ "s": "Preferences" })), "Einstellungen");
        // a msgid without a translation is English
        assert_eq!(
            call("de", json!({ "s": "Not in upstream" })),
            "Not in upstream"
        );
        // miyami's English wording, upstream's translation
        assert_eq!(
            call(
                "en",
                json!({ "s": "Search for...", "en": "Search the web…" })
            ),
            "Search the web…"
        );
        assert_eq!(
            call(
                "de",
                json!({ "s": "Search for...", "en": "Search the web…" })
            ),
            "Suche nach..."
        );
        // plurals fall back to English's rule; numbers follow the locale
        let plural = |locale, n: u64| {
            call(
                locale,
                json!({ "s": "{n} engine", "p": "{n} engines", "n": n }),
            )
        };
        assert_eq!(plural("en", 1), "1 engine");
        assert_eq!(plural("en", 1234), "1,234 engines");
        assert_eq!(plural("de", 1), "1 Suchmaschine");
        assert_eq!(plural("de", 1234), "1.234 Suchmaschinen");
        assert_eq!(plural("ru", 22), "22 поисковика");
        assert_eq!(
            call(
                "de",
                json!({ "s": "{minutes} minute(s) ago", "minutes": 5 })
            ),
            "vor 5 Minute(n)"
        );
        assert_eq!(
            call(
                "en",
                json!({ "s": "Go to %(search_page)s.", "search_page": "x" })
            ),
            "Go to x."
        );
        // English in an Arabic page is isolated, a translation is not
        assert_eq!(
            call("ar", json!({ "s": "Not in upstream." })),
            "\u{2068}Not in upstream.\u{2069}"
        );
        assert_eq!(call("ar", json!({ "s": "Preferences" })), "التفضيلات");
        assert_eq!(call("ar", json!({ "s": "x", "en": "" })), "");
    }
}
