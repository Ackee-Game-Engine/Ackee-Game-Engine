//! Text helpers (Phase 37d): the same set the C++ SDK has (`ackee::strings`) and the graph's
//! string nodes compute, so a position, a piece or a parsed number is the same in Rust, C++ and
//! a graph.
//!
//! Text is UTF-8, and positions and lengths count characters (Unicode scalar values), not
//! bytes. Case changes touch ASCII letters only and trimming removes ASCII white space only, so
//! no result depends on a locale. Numbers parse from one grammar (an optional sign, digits, and
//! for floats a point and an exponent) and round correctly. [`fingerprint`] hashes every
//! helper's output over a set of inputs; the engine and the C++ SDK pin the same value.
//!
//! ```
//! use ackee::strings;
//!
//! assert_eq!(strings::substring("ünïcödé", 2, 3), "ïcö");
//! assert_eq!(strings::format("{0} scored {1}", &["Ada", "12"]), "Ada scored 12");
//! assert_eq!(strings::parse_int("+7"), Some(7));
//! ```

/// How many characters `text` has.
pub fn length(text: &str) -> usize {
    text.chars().count()
}

/// The byte offset of character `index`, or the end when there are fewer.
fn byte_at(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(at, _)| at)
}

/// Up to `count` characters from character `start`, held to the text: a start past the end
/// gives `""`, and a negative start or count is 0.
pub fn substring(text: &str, start: i32, count: i32) -> String {
    let start = usize::try_from(start).unwrap_or(0);
    let count = usize::try_from(count).unwrap_or(0);
    let from = byte_at(text, start);
    let rest = &text[from..];
    let to = byte_at(rest, count);
    rest[..to].to_owned()
}

/// The pieces between each `separator`, empty ones kept; the whole text when the separator is
/// empty.
pub fn split(text: &str, separator: &str) -> Vec<String> {
    if separator.is_empty() {
        return vec![text.to_owned()];
    }
    text.split(separator).map(str::to_owned).collect()
}

/// The pieces with `separator` between each pair.
pub fn join(pieces: &[&str], separator: &str) -> String {
    pieces.join(separator)
}

/// Every `from` replaced by `to`, left to right without overlaps; unchanged when `from` is
/// empty.
pub fn replace(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_owned();
    }
    text.replace(from, to)
}

/// The character index of the first `part` in `text`, or -1; 0 for an empty part.
pub fn find(text: &str, part: &str) -> i32 {
    match text.find(part) {
        Some(at) => i32::try_from(text[..at].chars().count()).unwrap_or(i32::MAX),
        None => -1,
    }
}

/// ASCII letters in upper case; everything else as it was.
pub fn upper(text: &str) -> String {
    text.to_ascii_uppercase()
}

/// ASCII letters in lower case; everything else as it was.
pub fn lower(text: &str) -> String {
    text.to_ascii_lowercase()
}

/// Space, tab, line feed, form feed and carriage return: what [`trim`] removes.
pub fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

/// The text without ASCII white space at either end.
pub fn trim(text: &str) -> String {
    text.trim_matches(|c: char| c.is_ascii() && is_space(c as u8))
        .to_owned()
}

pub fn starts_with(text: &str, part: &str) -> bool {
    text.starts_with(part)
}

pub fn ends_with(text: &str, part: &str) -> bool {
    text.ends_with(part)
}

/// -1, 0 or 1 as `a` sorts before, with or after `b`, byte by byte (which for UTF-8 is
/// character by character).
pub fn compare(a: &str, b: &str) -> i32 {
    match a.as_bytes().cmp(b.as_bytes()) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// An `i32` written as an optional sign and decimal digits, nothing else; `None` for anything
/// else or a value out of range.
pub fn parse_int(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    let (negative, digits) = match bytes.first() {
        Some(b'-') => (true, &bytes[1..]),
        Some(b'+') => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value: i64 = 0;
    for digit in digits {
        value = value * 10 + i64::from(digit - b'0');
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
    }
    let value = if negative { -value } else { value };
    i32::try_from(value).ok()
}

/// Whether `text` is a decimal number: an optional sign, digits with an optional point (at
/// least one digit on one side of it), and an optional exponent (`e` or `E`, an optional sign,
/// digits).
pub fn is_decimal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        at += 1;
    }
    let digits = |at: &mut usize| {
        let start = *at;
        while bytes.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at - start
    };
    let whole = digits(&mut at);
    let mut fraction = 0;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        fraction = digits(&mut at);
    }
    if whole + fraction == 0 {
        return false;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if digits(&mut at) == 0 {
            return false;
        }
    }
    at == bytes.len()
}

