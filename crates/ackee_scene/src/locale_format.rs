//! Numbers, dates, currencies and ordinals by locale (Phase 70f), from ICU4X's CLDR data.
//!
//! A string table's template can format its arguments for the run's locale:
//!
//! ```ron
//! {
//!     "score": "Score: {points:number}",
//!     "price": "{amount:currency:EUR}",
//!     "saved": "Saved on {when:date}",
//!     "accuracy": "{hit:number:1}% hit",
//!     "place": (ordinal: true, one: "{count}st", two: "{count}nd", few: "{count}rd", other: "{count}th"),
//! }
//! ```
//!
//! `{name:number}` groups and separates digits as the locale does (`1,234.5` in English,
//! `1.234,5` in German, `१,२३४.५` where a locale writes its own digits), `{name:number:2}` with
//! two digits after the separator; `{name:currency:EUR}` is an amount of an ISO 4217 currency,
//! with the symbol where the locale puts it and the currency's own fraction digits;
//! `{name:date}`, `{name:date:short}` and `{name:date:long}` turn an ISO date (`2026-10-26`)
//! into the locale's. An argument that is not a number or a date is put in as it is.
//!
//! A plural entry marked `ordinal: true` chooses its form by the locale's *ordinal* rules
//! (CLDR's: English's 1st, 2nd, 3rd and 4th, 11th to 13th; Welsh has six) rather than its
//! cardinal ones.
//!
//! All of it is ICU4X 2.3's compiled data (Unicode-3.0), pure Rust; a locale ICU4X has no
//! data for falls back as CLDR says, to its language and then to the root locale.

use fixed_decimal::Decimal;
use icu_locale_core::Locale;

use crate::strings::PluralCategory;

/// The locale as ICU4X takes it, or the root locale for a tag it can't read.
fn locale(tag: &str) -> Locale {
    Locale::try_from_str(&tag.replace('_', "-")).unwrap_or(Locale::UNKNOWN)
}

/// A decimal number written plainly (`-1234.5`), as ICU4X takes it.
fn decimal(value: &str) -> Option<Decimal> {
    Decimal::try_from_str(value.trim()).ok()
}

/// `value` (a decimal number, written plainly: `1234.5`) as `locale` writes it, with
/// `fraction_digits` after the separator when given (rounded half to even, or padded with
/// zeros); `None` for a value that is not a number.
pub fn format_number(tag: &str, value: &str, fraction_digits: Option<u8>) -> Option<String> {
    let mut number = decimal(value)?;
    if let Some(digits) = fraction_digits {
        let position = -i16::from(digits);
        number.round(position);
        number.absolute.pad_end(position);
    }
    let formatter =
        icu_decimal::DecimalFormatter::try_new((&locale(tag)).into(), Default::default()).ok()?;
    Some(formatter.format(&number).to_string())
}

/// An amount (`19.99`) of the ISO 4217 currency `code` (`EUR`) as `locale` writes it: its
/// symbol where the locale puts it, and the currency's own fraction digits; `None` for an
/// amount that is not a number or a code that is not three letters.
pub fn format_currency(tag: &str, value: &str, code: &str) -> Option<String> {
    use icu_experimental::dimension::currency::CurrencyType;
    use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
    let number = decimal(value)?;
    let currency = CurrencyType::try_from_str(&code.to_ascii_lowercase()).ok()?;
    let formatter =
        CurrencyFormatter::try_new_symbol((&locale(tag)).into(), currency, Default::default())
            .ok()?;
    Some(formatter.format_fixed_decimal(&number).to_string())
}

/// How long a date is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateLength {
    /// Numeric: `10/26/26`.
    Short,
    /// Abbreviated: `Oct 26, 2026`.
    #[default]
    Medium,
    /// Spelled out: `October 26, 2026`.
    Long,
}

