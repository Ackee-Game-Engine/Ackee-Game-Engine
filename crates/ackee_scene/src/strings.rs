//! Localisation (Phase 59d): string tables per locale, plural forms by the CLDR's rules, and
//! the locale a run is in.
//!
//! A project's strings live in `strings/<locale>.ron` under the asset directory:
//!
//! ```ron
//! {
//!     "menu.start": "Start",
//!     "coins": (one: "{count} coin", other: "{count} coins"),
//!     "greeting": "Hello, {name}!",
//! }
//! ```
//!
//! [`Strings::get`] looks a key up in the run's locale, then its language (`pt` for `pt-BR`),
//! then the project's default locale, and fills `{name}` from the arguments. A plural entry
//! chooses its form from the `count` argument by the locale's rule ([`plural_category`]). A
//! key nowhere is answered with itself and remembered, so a run can say what it missed.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The directory string tables live in, under the asset directory.
pub const STRINGS_DIR: &str = "strings";

/// The CLDR plural categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

/// The plural category of `n` in a locale's language, by the CLDR rules (Unicode CLDR 44) for
/// the languages listed; every other language has only `Other`, the rule of Japanese,
/// Chinese, Korean and others. `n` is the count as written: an integer is `i` with no visible
/// fraction digits.
pub fn plural_category(locale: &str, n: f64) -> PluralCategory {
    use PluralCategory::*;
    let language = language_of(locale);
    let n = n.abs();
    let integer = n.fract() == 0.0;
    let i = n.trunc() as u64;
    let (i10, i100) = (i % 10, i % 100);
    match language.as_str() {
        // one: i = 1 and v = 0.
        "en" | "de" | "nl" | "sv" | "da" | "nb" | "no" | "it" | "fi" | "et" | "ca" | "gl" => {
            if integer && i == 1 {
                One
            } else {
                Other
            }
        }
        // one: n = 1; many: e = 0 and i != 0 and i % 1000000 = 0 and v = 0 (not reached for
        // counts a game shows); the rest other.
        "es" => {
            if n == 1.0 {
                One
            } else {
                Other
            }
        }
        // one: i = 0,1; many as Spanish's; other.
        "fr" | "pt" => {
            if i == 0 || i == 1 {
                One
            } else {
                Other
            }
        }
        // one: i = 1 and v = 0; few: v = 0 and i % 10 = 2..4 and i % 100 != 12..14; many: v =
        // 0 and the rest of the integers; other: fractions.
        "pl" => {
            if !integer {
                Other
            } else if i == 1 {
                One
            } else if (2..=4).contains(&i10) && !(12..=14).contains(&i100) {
                Few
            } else {
                Many
            }
        }
        // one: v = 0 and i % 10 = 1 and i % 100 != 11; few: v = 0 and i % 10 = 2..4 and i %
        // 100 != 12..14; many: v = 0 and the rest; other: fractions.
        "ru" | "uk" => {
            if !integer {
                Other
            } else if i10 == 1 && i100 != 11 {
                One
            } else if (2..=4).contains(&i10) && !(12..=14).contains(&i100) {
                Few
            } else {
                Many
            }
        }
        // zero: n = 0; one: n = 1; two: n = 2; few: n % 100 = 3..10; many: n % 100 = 11..99;
        // other.
        "ar" => {
            if !integer {
                Other
            } else if i == 0 {
                Zero
            } else if i == 1 {
                One
            } else if i == 2 {
                Two
            } else if (3..=10).contains(&i100) {
                Few
            } else if (11..=99).contains(&i100) {
                Many
            } else {
                Other
            }
        }
        // one: n = 0,1 (and fractions between); other.
        "hi" | "bn" => {
            if n <= 1.0 {
                One
            } else {
                Other
            }
        }
        _ => Other,
    }
}

