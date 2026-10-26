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
//!
//! **Localisation that ships (Phase 70f).** A template formats its arguments for the locale
//! (`{points:number}`, `{amount:currency:EUR}`, `{when:date}`, see [`crate::locale_format`]);
//! a plural entry with `ordinal: true` chooses by the locale's ordinal rules (1st, 2nd, 3rd);
//! [`Strings::set_locale`] switches the language while the game runs; and the pseudo-locale
//! [`PSEUDO_LOCALE`] answers every key with its default text accented, bracketed and 40%
//! longer ([`pseudo_localize`]), so a layout that truncates or a string left in code shows.
//! Translators work in PO or XLIFF files ([`crate::strings_exchange`]).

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

/// A plural entry's forms: `other` always, the rest as the language has them. With `ordinal`
/// the form is chosen by the language's ordinal rules (Phase 70f): `1st`, `2nd`, `3rd`, `4th`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluralForms {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ordinal: bool,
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
/// that isn't given stays as written. `{name:number}` and the other kinds of
/// [`crate::locale_format`] are put in as given; [`fill_for`] formats them for a locale.
pub fn fill(template: &str, args: &[(&str, &str)]) -> String {
    fill_in(None, template, args)
}

/// [`fill`], with `{name:number}`, `{name:currency:EUR}` and `{name:date}` formatted for
/// `locale` (Phase 70f).
pub fn fill_for(locale: &str, template: &str, args: &[(&str, &str)]) -> String {
    fill_in(Some(locale), template, args)
}