/// An `f32` written as a decimal number ([`is_decimal`]), correctly rounded; `None` for
/// anything else (`inf` and `nan` included).
pub fn parse_float(text: &str) -> Option<f32> {
    if !is_decimal(text) {
        return None;
    }
    text.parse().ok()
}

/// `format` with `{0}`, `{1}`, ... replaced by the arguments, `{{` and `}}` written as `{` and
/// `}`. A placeholder with no argument, or anything else in braces, is kept as it is.
pub fn format(format: &str, args: &[&str]) -> String {
    let bytes = format.as_bytes();
    let mut out = String::with_capacity(format.len());
    let mut at = 0;
    let mut plain = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'{' if bytes.get(at + 1) == Some(&b'{') => {
                out.push_str(&format[plain..at]);
                out.push('{');
                at += 2;
                plain = at;
            }
            b'}' if bytes.get(at + 1) == Some(&b'}') => {
                out.push_str(&format[plain..at]);
                out.push('}');
                at += 2;
                plain = at;
            }
            b'{' => {
                let digits_end = at
                    + 1
                    + bytes[at + 1..]
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                let index = format[at + 1..digits_end].parse::<usize>().ok();
                match (index, bytes.get(digits_end)) {
                    (Some(index), Some(b'}')) if digits_end - at <= 4 && index < args.len() => {
                        out.push_str(&format[plain..at]);
                        out.push_str(args[index]);
                        at = digits_end + 1;
                        plain = at;
                    }
                    _ => at += 1,
                }
            }
            _ => at += 1,
        }
    }
    out.push_str(&format[plain..]);
    out
}