/// The language of a locale: `pt` for `pt-BR` or `pt_BR.UTF-8`, lowercased.
pub fn language_of(locale: &str) -> String {
    locale
        .split(['-', '_', '.'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// A locale tag tidied: `pt_BR.UTF-8` is `pt-BR`.
pub fn normalize_locale(locale: &str) -> String {
    let base = locale.split(['.', '@']).next().unwrap_or("");
    let mut parts = base.split(['-', '_']);
    let language = parts.next().unwrap_or("").to_ascii_lowercase();
    match parts.next() {
        Some(region) if !region.is_empty() => format!("{language}-{}", region.to_ascii_uppercase()),
        _ => language,
    }
}

/// The locale to run in: `--locale <tag>` or `-language <steam name>` on the command line
/// (Steam passes the latter), else `LC_ALL`, `LC_MESSAGES` or `LANG`, else `None`.
pub fn locale_from(args: &[String], env: impl Fn(&str) -> Option<String>) -> Option<String> {
    for pair in args.windows(2) {
        match pair[0].as_str() {
            "--locale" => return Some(normalize_locale(&pair[1])),
            "-language" | "--language" => return steam_locale(&pair[1]).map(str::to_owned),
            _ => {}
        }
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| env(name))
        .find(|value| !value.is_empty() && value != "C" && value != "POSIX")
        .map(|value| normalize_locale(&value))
}

/// Steam's language names as locale tags.
pub fn steam_locale(name: &str) -> Option<&'static str> {
    Some(match name {
        "english" => "en",
        "french" => "fr",
        "german" => "de",
        "spanish" => "es",
        "latam" => "es-419",
        "italian" => "it",
        "polish" => "pl",
        "russian" => "ru",
        "ukrainian" => "uk",
        "portuguese" => "pt",
        "brazilian" => "pt-BR",
        "arabic" => "ar",
        "japanese" => "ja",
        "koreana" => "ko",
        "schinese" => "zh-CN",
        "tchinese" => "zh-TW",
        "dutch" => "nl",
        "swedish" => "sv",
        "danish" => "da",
        "norwegian" => "nb",
        "finnish" => "fi",
        "turkish" => "tr",
        _ => return None,
    })
}

/// One entry of a table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StringEntry {
    Text(String),
    Plural(PluralForms),
}

/// A plural entry's forms: `other` always, the rest as the language has them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluralForms {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub two: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub few: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub many: Option<String>,
    pub other: String,
}

impl PluralForms {
    pub fn form(&self, category: PluralCategory) -> &str {
        let chosen = match category {
            PluralCategory::Zero => &self.zero,
            PluralCategory::One => &self.one,
            PluralCategory::Two => &self.two,
            PluralCategory::Few => &self.few,
            PluralCategory::Many => &self.many,
            PluralCategory::Other => &None,
        };
        chosen.as_deref().unwrap_or(&self.other)
    }
}

/// One locale's strings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StringTable {
    pub entries: BTreeMap<String, StringEntry>,
}

/// Replaces `{name}` with the argument of that name; `{{` and `}}` are braces. An argument
/// that isn't given stays as written.
pub fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push(tail.as_bytes()[0] as char);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('{')
            && let Some(end) = tail.find('}')
        {
            let name = &tail[1..end];
            match args.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => out.push_str(value),
                None => out.push_str(&tail[..=end]),
            }
            rest = &tail[end + 1..];
            continue;
        }
        out.push(tail.as_bytes()[0] as char);
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

impl StringTable {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("strings serialize")
    }
}

/// The run's strings: every table loaded, the locale, and the keys asked for that no table
/// had.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Strings {
    pub tables: BTreeMap<String, StringTable>,
    pub locale: String,
    /// The project's own locale, the last place a key is looked for.
    pub default_locale: String,
    pub missing: BTreeSet<String>,
}

impl Strings {
    /// The locales a key is looked up in, in order.
    pub fn chain(&self) -> Vec<String> {
        let mut chain = vec![self.locale.clone()];
        let language = language_of(&self.locale);
        if language != self.locale {
            chain.push(language);
        }
        if !chain.contains(&self.default_locale) {
            chain.push(self.default_locale.clone());
        }
        chain
    }