fn fill_in(locale: Option<&str>, template: &str, args: &[(&str, &str)]) -> String {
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
            let inside = &tail[1..end];
            let (name, spec) = match inside.split_once(':') {
                Some((name, spec)) => (name, Some(spec)),
                None => (inside, None),
            };
            match args.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => match (locale, spec) {
                    (Some(locale), Some(spec)) => out.push_str(
                        &crate::locale_format::format_argument(locale, value, spec)
                            .unwrap_or_else(|| (*value).to_owned()),
                    ),
                    _ => out.push_str(value),
                },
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

/// The pseudo-locale (Phase 70f): Windows' name for it. Every key is answered with the default
/// locale's text through [`pseudo_localize`].
pub const PSEUDO_LOCALE: &str = "qps-ploc";

/// Text as the pseudo-locale shows it: every ASCII letter accented, the whole in brackets and
/// padded to 40% longer, so text a layout cuts short loses its closing bracket and text that
/// never went through a string table stands out unaccented. Placeholders (`{name}`) and rich
/// text's tags (`[b]`) are kept as they are, so the result still fills and draws.
pub fn pseudo_localize(text: &str) -> String {
    const PLAIN: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const ACCENTED: &str = "\u{E1}\u{180}\u{E7}\u{F0}\u{E9}\u{192}\u{11D}\u{125}\u{ED}\u{135}\u{137}\u{13A}\u{271}\u{F1}\u{F6}\u{FE}\u{24B}\u{155}\u{161}\u{163}\u{FB}\u{1E7D}\u{175}\u{1E8B}\u{FD}\u{17E}\u{C5}\u{181}\u{C7}\u{D0}\u{C9}\u{191}\u{11C}\u{124}\u{CE}\u{134}\u{136}\u{139}\u{1E3E}\u{D1}\u{D6}\u{DE}\u{24A}\u{154}\u{160}\u{162}\u{DB}\u{1E7C}\u{174}\u{1E8A}\u{DD}\u{17D}";
    let accented: Vec<char> = ACCENTED.chars().collect();
    let mut out = String::from("[");
    let mut shown = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        // A placeholder or a tag passes through whole.
        let close = match c {
            '{' => Some('}'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(close) = close {
            out.push(c);
            for d in chars.by_ref() {
                out.push(d);
                if d == close {
                    break;
                }
            }
            continue;
        }
        match PLAIN.find(c) {
            Some(index) => out.push(accented[index]),
            None => out.push(c),
        }
        shown += 1;
    }
    // 40% longer than the text, the brackets included.
    let target = (shown * 14).div_ceil(10);
    let padding = target.saturating_sub(shown + 2);
    for i in 0..padding {
        out.push(if i % 2 == 0 { '\u{B7}' } else { '~' });
    }
    out.push(']');
    out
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

    /// Switches the run to `locale` (Phase 70f): every lookup from now on is in it. Its
    /// tables must already be loaded (the engine's `strings::set_locale` loads them); the
    /// pseudo-locale needs none.
    pub fn set_locale(&mut self, locale: &str) {
        self.locale = if locale.eq_ignore_ascii_case(PSEUDO_LOCALE) {
            PSEUDO_LOCALE.to_owned()
        } else {
            normalize_locale(locale)
        };
    }

    /// The locales the run's tables are for, the pseudo-locale last: what an options menu or
    /// the editor offers.
    pub fn locales(&self) -> Vec<String> {
        let mut locales: Vec<String> = self.tables.keys().cloned().collect();
        locales.push(PSEUDO_LOCALE.to_owned());
        locales
    }

    /// The text of `key` in the run's locale, filled from `args`; a plural entry by the
    /// `count` argument. A key no table has is answered with itself, and remembered.
    pub fn get(&mut self, key: &str, args: &[(&str, &str)]) -> String {
        if self.locale == PSEUDO_LOCALE {
            // The default locale's text, accented and longer, its arguments filled.
            let found = self.template(vec![self.default_locale.clone()], key, args);
            return match found {
                Some((_, template)) => {
                    fill_for(&self.default_locale, &pseudo_localize(&template), args)
                }
                None => {
                    self.missing.insert(key.to_owned());
                    key.to_owned()
                }
            };
        }
        match self.template(self.chain(), key, args) {
            Some((locale, template)) => fill_for(&locale, &template, args),
            None => {
                self.missing.insert(key.to_owned());
                key.to_owned()
            }
        }
    }

    /// The template `key` has in the first locale of `chain` that has it, with that locale; a
    /// plural entry's form chosen by the `count` argument.
    fn template(
        &self,
        chain: Vec<String>,
        key: &str,
        args: &[(&str, &str)],
    ) -> Option<(String, String)> {
        let found = chain.into_iter().find_map(|locale| {
            Some((
                locale.clone(),
                self.tables.get(&locale)?.entries.get(key)?.clone(),
            ))
        });
        let (locale, entry) = found?;
        let template = match &entry {
            StringEntry::Text(text) => text.as_str(),
            StringEntry::Plural(forms) => {
                let count = args
                    .iter()
                    .find(|(n, _)| *n == "count")
                    .and_then(|(_, v)| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let category = if forms.ordinal {
                    crate::locale_format::ordinal_category(&locale, count)
                } else {
                    plural_category(&locale, count)
                };
                forms.form(category)
            }
        };
        Some((locale.clone(), template.to_owned()))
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
    fn ordinals_numbers_and_dates_take_the_locales_forms() {
        let mut en = StringTable::default();
        en.entries.insert(
            "place".into(),
            StringEntry::Plural(PluralForms {
                ordinal: true,
                one: Some("{count}st".into()),
                two: Some("{count}nd".into()),
                few: Some("{count}rd".into()),
                other: "{count}th".into(),
                ..Default::default()
            }),
        );
        en.entries.insert(
            "score".into(),
            StringEntry::Text(
                "{points:number} points, {spent:currency:USD} on {when:date:long}".into(),
            ),
        );
        let mut de = StringTable::default();
        de.entries.insert(
            "score".into(),
            StringEntry::Text("{points:number} Punkte".into()),
        );
        let mut strings = Strings {
            tables: [("en".into(), en), ("de".into(), de)].into(),
            locale: "en".into(),
            default_locale: "en".into(),
            missing: Default::default(),
        };
        let places: Vec<String> = ["1", "2", "3", "4", "11", "12", "13", "22", "101"]
            .iter()
            .map(|n| strings.get("place", &[("count", n)]))
            .collect();
        assert_eq!(
            places,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "22nd", "101st"
            ]
        );
        let args = [
            ("points", "12500"),
            ("spent", "4.5"),
            ("when", "2026-10-26"),
        ];
        assert_eq!(
            strings.get("score", &args),
            "12,500 points, $4.50 on October 26, 2026"
        );
        // Switching language while running: the next lookup is German.
        strings.set_locale("de_DE");
        assert_eq!(strings.locale, "de-DE");
        assert_eq!(strings.get("score", &args), "12.500 Punkte");
        // Ordinals German has no table for fall back to English's, by English's rules.
        assert_eq!(strings.get("place", &[("count", "2")]), "2nd");
        // Unformatted, the argument goes in as it is.
        assert_eq!(fill("{n:number}", &[("n", "1234")]), "1234");
    }

    #[test]
    fn the_pseudo_locale_accents_brackets_and_lengthens() {
        assert_eq!(
            pseudo_localize("Start"),
            "[\u{160}\u{163}\u{E1}\u{155}\u{163}]"
        );
        // Placeholders and tags pass through; long text is padded to 40% longer.
        let long = pseudo_localize("Press {key} to [b]jump[/b] over the wall");
        assert!(long.contains("{key}") && long.contains("[b]") && long.contains("[/b]"));
        let plain = "Press  to jump over the wall".chars().count();
        assert!(long.chars().count() >= plain * 14 / 10, "{long}");
        let mut en = StringTable::default();
        en.entries
            .insert("hello".into(), StringEntry::Text("Hello, {name}".into()));
        let mut strings = Strings {
            tables: [("en".into(), en)].into(),
            locale: "en".into(),
            default_locale: "en".into(),
            missing: Default::default(),
        };
        strings.set_locale("QPS-PLOC");
        assert_eq!(strings.locale, PSEUDO_LOCALE);
        let shown = strings.get("hello", &[("name", "Ada")]);
        assert!(
            shown.starts_with("[\u{124}\u{E9}\u{13A}\u{13A}\u{F6}, Ada"),
            "{shown}"
        );
        assert!(shown.ends_with(']'));
        assert_eq!(strings.get("nowhere", &[]), "nowhere");
        assert!(strings.missing.contains("nowhere"));
        assert_eq!(strings.locales(), ["en", PSEUDO_LOCALE]);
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
