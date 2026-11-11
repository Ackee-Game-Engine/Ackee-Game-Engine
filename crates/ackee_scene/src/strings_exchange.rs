//! String tables to and from the files translators work in (Phase 70f): gettext PO and XLIFF
//! 2.0.
//!
//! An export holds every key of the project's default table, with its text as the source and
//! the locale's translation, where there is one, as the target; translators fill in the rest
//! in Poedit, Weblate, Crowdin or memoQ and send the file back, and an import reads every
//! target into the locale's table.
//!
//! - **PO.** Each entry's `msgctxt` is the key, `msgid` the source and `msgstr` the
//!   translation, with the key in a `#.` comment for the translator. A plural entry is
//!   `msgid` (the source's `one`) and `msgid_plural` (its `other`) with a `msgstr[n]` for each of
//!   the locale's plural categories in CLDR order, and the header's `Plural-Forms` gives the
//!   gettext rule for the languages [`crate::strings::plural_category`] knows. An ordinal
//!   entry is marked `#, ackee-ordinal`. Empty and fuzzy translations are not imported.
//! - **XLIFF 2.0.** A `<unit>` a key, its `<source>` and `<target>`; a plural entry is a unit a
//!   category, `key#one`, `key#few`, ... (and `key#ordinal#one` for an ordinal), since XLIFF
//!   has no plurals of its own.

use std::collections::BTreeMap;

use crate::strings::{PluralCategory, PluralForms, StringEntry, StringTable, language_of};

/// The CLDR plural categories `locale`'s language uses, in CLDR order (zero, one, two, few,
/// many, other), by ICU4X's cardinal or ordinal rules.
pub fn categories(locale: &str, ordinal: bool) -> Vec<PluralCategory> {
    use icu_plurals::PluralRules;
    let tag = locale.replace('_', "-");
    let prefs =
        icu_locale_core::Locale::try_from_str(&tag).unwrap_or(icu_locale_core::Locale::UNKNOWN);
    let rules = if ordinal {
        PluralRules::try_new_ordinal((&prefs).into())
    } else {
        PluralRules::try_new_cardinal((&prefs).into())
    };
    let Ok(rules) = rules else {
        return vec![PluralCategory::Other];
    };
    let has: Vec<icu_plurals::PluralCategory> = rules.categories().collect();
    use icu_plurals::PluralCategory as Icu;
    [
        (Icu::Zero, PluralCategory::Zero),
        (Icu::One, PluralCategory::One),
        (Icu::Two, PluralCategory::Two),
        (Icu::Few, PluralCategory::Few),
        (Icu::Many, PluralCategory::Many),
        (Icu::Other, PluralCategory::Other),
    ]
    .into_iter()
    .filter(|(icu, _)| has.contains(icu))
    .map(|(_, ours)| ours)
    .collect()
}

/// gettext's `Plural-Forms` for the languages the engine's plural rules know, written so the
/// `msgstr[n]` order is [`categories`]'s; `None` for the others.
fn gettext_plural_forms(locale: &str) -> Option<&'static str> {
    Some(match language_of(locale).as_str() {
        "en" | "de" | "nl" | "sv" | "da" | "nb" | "no" | "it" | "fi" | "et" | "ca" | "gl"
        | "tr" => "nplurals=2; plural=(n != 1);",
        "es" => "nplurals=3; plural=(n == 1 ? 0 : n != 0 && n % 1000000 == 0 ? 1 : 2);",
        "fr" | "pt" => {
            "nplurals=3; plural=(n == 0 || n == 1 ? 0 : n != 0 && n % 1000000 == 0 ? 1 : 2);"
        }
        // CLDR's fourth form, other, is for fractions, which gettext's whole n never reaches.
        "pl" => {
            "nplurals=4; plural=(n == 1 ? 0 : n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? 1 : 2);"
        }
        "ru" | "uk" => {
            "nplurals=4; plural=(n % 10 == 1 && n % 100 != 11 ? 0 : n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? 1 : 2);"
        }
        "ar" => {
            "nplurals=6; plural=(n == 0 ? 0 : n == 1 ? 1 : n == 2 ? 2 : n % 100 >= 3 && n % 100 <= 10 ? 3 : n % 100 >= 11 ? 4 : 5);"
        }
        "hi" | "bn" => "nplurals=2; plural=(n > 1);",
        "ja" | "zh" | "ko" | "th" | "vi" | "id" | "ms" => "nplurals=1; plural=0;",
        _ => return None,
    })
}