/// FNV-1a over every helper's output for a set of inputs (texts as their bytes and a 0,
/// numbers as their little-endian bits): what the SDKs' tests and the graph VM compare.
pub fn fingerprint() -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    let mut bytes = |data: &[u8]| {
        for byte in data {
            hash ^= u32::from(*byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
    };
    fn text(s: &str, put: &mut dyn FnMut(&[u8])) {
        put(s.as_bytes());
        put(&[0]);
    }
    const TEXTS: [&str; 8] = [
        "",
        "Hello, World",
        "  padded\t\n",
        "a,b,,c",
        "ünïcödé ✓ ok",
        "-2147483648",
        "+12.5e-3",
        "{0} took {1}{{x}} {2}",
    ];
    for &a in &TEXTS {
        let mut put = |data: &[u8]| bytes(data);
        put(&(length(a) as u32).to_le_bytes());
        for (start, count) in [(0, 3), (2, 100), (-1, 2), (50, 1), (1, -1)] {
            text(&substring(a, start, count), &mut put);
        }
        for separator in [",", "", " "] {
            let pieces = split(a, separator);
            put(&(pieces.len() as u32).to_le_bytes());
            let refs: Vec<&str> = pieces.iter().map(String::as_str).collect();
            text(&join(&refs, "|"), &mut put);
        }
        text(&replace(a, ",", ";;"), &mut put);
        text(&replace(a, "", "x"), &mut put);
        for part in ["o", "", "World", "✓", "zz"] {
            put(&find(a, part).to_le_bytes());
            put(&[u8::from(starts_with(a, part)), u8::from(ends_with(a, part))]);
        }
        text(&upper(a), &mut put);
        text(&lower(a), &mut put);
        text(&trim(a), &mut put);
        for &b in &TEXTS {
            put(&compare(a, b).to_le_bytes());
        }
        put(&parse_int(a).map_or([0xFF; 5], |v| {
            let [b0, b1, b2, b3] = v.to_le_bytes();
            [1, b0, b1, b2, b3]
        }));
        put(&parse_float(a).map_or([0xFF; 5], |v| {
            let [b0, b1, b2, b3] = v.to_bits().to_le_bytes();
            [1, b0, b1, b2, b3]
        }));
        text(&format(a, &["A", "bb", "ccc"]), &mut put);
    }
    for number in [
        "0",
        "-0",
        "+7",
        "007",
        "2147483647",
        "2147483648",
        "-2147483649",
        "1.5",
        ".5",
        "5.",
        ".",
        "1e10",
        "1e",
        "1e+2",
        "-3.4028236e38",
        "1e-50",
        "0.1",
        "inf",
        "nan",
        " 1",
        "1 ",
        "0x10",
        "1_000",
    ] {
        let mut put = |data: &[u8]| bytes(data);
        put(&parse_int(number).map_or(-99, |v| v as i64).to_le_bytes());
        put(&parse_float(number)
            .map_or(u32::MAX, f32::to_bits)
            .to_le_bytes());
    }
    hash
}

/// The fingerprint the engine (`ackee_core::strings`) and the C++ SDK pin.
pub const FINGERPRINT: u32 = 0xe6f6_7949;

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine's copy (`ackee_core::strings`) and the C++ SDK's (`sdk_behavior.cpp`) pin
    /// the same number.
    #[test]
    fn the_fingerprint_is_the_engine_s() {
        assert_eq!(fingerprint(), FINGERPRINT, "{:#010x}", fingerprint());
    }

    #[test]
    fn positions_count_characters() {
        let text = "ünïcödé ✓ ok";
        assert_eq!(length(text), 12);
        assert_eq!(substring(text, 8, 1), "✓");
        assert_eq!(substring(text, 10, 99), "ok");
        assert_eq!(substring(text, 99, 1), "");
        assert_eq!(find(text, "✓"), 8);
        assert_eq!(find(text, "nope"), -1);
        assert_eq!(upper(text), "üNïCöDé ✓ OK");
    }

    #[test]
    fn pieces_replacements_and_trimming() {
        assert_eq!(split("a,b,,c", ","), ["a", "b", "", "c"]);
        assert_eq!(split("abc", ""), ["abc"]);
        assert_eq!(join(&["a", "b", "c"], ", "), "a, b, c");
        assert_eq!(replace("aaa", "aa", "b"), "ba");
        assert_eq!(replace("abc", "", "x"), "abc");
        assert_eq!(
            trim("\t hi \u{a0}\n"),
            "hi \u{a0}",
            "only ASCII white space"
        );
        assert_eq!(compare("a", "b"), -1);
        assert_eq!(compare("b", "a"), 1);
        assert_eq!(compare("é", "é"), 0);
    }

    #[test]
    fn numbers_parse_from_one_grammar() {
        assert_eq!(parse_int("-2147483648"), Some(i32::MIN));
        assert_eq!(parse_int("2147483648"), None);
        assert_eq!(parse_int("+7"), Some(7));
        assert_eq!(parse_int(" 7"), None);
        assert_eq!(parse_int("7.0"), None);
        assert_eq!(parse_float("+12.5e-3"), Some(0.0125));
        assert_eq!(parse_float(".5"), Some(0.5));
        assert_eq!(parse_float("5."), Some(5.0));
        assert_eq!(
            parse_float("1e50"),
            Some(f32::INFINITY),
            "overflow rounds to infinity"
        );
        assert_eq!(parse_float("inf"), None);
        assert_eq!(parse_float("."), None);
        assert_eq!(parse_float("1e"), None);
    }

    #[test]
    fn format_fills_numbered_placeholders() {
        assert_eq!(format("{0} took {1}s", &["Ada", "3"]), "Ada took 3s");
        assert_eq!(format("{1}{0}{1}", &["a", "b"]), "bab");
        assert_eq!(format("{{0}} {0}", &["x"]), "{0} x");
        assert_eq!(format("{2} {x} {", &["a"]), "{2} {x} {");
        assert_eq!(format("ünï {0}", &["✓"]), "ünï ✓");
    }
}
