// Ackee C++ SDK — text helpers (Phase 37d).
//
// The same set the Rust SDK has (`ackee::strings`) and the graph's string nodes compute, so a
// position, a piece or a parsed number is the same in C++, Rust and a graph. Text is UTF-8, and
// positions and lengths count characters (Unicode scalar values), not bytes. Case changes touch
// ASCII letters only and trimming removes ASCII white space only, so no result depends on a
// locale. Numbers parse from one grammar (an optional sign, digits, and for floats a point and an
// exponent) and round correctly. `fingerprint()` hashes every helper's output over a set of
// inputs, and the engine and the Rust SDK pin the same value.
//
//     const auto parts = ackee::strings::split("a,b,c", ",");
//     const auto line = ackee::strings::format("{0} scored {1}", {name, points});
#pragma once

#include "config.hpp"

#include <bit>
#include <charconv>
#if !defined(__cpp_lib_to_chars)
// libc++ before 20 (Homebrew's LLVM 18) has no floating-point `from_chars`: parse_float uses
// the C library's `strtof_l` in the "C" locale instead, which rounds as correctly.
#include <clocale>
#include <cstdlib>
#if defined(__APPLE__)
#include <xlocale.h>
#endif
#endif
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <initializer_list>
#include <limits>
#include <optional>
#include <string>
#include <string_view>
#include <system_error>
#include <vector>