fn form(forms: &PluralForms, category: PluralCategory) -> Option<&str> {
    match category {
        PluralCategory::Zero => forms.zero.as_deref(),
        PluralCategory::One => forms.one.as_deref(),
        PluralCategory::Two => forms.two.as_deref(),
        PluralCategory::Few => forms.few.as_deref(),
        PluralCategory::Many => forms.many.as_deref(),
        PluralCategory::Other => Some(forms.other.as_str()),
    }
}

fn set_form(forms: &mut PluralForms, category: PluralCategory, text: String) {
    match category {
        PluralCategory::Zero => forms.zero = Some(text),
        PluralCategory::One => forms.one = Some(text),
        PluralCategory::Two => forms.two = Some(text),
        PluralCategory::Few => forms.few = Some(text),
        PluralCategory::Many => forms.many = Some(text),
        PluralCategory::Other => forms.other = text,
    }
}

fn category_name(category: PluralCategory) -> &'static str {
    match category {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

fn category_by_name(name: &str) -> Option<PluralCategory> {
    Some(match name {
        "zero" => PluralCategory::Zero,
        "one" => PluralCategory::One,
        "two" => PluralCategory::Two,
        "few" => PluralCategory::Few,
        "many" => PluralCategory::Many,
        "other" => PluralCategory::Other,
        _ => return None,
    })
}

// ----- PO -----------------------------------------------------------------------------------

/// A string as a PO literal's contents.
fn po_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn po_unescape(text: &str) -> String {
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
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The default table `source` (in `source_locale`) and `locale`'s `target` as a PO file for
/// translators: every key of the source, translated where the target has it.
pub fn to_po(
    source: &StringTable,
    source_locale: &str,
    target: &StringTable,
    locale: &str,
) -> String {
    let mut out = String::new();
    out.push_str("# Ackee Engine string table (Phase 70f).\n");
    out.push_str("msgid \"\"\nmsgstr \"\"\n");
    out.push_str("\"MIME-Version: 1.0\\n\"\n");
    out.push_str("\"Content-Type: text/plain; charset=UTF-8\\n\"\n");
    out.push_str("\"Content-Transfer-Encoding: 8bit\\n\"\n");
    out.push_str(&format!("\"Language: {}\\n\"\n", po_escape(locale)));
    out.push_str(&format!(
        "\"X-Source-Language: {}\\n\"\n",
        po_escape(source_locale)
    ));
    if let Some(rule) = gettext_plural_forms(locale) {
        out.push_str(&format!("\"Plural-Forms: {rule}\\n\"\n"));
    }
    for (key, entry) in &source.entries {
        out.push('\n');
        out.push_str(&format!("#. {key}\n"));
        let translated = target.entries.get(key);
        match entry {
            StringEntry::Text(text) => {
                out.push_str(&format!("msgctxt \"{}\"\n", po_escape(key)));
                out.push_str(&format!("msgid \"{}\"\n", po_escape(text)));
                let target = match translated {
                    Some(StringEntry::Text(t)) => t.as_str(),
                    _ => "",
                };
                out.push_str(&format!("msgstr \"{}\"\n", po_escape(target)));
            }
            StringEntry::Plural(forms) => {
                if forms.ordinal {
                    out.push_str("#, ackee-ordinal\n");
                }
                out.push_str(&format!("msgctxt \"{}\"\n", po_escape(key)));
                let singular = forms.one.as_deref().unwrap_or(&forms.other);
                out.push_str(&format!("msgid \"{}\"\n", po_escape(singular)));
                out.push_str(&format!("msgid_plural \"{}\"\n", po_escape(&forms.other)));
                for (n, category) in categories(locale, forms.ordinal).into_iter().enumerate() {
                    let text = match translated {
                        Some(StringEntry::Plural(t)) => form(t, category).unwrap_or(""),
                        _ => "",
                    };
                    out.push_str(&format!("msgstr[{n}] \"{}\"\n", po_escape(text)));
                }
            }
        }
    }
    out
}

/// What [`from_po`] read: the file's locale and its translations.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Imported {
    pub locale: String,
    pub table: StringTable,
}

/// A PO file's translations as a string table, and the locale its header names. Entries with
/// no translation, and fuzzy ones, are left out; a plural entry needs its `other` form.
pub fn from_po(text: &str) -> Result<Imported, String> {
    #[derive(Default)]
    struct Entry {
        context: Option<String>,
        id: Option<String>,
        plural: bool,
        strings: BTreeMap<usize, String>,
        fuzzy: bool,
        ordinal: bool,
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut current = Entry::default();
    // Which string a continuation line adds to.
    #[derive(Clone, Copy)]
    enum Field {
        Context,
        Id,
        Plural,
        Str(usize),
    }
    let mut field: Option<Field> = None;
    let quoted = |line: &str, number: usize| -> Result<String, String> {
        let line = line.trim();
        line.strip_prefix('"')
            .and_then(|l| l.strip_suffix('"'))
            .map(po_unescape)
            .ok_or_else(|| format!("line {number}: expected a quoted string"))
    };
    let flush = |current: &mut Entry, entries: &mut Vec<Entry>| {
        if current.id.is_some() {
            entries.push(std::mem::take(current));
        } else {
            *current = Entry::default();
        }
    };
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        let line = raw.trim();
        if line.is_empty() {
            flush(&mut current, &mut entries);
            field = None;
            continue;
        }
        if let Some(flags) = line.strip_prefix("#,") {
            // A new entry's flags come before its fields.
            if current.id.is_some() {
                flush(&mut current, &mut entries);
            }
            for flag in flags.split(',').map(str::trim) {
                current.fuzzy |= flag == "fuzzy";
                current.ordinal |= flag == "ackee-ordinal";
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let (keyword, rest) = match line.find(char::is_whitespace) {
            Some(at) => (&line[..at], &line[at..]),
            None => (line, ""),
        };
        if keyword.starts_with('"') {
            let more = quoted(line, number)?;
            match field {
                Some(Field::Context) => current.context.get_or_insert_default().push_str(&more),
                Some(Field::Id) => current.id.get_or_insert_default().push_str(&more),
                Some(Field::Plural) => {}
                Some(Field::Str(n)) => current.strings.entry(n).or_default().push_str(&more),
                None => return Err(format!("line {number}: a string with no keyword")),
            }
            continue;
        }
        let value = quoted(rest, number)?;
        match keyword {
            "msgctxt" => {
                if current.id.is_some() {
                    flush(&mut current, &mut entries);
                }
                current.context = Some(value);
                field = Some(Field::Context);
            }
            "msgid" => {
                if current.id.is_some() && current.context.is_none() {
                    flush(&mut current, &mut entries);
                }
                current.id = Some(value);
                field = Some(Field::Id);
            }
            "msgid_plural" => {
                current.plural = true;
                field = Some(Field::Plural);
            }
            "msgstr" => {
                current.strings.insert(0, value);
                field = Some(Field::Str(0));
            }
            other => {
                let n = other
                    .strip_prefix("msgstr[")
                    .and_then(|r| r.strip_suffix(']'))
                    .and_then(|n| n.parse::<usize>().ok())
                    .ok_or_else(|| format!("line {number}: unknown keyword `{other}`"))?;
                current.strings.insert(n, value);
                field = Some(Field::Str(n));
            }
        }
    }
    flush(&mut current, &mut entries);

    let mut imported = Imported::default();
    for entry in entries {
        let id = entry.id.unwrap_or_default();
        if id.is_empty() && entry.context.is_none() {
            // The header: the locale.
            let header = entry.strings.get(&0).cloned().unwrap_or_default();
            for line in header.lines() {
                if let Some(language) = line.strip_prefix("Language:") {
                    imported.locale = language.trim().to_owned();
                }
            }
            continue;
        }
        if entry.fuzzy {
            continue;
        }
        let key = entry.context.unwrap_or(id);
        if entry.plural {
            let mut forms = PluralForms {
                ordinal: entry.ordinal,
                ..Default::default()
            };
            let order = categories(&imported.locale, entry.ordinal);
            let mut has_other = false;
            for (n, category) in order.into_iter().enumerate() {
                if let Some(text) = entry.strings.get(&n).filter(|t| !t.is_empty()) {
                    has_other |= category == PluralCategory::Other;
                    set_form(&mut forms, category, text.clone());
                }
            }
            if has_other {
                imported
                    .table
                    .entries
                    .insert(key, StringEntry::Plural(forms));
            }
        } else if let Some(text) = entry.strings.get(&0).filter(|t| !t.is_empty()) {
            imported
                .table
                .entries
                .insert(key, StringEntry::Text(text.clone()));
        }
    }
    if imported.locale.is_empty() {
        return Err("the PO file's header names no Language".into());
    }
    Ok(imported)
}

// ----- XLIFF 2.0 ------------------------------------------------------------------------------

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// The default table `source` (in `source_locale`) and `locale`'s `target` as an XLIFF 2.0
/// file: a unit a key, a unit a plural category for plural entries.
pub fn to_xliff(
    source: &StringTable,
    source_locale: &str,
    target: &StringTable,
    locale: &str,
) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<xliff xmlns=\"urn:oasis:names:tc:xliff:document:2.0\" version=\"2.0\" srcLang=\"{}\" trgLang=\"{}\">\n",
        xml_escape(source_locale),
        xml_escape(locale)
    ));
    out.push_str("  <file id=\"strings\">\n");
    let mut unit = |id: &str, source: &str, target: Option<&str>| {
        out.push_str(&format!("    <unit id=\"{}\">\n", xml_escape(id)));
        let state = if target.is_some_and(|t| !t.is_empty()) {
            "translated"
        } else {
            "initial"
        };
        out.push_str(&format!("      <segment state=\"{state}\">\n"));
        out.push_str(&format!(
            "        <source>{}</source>\n",
            xml_escape(source)
        ));
        if let Some(target) = target.filter(|t| !t.is_empty()) {
            out.push_str(&format!(
                "        <target>{}</target>\n",
                xml_escape(target)
            ));
        }
        out.push_str("      </segment>\n    </unit>\n");
    };
    for (key, entry) in &source.entries {
        let translated = target.entries.get(key);
        match entry {
            StringEntry::Text(text) => {
                let target = match translated {
                    Some(StringEntry::Text(t)) => Some(t.as_str()),
                    _ => None,
                };
                unit(key, text, target);
            }
            StringEntry::Plural(forms) => {
                let kind = if forms.ordinal { "#ordinal" } else { "" };
                for category in categories(locale, forms.ordinal) {
                    let source = form(forms, category).unwrap_or(&forms.other);
                    let target = match translated {
                        Some(StringEntry::Plural(t)) => form(t, category),
                        _ => None,
                    };
                    let id = format!("{key}{kind}#{}", category_name(category));
                    unit(&id, source, target);
                }
            }
        }
    }
    out.push_str("  </file>\n</xliff>\n");
    out
}