/// An ISO date (`2026-10-26`) as `locale` writes it, in the locale's own calendar where it
/// has one by default; `None` for anything that is not a date.
pub fn format_date(tag: &str, iso: &str, length: DateLength) -> Option<String> {
    use icu_datetime::fieldsets::YMD;
    let mut parts = iso.trim().splitn(3, '-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    let date = icu_datetime::input::Date::try_new_iso(year, month, day).ok()?;
    let fields = match length {
        DateLength::Short => YMD::short(),
        DateLength::Medium => YMD::medium(),
        DateLength::Long => YMD::long(),
    };
    let formatter = icu_datetime::DateTimeFormatter::try_new((&locale(tag)).into(), fields).ok()?;
    Some(formatter.format(&date).to_string())
}

fn category(category: icu_plurals::PluralCategory) -> PluralCategory {
    use icu_plurals::PluralCategory as Icu;
    match category {
        Icu::Zero => PluralCategory::Zero,
        Icu::One => PluralCategory::One,
        Icu::Two => PluralCategory::Two,
        Icu::Few => PluralCategory::Few,
        Icu::Many => PluralCategory::Many,
        _ => PluralCategory::Other,
    }
}

/// The CLDR ordinal category of `n` in `locale`: English's `one` for 1st, 21st and 101st,
/// `two` for 2nd, `few` for 3rd, `other` for 4th and 11th to 13th.
pub fn ordinal_category(tag: &str, n: f64) -> PluralCategory {
    let Ok(rules) = icu_plurals::PluralRules::try_new_ordinal((&locale(tag)).into()) else {
        return PluralCategory::Other;
    };
    // Ordinals are whole numbers; a fraction is read as its whole part.
    let whole = n.trunc();
    if !whole.is_finite() || whole.abs() > 9.0e15 {
        return PluralCategory::Other;
    }
    category(rules.category_for(whole as i64))
}

/// A template's `{name:kind…}` filled from `value` for `locale`: a number, a currency or a
/// date (see the module); `None` for a kind there isn't, or a value it can't read.
pub fn format_argument(tag: &str, value: &str, spec: &str) -> Option<String> {
    let mut parts = spec.split(':');
    match (parts.next()?, parts.next()) {
        ("number", None) => format_number(tag, value, None),
        ("number", Some(digits)) => format_number(tag, value, Some(digits.parse().ok()?)),
        ("currency", Some(code)) => format_currency(tag, value, code),
        ("date", length) => {
            let length = match length {
                None | Some("medium") => DateLength::Medium,
                Some("short") => DateLength::Short,
                Some("long") => DateLength::Long,
                Some(_) => return None,
            };
            format_date(tag, value, length)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_group_and_separate_as_the_locale_does() {
        assert_eq!(
            format_number("en", "1234567.5", None).unwrap(),
            "1,234,567.5"
        );
        assert_eq!(
            format_number("de", "1234567.5", None).unwrap(),
            "1.234.567,5"
        );
        assert_eq!(
            format_number("fr", "1234.5", None).unwrap(),
            "1\u{202F}234,5"
        );
        assert_eq!(
            format_number("en-IN", "1234567", None).unwrap(),
            "12,34,567"
        );
        assert_eq!(format_number("en", "2.5", Some(2)).unwrap(), "2.50");
        assert_eq!(format_number("en", "2.345", Some(1)).unwrap(), "2.3");
        assert_eq!(format_number("en", "-7", None).unwrap(), "-7");
        assert_eq!(format_number("en", "seven", None), None);
        // A locale ICU4X does not know falls back to the root locale's way.
        assert!(format_number("qps-ploc", "1234", None).is_some());
    }

    #[test]
    fn currencies_take_their_symbols_and_digits() {
        assert_eq!(format_currency("en", "1234.5", "USD").unwrap(), "$1,234.50");
        let euro = format_currency("de", "1234.5", "EUR").unwrap();
        assert_eq!(euro, "1.234,50\u{A0}\u{20AC}");
        // The yen has no minor unit.
        assert_eq!(
            format_currency("ja", "1234", "JPY").unwrap(),
            "\u{FFE5}1,234"
        );
        assert_eq!(format_currency("en", "1", "EURO"), None);
    }

    #[test]
    fn dates_are_written_the_locales_way() {
        assert_eq!(
            format_date("en", "2026-10-26", DateLength::Long).unwrap(),
            "October 26, 2026"
        );
        assert_eq!(
            format_date("de", "2026-10-26", DateLength::Medium).unwrap(),
            "26.10.2026"
        );
        assert_eq!(
            format_date("ja", "2026-10-26", DateLength::Long).unwrap(),
            "2026\u{5E74}10\u{6708}26\u{65E5}"
        );
        assert_eq!(format_date("en", "26/10/2026", DateLength::Short), None);
    }

    #[test]
    fn ordinals_follow_the_locales_ordinal_rules() {
        use PluralCategory::*;
        let english: Vec<PluralCategory> =
            [1.0, 2.0, 3.0, 4.0, 11.0, 12.0, 13.0, 21.0, 22.0, 101.0]
                .iter()
                .map(|&n| ordinal_category("en", n))
                .collect();
        assert_eq!(
            english,
            [One, Two, Few, Other, Other, Other, Other, One, Two, One]
        );
        // French: only 1er is different.
        assert_eq!(ordinal_category("fr", 1.0), One);
        assert_eq!(ordinal_category("fr", 2.0), Other);
        // German writes every ordinal the same way (1., 2.).
        assert_eq!(ordinal_category("de", 1.0), Other);
    }

    #[test]
    fn a_template_argument_formats_by_its_kind() {
        assert_eq!(format_argument("en", "1500", "number").unwrap(), "1,500");
        assert_eq!(format_argument("en", "0.5", "number:2").unwrap(), "0.50");
        assert_eq!(
            format_argument("en", "3", "currency:GBP").unwrap(),
            "\u{A3}3.00"
        );
        assert_eq!(
            format_argument("en", "2026-01-02", "date:short").unwrap(),
            "1/2/26"
        );
        assert_eq!(format_argument("en", "x", "number"), None);
        assert_eq!(format_argument("en", "1", "colour"), None);
    }
}