namespace ackee {
namespace strings {

namespace detail {
/// Whether a byte starts a character (is not a UTF-8 continuation byte).
[[nodiscard]] constexpr bool starts_char(char byte) noexcept {
    return (static_cast<unsigned char>(byte) & 0xC0u) != 0x80u;
}

/// The byte offset of character `index`, or the end when there are fewer.
[[nodiscard]] constexpr std::size_t byte_at(std::string_view text, std::size_t index) noexcept {
    std::size_t seen = 0;
    for (std::size_t at = 0; at < text.size(); ++at) {
        if (starts_char(text[at])) {
            if (seen == index) {
                return at;
            }
            ++seen;
        }
    }
    return text.size();
}
} // namespace detail

/// How many characters `text` has.
[[nodiscard]] constexpr std::size_t length(std::string_view text) noexcept {
    std::size_t count = 0;
    for (const char byte : text) {
        count += detail::starts_char(byte) ? 1 : 0;
    }
    return count;
}

/// Up to `count` characters from character `start`, held to the text; a negative start or count
/// is 0.
[[nodiscard]] inline std::string substring(std::string_view text, std::int32_t start, std::int32_t count) {
    const std::size_t from = detail::byte_at(text, start < 0 ? 0 : static_cast<std::size_t>(start));
    const std::string_view rest = text.substr(from);
    const std::size_t to = detail::byte_at(rest, count < 0 ? 0 : static_cast<std::size_t>(count));
    return std::string(rest.substr(0, to));
}

/// The pieces between each `separator`, empty ones kept; the whole text when the separator is
/// empty.
[[nodiscard]] inline std::vector<std::string> split(std::string_view text, std::string_view separator) {
    std::vector<std::string> pieces;
    if (separator.empty()) {
        pieces.emplace_back(text);
        return pieces;
    }
    std::size_t start = 0;
    for (;;) {
        const std::size_t at = text.find(separator, start);
        if (at == std::string_view::npos) {
            pieces.emplace_back(text.substr(start));
            return pieces;
        }
        pieces.emplace_back(text.substr(start, at - start));
        start = at + separator.size();
    }
}

/// The pieces with `separator` between each pair.
[[nodiscard]] inline std::string join(const std::vector<std::string>& pieces, std::string_view separator) {
    std::string out;
    for (std::size_t i = 0; i < pieces.size(); ++i) {
        if (i > 0) {
            out += separator;
        }
        out += pieces[i];
    }
    return out;
}

/// Every `from` replaced by `to`, left to right without overlaps; unchanged when `from` is empty.
[[nodiscard]] inline std::string replace(std::string_view text, std::string_view from, std::string_view to) {
    if (from.empty()) {
        return std::string(text);
    }
    std::string out;
    std::size_t start = 0;
    for (;;) {
        const std::size_t at = text.find(from, start);
        if (at == std::string_view::npos) {
            out += text.substr(start);
            return out;
        }
        out += text.substr(start, at - start);
        out += to;
        start = at + from.size();
    }
}

/// The character index of the first `part` in `text`, or -1; 0 for an empty part.
[[nodiscard]] inline std::int32_t find(std::string_view text, std::string_view part) noexcept {
    const std::size_t at = text.find(part);
    if (at == std::string_view::npos) {
        return -1;
    }
    const std::size_t chars = length(text.substr(0, at));
    return chars > static_cast<std::size_t>(std::numeric_limits<std::int32_t>::max())
               ? std::numeric_limits<std::int32_t>::max()
               : static_cast<std::int32_t>(chars);
}

/// ASCII letters in upper case; everything else as it was.
[[nodiscard]] inline std::string upper(std::string_view text) {
    std::string out(text);
    for (char& c : out) {
        if (c >= 'a' && c <= 'z') {
            c = static_cast<char>(c - 'a' + 'A');
        }
    }
    return out;
}

/// ASCII letters in lower case; everything else as it was.
[[nodiscard]] inline std::string lower(std::string_view text) {
    std::string out(text);
    for (char& c : out) {
        if (c >= 'A' && c <= 'Z') {
            c = static_cast<char>(c - 'A' + 'a');
        }
    }
    return out;
}

/// Space, tab, line feed, form feed and carriage return: what `trim` removes.
[[nodiscard]] constexpr bool is_space(char c) noexcept {
    return c == ' ' || c == '\t' || c == '\n' || c == '\x0c' || c == '\r';
}

/// The text without ASCII white space at either end.
[[nodiscard]] inline std::string trim(std::string_view text) {
    std::size_t start = 0;
    std::size_t end = text.size();
    while (start < end && is_space(text[start])) {
        ++start;
    }
    while (end > start && is_space(text[end - 1])) {
        --end;
    }
    return std::string(text.substr(start, end - start));
}

[[nodiscard]] constexpr bool starts_with(std::string_view text, std::string_view part) noexcept {
    return text.substr(0, part.size()) == part;
}

[[nodiscard]] constexpr bool ends_with(std::string_view text, std::string_view part) noexcept {
    return text.size() >= part.size() && text.substr(text.size() - part.size()) == part;
}

/// -1, 0 or 1 as `a` sorts before, with or after `b`, byte by byte.
[[nodiscard]] inline std::int32_t compare(std::string_view a, std::string_view b) noexcept {
    const std::size_t shared = a.size() < b.size() ? a.size() : b.size();
    const int bytes = shared == 0 ? 0 : std::memcmp(a.data(), b.data(), shared);
    if (bytes != 0) {
        return bytes < 0 ? -1 : 1;
    }
    if (a.size() == b.size()) {
        return 0;
    }
    return a.size() < b.size() ? -1 : 1;
}

/// An `int32_t` written as an optional sign and decimal digits, nothing else.
[[nodiscard]] inline std::optional<std::int32_t> parse_int(std::string_view text) noexcept {
    bool negative = false;
    std::string_view digits = text;
    if (!digits.empty() && (digits[0] == '-' || digits[0] == '+')) {
        negative = digits[0] == '-';
        digits.remove_prefix(1);
    }
    if (digits.empty()) {
        return std::nullopt;
    }
    std::int64_t value = 0;
    for (const char c : digits) {
        if (c < '0' || c > '9') {
            return std::nullopt;
        }
        value = value * 10 + (c - '0');
        if (value > std::int64_t{std::numeric_limits<std::int32_t>::max()} + 1) {
            return std::nullopt;
        }
    }
    if (negative) {
        value = -value;
    }
    if (value > std::numeric_limits<std::int32_t>::max() || value < std::numeric_limits<std::int32_t>::min()) {
        return std::nullopt;
    }
    return static_cast<std::int32_t>(value);
}

/// Whether `text` is a decimal number: an optional sign, digits with an optional point (at least
/// one digit on one side of it), and an optional exponent.
[[nodiscard]] constexpr bool is_decimal(std::string_view text) noexcept {
    std::size_t at = 0;
    const auto digit = [&text](std::size_t i) { return i < text.size() && text[i] >= '0' && text[i] <= '9'; };
    const auto digits = [&](std::size_t& i) {
        const std::size_t start = i;
        while (digit(i)) {
            ++i;
        }
        return i - start;
    };
    if (at < text.size() && (text[at] == '+' || text[at] == '-')) {
        ++at;
    }
    const std::size_t whole = digits(at);
    std::size_t fraction = 0;
    if (at < text.size() && text[at] == '.') {
        ++at;
        fraction = digits(at);
    }
    if (whole + fraction == 0) {
        return false;
    }
    if (at < text.size() && (text[at] == 'e' || text[at] == 'E')) {
        ++at;
        if (at < text.size() && (text[at] == '+' || text[at] == '-')) {
            ++at;
        }
        if (digits(at) == 0) {
            return false;
        }
    }
    return at == text.size();
}

/// A float written as a decimal number (`is_decimal`), correctly rounded; overflow is an
/// infinity and underflow a zero, as in Rust.
[[nodiscard]] inline std::optional<float> parse_float(std::string_view text) noexcept {
    if (!is_decimal(text)) {
        return std::nullopt;
    }
    const bool negative = text[0] == '-';
    if (text[0] == '+' || text[0] == '-') {
        text.remove_prefix(1);
    }
#if defined(__cpp_lib_to_chars)
    float value = 0.0f;
    const auto result = std::from_chars(text.data(), text.data() + text.size(), value);
    if (result.ec == std::errc::result_out_of_range) {
        // Too big or too small for a float; a double says which.
        double wide = 0.0;
        const auto again = std::from_chars(text.data(), text.data() + text.size(), wide);
        if (again.ec == std::errc{}) {
            value = static_cast<float>(wide);
        } else {
            const std::size_t e = text.find_first_of("eE");
            const bool tiny = e != std::string_view::npos && e + 1 < text.size() && text[e + 1] == '-';
            value = tiny ? 0.0f : std::numeric_limits<float>::infinity();
        }
    } else if (result.ec != std::errc{}) {
        return std::nullopt;
    }
#else
    // `strtof_l` needs a terminated string; a decimal number is short.
    const std::string terminated(text);
    static const locale_t c_locale = newlocale(LC_ALL_MASK, "C", static_cast<locale_t>(0));
    char* end = nullptr;
    // Out of range, `strtof_l` returns an infinity on overflow and the correctly rounded
    // subnormal or zero on underflow, as the `from_chars` path does.
    const float value = strtof_l(terminated.c_str(), &end, c_locale);
    if (end != terminated.c_str() + terminated.size()) {
        return std::nullopt;
    }
#endif
    return negative ? -value : value;
}

/// `format` with `{0}`, `{1}`, ... replaced by the arguments, `{{` and `}}` written as `{` and
/// `}`. A placeholder with no argument, or anything else in braces, is kept as it is.
[[nodiscard]] inline std::string format(std::string_view format, const std::vector<std::string>& args) {
    std::string out;
    std::size_t at = 0;
    std::size_t plain = 0;
    while (at < format.size()) {
        const char c = format[at];
        const bool doubled = at + 1 < format.size() && format[at + 1] == c;
        if ((c == '{' || c == '}') && doubled) {
            out += format.substr(plain, at - plain);
            out += c;
            at += 2;
            plain = at;
            continue;
        }
        if (c == '{') {
            std::size_t end = at + 1;
            std::size_t index = 0;
            while (end < format.size() && format[end] >= '0' && format[end] <= '9') {
                if (end - at <= 3) {
                    index = index * 10 + static_cast<std::size_t>(format[end] - '0');
                }
                ++end;
            }
            if (end > at + 1 && end - at <= 4 && end < format.size() && format[end] == '}' && index < args.size()) {
                out += format.substr(plain, at - plain);
                out += args[index];
                at = end + 1;
                plain = at;
                continue;
            }
        }
        ++at;
    }
    out += format.substr(plain);
    return out;
}

/// FNV-1a over every helper's output for a set of inputs: what the engine and the Rust SDK pin
/// too (`ackee::strings::fingerprint` in Rust).
[[nodiscard]] inline std::uint32_t fingerprint() {
    std::uint32_t hash = 0x811c9dc5u;
    const auto put = [&hash](const void* data, std::size_t size) {
        const auto* bytes = static_cast<const unsigned char*>(data);
        for (std::size_t i = 0; i < size; ++i) {
            hash ^= bytes[i];
            hash *= 0x01000193u;
        }
    };
    const auto text = [&put](const std::string& s) {
        put(s.data(), s.size());
        const unsigned char zero = 0;
        put(&zero, 1);
    };
    const auto u32 = [&put](std::uint32_t v) {
        const unsigned char b[4] = {static_cast<unsigned char>(v), static_cast<unsigned char>(v >> 8),
                                    static_cast<unsigned char>(v >> 16), static_cast<unsigned char>(v >> 24)};
        put(b, 4);
    };
    const auto tagged = [&put, &u32](bool some, std::uint32_t bits) {
        if (!some) {
            const unsigned char none[5] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF};
            put(none, 5);
            return;
        }
        const unsigned char one = 1;
        put(&one, 1);
        u32(bits);
    };
    const std::vector<std::string> texts = {
        "",
        "Hello, World",
        "  padded\t\n",
        "a,b,,c",
        "\xc3\xbcn\xc3\xaf" "c\xc3\xb6" "d\xc3\xa9 \xe2\x9c\x93 ok",
        "-2147483648",
        "+12.5e-3",
        "{0} took {1}{{x}} {2}",
    };
    for (const std::string& a : texts) {
        u32(static_cast<std::uint32_t>(length(a)));
        const std::int32_t ranges[5][2] = {{0, 3}, {2, 100}, {-1, 2}, {50, 1}, {1, -1}};
        for (const auto& range : ranges) {
            text(substring(a, range[0], range[1]));
        }
        for (const char* separator : {",", "", " "}) {
            const auto pieces = split(a, separator);
            u32(static_cast<std::uint32_t>(pieces.size()));
            text(join(pieces, "|"));
        }
        text(replace(a, ",", ";;"));
        text(replace(a, "", "x"));
        for (const char* part : {"o", "", "World", "\xe2\x9c\x93", "zz"}) {
            u32(static_cast<std::uint32_t>(find(a, part)));
            const unsigned char flags[2] = {static_cast<unsigned char>(starts_with(a, part) ? 1 : 0),
                                            static_cast<unsigned char>(ends_with(a, part) ? 1 : 0)};
            put(flags, 2);
        }
        text(upper(a));
        text(lower(a));
        text(trim(a));
        for (const std::string& b : texts) {
            u32(static_cast<std::uint32_t>(compare(a, b)));
        }
        const auto i = parse_int(a);
        tagged(i.has_value(), i ? static_cast<std::uint32_t>(*i) : 0u);
        const auto f = parse_float(a);
        tagged(f.has_value(), f ? std::bit_cast<std::uint32_t>(*f) : 0u);
        text(format(a, {"A", "bb", "ccc"}));
    }
    for (const char* number : {"0", "-0", "+7", "007", "2147483647", "2147483648", "-2147483649", "1.5", ".5",
                               "5.", ".", "1e10", "1e", "1e+2", "-3.4028236e38", "1e-50", "0.1", "inf", "nan",
                               " 1", "1 ", "0x10", "1_000"}) {
        const auto i = parse_int(number);
        const std::int64_t wide = i ? std::int64_t{*i} : std::int64_t{-99};
        u32(static_cast<std::uint32_t>(static_cast<std::uint64_t>(wide)));
        u32(static_cast<std::uint32_t>(static_cast<std::uint64_t>(wide) >> 32));
        const auto f = parse_float(number);
        u32(f ? std::bit_cast<std::uint32_t>(*f) : 0xFFFFFFFFu);
    }
    return hash;
}

/// The fingerprint the engine and the Rust SDK pin.
inline constexpr std::uint32_t fingerprint_value = 0xe6f67949u;

} // namespace strings
} // namespace ackee