    /// The text of `key` in the run's locale, filled from `args`; a plural entry by the
    /// `count` argument. A key no table has is answered with itself, and remembered.
    pub fn get(&mut self, key: &str, args: &[(&str, &str)]) -> String {
        let found = self.chain().into_iter().find_map(|locale| {
            Some((
                locale.clone(),
                self.tables.get(&locale)?.entries.get(key)?.clone(),
            ))
        });
        let Some((locale, entry)) = found else {
            self.missing.insert(key.to_owned());
            return key.to_owned();
        };
        let template = match &entry {
            StringEntry::Text(text) => text.as_str(),
            StringEntry::Plural(forms) => {
                let count = args
                    .iter()
                    .find(|(n, _)| *n == "count")
                    .and_then(|(_, v)| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                forms.form(plural_category(&locale, count))
            }
        };
        fill(template, args)
    }

    /// Keys the default locale has that `locale`'s table (or its language's) lacks: what the
    /// cook reports.
    pub fn untranslated(&self, locale: &str) -> Vec<String> {
        let Some(default) = self.tables.get(&self.default_locale) else {
            return Vec::new();
        };
        let has = |key: &String| {
            [locale.to_owned(), language_of(locale)].iter().any(|l| {
                self.tables
                    .get(l)
                    .is_some_and(|t| t.entries.contains_key(key))
            })
        };
        default
            .entries
            .keys()
            .filter(|k| !has(k))
            .cloned()
            .collect()
    }
}

/// The string keys a source file asks for, in order of first appearance: the first argument of
/// the SDKs' `text("…"` and `text_count("…"` (Rust's `ctx.text`, C++'s `text`), of
/// `text_get("…"` (the C API) and `text!("…"`, and the `key: "…"` of a graph's `text_get` node.
/// What `ackee strings extract` gathers.
pub fn extract_keys(source: &str) -> Vec<String> {
    // A marker and whether it must start a name (so `ui_text("` is not `text("`).
    const MARKERS: [(&str, bool); 5] = [
        ("text(\"", true),
        ("text_count(\"", true),
        ("text_get(\"", true),
        ("text!(\"", true),
        ("text_get\", key: \"", false),
    ];
    let mut found: Vec<(usize, &str)> = Vec::new();
    for (marker, starts_name) in MARKERS {
        let mut from = 0;
        while let Some(at) = source[from..].find(marker).map(|at| at + from) {
            from = at + marker.len();
            let before = source[..at].chars().next_back();
            if starts_name && before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let tail = &source[from..];
            if let Some(end) = tail.find('"') {
                let key = &tail[..end];
                if !key.is_empty() && !key.contains('\\') {
                    found.push((at, key));
                }
            }
        }
    }
    found.sort_by_key(|(at, _)| *at);
    let mut keys: Vec<String> = Vec::new();
    for (_, key) in found {
        if !keys.iter().any(|k| k == key) {
            keys.push(key.to_owned());
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use PluralCategory::*;

    #[test]
    fn plural_forms_follow_the_cldr_for_english_polish_and_arabic() {
        let en: Vec<_> = [0.0, 1.0, 2.0, 1.5]
            .iter()
            .map(|&n| plural_category("en-GB", n))
            .collect();
        assert_eq!(en, [Other, One, Other, Other]);
        let pl: Vec<_> = [1.0, 2.0, 4.0, 5.0, 12.0, 22.0, 25.0, 112.0, 1.5]
            .iter()
            .map(|&n| plural_category("pl", n))
            .collect();
        assert_eq!(pl, [One, Few, Few, Many, Many, Few, Many, Many, Other]);
        let ar: Vec<_> = [
            0.0, 1.0, 2.0, 3.0, 10.0, 11.0, 99.0, 100.0, 102.0, 103.0, 111.0,
        ]
        .iter()
        .map(|&n| plural_category("ar", n))
        .collect();
        assert_eq!(
            ar,
            [
                Zero, One, Two, Few, Few, Many, Many, Other, Other, Few, Many
            ]
        );
        assert_eq!(plural_category("ru", 21.0), One);
        assert_eq!(plural_category("fr", 0.0), One);
        assert_eq!(plural_category("ja", 1.0), Other);
    }

    #[test]
    fn keys_fall_back_through_the_language_to_the_default() {
        let mut strings = Strings {
            locale: "pl-PL".into(),
            default_locale: "en".into(),
            ..Default::default()
        };
        strings.tables.insert(
            "en".into(),
            StringTable::parse(r#"{"coins": (one: "{count} coin", other: "{count} coins"), "hi": "Hello, {name}!", "only.en": "English"}"#).unwrap(),
        );
        strings.tables.insert(
            "pl".into(),
            StringTable::parse(r#"{"coins": (one: "{count} moneta", few: "{count} monety", many: "{count} monet", other: "{count} monety"), "hi": "Cześć, {name}!"}"#).unwrap(),
        );
        assert_eq!(strings.get("coins", &[("count", "1")]), "1 moneta");
        assert_eq!(strings.get("coins", &[("count", "3")]), "3 monety");
        assert_eq!(strings.get("coins", &[("count", "25")]), "25 monet");
        assert_eq!(strings.get("hi", &[("name", "Ada")]), "Cześć, Ada!");
        assert_eq!(
            strings.get("only.en", &[]),
            "English",
            "the default locale's"
        );
        assert_eq!(strings.get("nowhere", &[]), "nowhere");
        assert!(strings.missing.contains("nowhere"));
        assert_eq!(strings.untranslated("pl"), ["only.en"]);
    }

    #[test]
    fn templates_fill_and_escape() {
        assert_eq!(fill("{a} and {b}", &[("a", "1"), ("b", "2")]), "1 and 2");
        assert_eq!(fill("{{literal}} {missing}", &[]), "{literal} {missing}");
    }

    #[test]
    fn the_locale_comes_from_the_command_line_then_the_environment() {
        let env = |name: &str| (name == "LANG").then(|| "pt_BR.UTF-8".to_owned());
        assert_eq!(locale_from(&[], env), Some("pt-BR".into()));
        assert_eq!(
            locale_from(&["-language".into(), "polish".into()], env),
            Some("pl".into())
        );
        assert_eq!(
            locale_from(&["--locale".into(), "ar_EG".into()], env),
            Some("ar-EG".into())
        );
        assert_eq!(locale_from(&[], |_| Some("C".into())), None);
    }

    #[test]
    fn keys_are_extracted_from_both_languages_and_graphs() {
        let source = r#"
            let a = ctx.text("menu.start", &[]);
            ui_text(pos, 30, text_get("menu.quit", {}));
            (type: "text_get", key: "hud.coins")
            ctx.text_count("hud.lives", 3);
            ctx.ui_text("not.a.key");
            ctx.text("menu.start", &[]);
        "#;
        assert_eq!(
            extract_keys(source),
            ["menu.start", "menu.quit", "hud.coins", "hud.lives"]
        );
    }
}