/// An XLIFF 1.2 or 2.0 file's targets as a string table, and its target language. Units with
/// no target are left out; `key#one` units gather into plural entries (`key#ordinal#one` into
/// ordinal ones), which need their `other` form.
pub fn from_xliff(text: &str) -> Result<Imported, String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    let mut imported = Imported::default();
    let mut unit: Option<String> = None;
    let mut in_target = false;
    let mut target = String::new();
    let mut found: Vec<(String, String)> = Vec::new();
    let attribute = |element: &quick_xml::events::BytesStart<'_>, name: &[u8]| {
        element
            .attributes()
            .flatten()
            .find(|a| a.key.local_name().as_ref() == name)
            .and_then(|a| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
    };
    loop {
        match reader.read_event() {
            Err(error) => {
                return Err(format!(
                    "XLIFF at byte {}: {error}",
                    reader.buffer_position()
                ));
            }
            Ok(Event::Eof) => break,
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                match element.local_name().as_ref() {
                    b"xliff" => {
                        if let Some(language) = attribute(&element, b"trgLang") {
                            imported.locale = language;
                        }
                    }
                    // XLIFF 1.2 names the language on each file.
                    b"file" => {
                        if let Some(language) = attribute(&element, b"target-language") {
                            imported.locale = language;
                        }
                    }
                    b"unit" | b"trans-unit" => unit = attribute(&element, b"id"),
                    b"target" => {
                        in_target = true;
                        target.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(content)) if in_target => {
                let text = content
                    .xml_content(quick_xml::XmlVersion::Implicit1_0)
                    .map_err(|e| format!("XLIFF text: {e}"))?;
                target.push_str(&text);
            }
            Ok(Event::GeneralRef(reference)) if in_target => {
                let name = reference
                    .decode()
                    .map_err(|e| format!("XLIFF reference: {e}"))?;
                let resolved = match name.as_ref() {
                    "amp" => "&".to_owned(),
                    "lt" => "<".to_owned(),
                    "gt" => ">".to_owned(),
                    "quot" => "\"".to_owned(),
                    "apos" => "'".to_owned(),
                    other => match reference.resolve_char_ref() {
                        Ok(Some(c)) => c.to_string(),
                        _ => format!("&{other};"),
                    },
                };
                target.push_str(&resolved);
            }
            Ok(Event::CData(content)) if in_target => {
                target.push_str(&String::from_utf8_lossy(&content));
            }
            Ok(Event::End(element)) => match element.local_name().as_ref() {
                b"target" => {
                    in_target = false;
                    if let Some(id) = &unit
                        && !target.is_empty()
                    {
                        found.push((id.clone(), std::mem::take(&mut target)));
                    }
                }
                b"unit" | b"trans-unit" => unit = None,
                _ => {}
            },
            Ok(_) => {}
        }
    }
    if imported.locale.is_empty() {
        return Err("the XLIFF file names no target language".into());
    }
    let mut plurals: BTreeMap<String, PluralForms> = BTreeMap::new();
    for (id, text) in found {
        let mut parts = id.rsplitn(2, '#');
        let (last, rest) = (parts.next().unwrap_or(""), parts.next());
        match (rest, category_by_name(last)) {
            (Some(rest), Some(category)) => {
                let (key, ordinal) = match rest.strip_suffix("#ordinal") {
                    Some(key) => (key, true),
                    None => (rest, false),
                };
                let forms = plurals
                    .entry(key.to_owned())
                    .or_insert_with(|| PluralForms {
                        ordinal,
                        ..Default::default()
                    });
                set_form(forms, category, text);
            }
            _ => {
                imported.table.entries.insert(id, StringEntry::Text(text));
            }
        }
    }
    for (key, forms) in plurals {
        if !forms.other.is_empty() {
            imported
                .table
                .entries
                .insert(key, StringEntry::Plural(forms));
        }
    }
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> (StringTable, StringTable) {
        let mut en = StringTable::default();
        en.entries
            .insert("menu.start".into(), StringEntry::Text("Start".into()));
        en.entries.insert(
            "quote".into(),
            StringEntry::Text("He said \"go\" & <ran>\nfast".into()),
        );
        en.entries.insert(
            "coins".into(),
            StringEntry::Plural(PluralForms {
                one: Some("{count} coin".into()),
                other: "{count} coins".into(),
                ..Default::default()
            }),
        );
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
        let mut pl = StringTable::default();
        pl.entries
            .insert("menu.start".into(), StringEntry::Text("Start gry".into()));
        pl.entries.insert(
            "quote".into(),
            StringEntry::Text("Powiedział \"idź\" & <biegł>\nszybko".into()),
        );
        pl.entries.insert(
            "coins".into(),
            StringEntry::Plural(PluralForms {
                one: Some("{count} moneta".into()),
                few: Some("{count} monety".into()),
                many: Some("{count} monet".into()),
                other: "{count} monety".into(),
                ..Default::default()
            }),
        );
        pl.entries.insert(
            "place".into(),
            StringEntry::Plural(PluralForms {
                ordinal: true,
                other: "{count}.".into(),
                ..Default::default()
            }),
        );
        (en, pl)
    }

    #[test]
    fn categories_come_in_cldr_order() {
        use PluralCategory::*;
        assert_eq!(categories("en", false), [One, Other]);
        assert_eq!(categories("pl", false), [One, Few, Many, Other]);
        assert_eq!(categories("ar", false), [Zero, One, Two, Few, Many, Other]);
        assert_eq!(categories("ja", false), [Other]);
        assert_eq!(categories("en", true), [One, Two, Few, Other]);
    }

    #[test]
    fn gettext_plural_forms_have_a_form_for_each_cldr_category() {
        for locale in [
            "en", "de", "tr", "es", "fr", "pt", "pl", "ru", "uk", "ar", "hi", "bn", "ja", "zh",
            "ko", "th",
        ] {
            let rule = gettext_plural_forms(locale).unwrap();
            let forms: usize = rule
                .trim_start_matches("nplurals=")
                .split(';')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(forms, categories(locale, false).len(), "{locale}");
        }
    }

    #[test]
    fn po_round_trips_a_translation() {
        let (en, pl) = tables();
        let po = to_po(&en, "en", &pl, "pl");
        assert!(po.contains("\"Language: pl\\n\""), "{po}");
        assert!(po.contains("Plural-Forms: nplurals=4;"), "{po}");
        assert!(po.contains("msgctxt \"menu.start\"\nmsgid \"Start\"\nmsgstr \"Start gry\""));
        assert!(
            po.contains("msgid \"He said \\\"go\\\" & <ran>\\nfast\""),
            "{po}"
        );
        // Polish has four cardinal categories, in CLDR order.
        assert!(po.contains("msgstr[0] \"{count} moneta\"\nmsgstr[1] \"{count} monety\"\nmsgstr[2] \"{count} monet\"\nmsgstr[3] \"{count} monety\""), "{po}");
        assert!(po.contains("#, ackee-ordinal"));
        let back = from_po(&po).unwrap();
        assert_eq!(back.locale, "pl");
        assert_eq!(back.table, pl);
        // An untranslated export imports nothing; a fuzzy entry is left out.
        let empty = from_po(&to_po(&en, "en", &StringTable::default(), "pl")).unwrap();
        assert!(empty.table.entries.is_empty());
        let fuzzy = po.replace("msgctxt \"menu.start\"", "#, fuzzy\nmsgctxt \"menu.start\"");
        assert!(
            !from_po(&fuzzy)
                .unwrap()
                .table
                .entries
                .contains_key("menu.start")
        );
    }

    #[test]
    fn po_continuation_lines_join() {
        let po = "msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n\nmsgctxt \"long\"\nmsgid \"\"\n\"A long \"\n\"line\"\nmsgstr \"\"\n\"Eine lange \"\n\"Zeile\"\n";
        let imported = from_po(po).unwrap();
        assert_eq!(imported.locale, "de");
        assert_eq!(
            imported.table.entries["long"],
            StringEntry::Text("Eine lange Zeile".into())
        );
        assert!(from_po("msgid \"x\"\nmsgstr \"y\"\n").is_err(), "no header");
    }

    #[test]
    fn xliff_round_trips_a_translation() {
        let (en, pl) = tables();
        let xliff = to_xliff(&en, "en", &pl, "pl");
        assert!(xliff.contains("trgLang=\"pl\""));
        assert!(xliff.contains("<unit id=\"coins#few\">"), "{xliff}");
        assert!(
            xliff.contains("<unit id=\"place#ordinal#other\">"),
            "{xliff}"
        );
        assert!(xliff.contains("&amp; &lt;ran&gt;"), "{xliff}");
        let back = from_xliff(&xliff).unwrap();
        assert_eq!(back.locale, "pl");
        assert_eq!(back.table, pl);
        // XLIFF 1.2, as older tools write it.
        let old = r#"<?xml version="1.0"?><xliff version="1.2"><file source-language="en" target-language="ja" datatype="plaintext" original="strings"><body><trans-unit id="menu.start"><source>Start</source><target>&#38283;&#22987;</target></trans-unit></body></file></xliff>"#;
        let imported = from_xliff(old).unwrap();
        assert_eq!(imported.locale, "ja");
        assert_eq!(
            imported.table.entries["menu.start"],
            StringEntry::Text("\u{958B}\u{59CB}".into())
        );
    }
}
