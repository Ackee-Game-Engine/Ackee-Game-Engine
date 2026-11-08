// Ackee C++ SDK — UI layouts (Phase 82).
//
// `*.ui.ron` files from the editor's UI designer, laid out each frame and drawn as the widget
// kit's calls, so game UI stays immediate mode (ADR 0007). The Rust SDK has the same
// (`ackee::layout`), operation for operation, and the engine's copy (`ackee_scene::ui_layout`) is
// the editor's: the three lay a layout out to the same bits at every resolution and UI scale (the
// `layouts_lay_out_the_same` tests). Change one, change the others.
//
// A layout is a tree of nodes, each placed in its parent by its anchors, pivot, position and size,
// or by a stack, grid or scroll area; safe zones, size boxes, named styles and themes say the rest.
// Values bind by name: the game sets them each frame (`Ui::set`), text reads them as `{name}`
// (`{score:05}`, `{hp:.1}`), a node is shown while one is true (`visible`), fades with one
// (`opacity`) or repeats its children a value's number of times (`repeat`), and widgets read and
// write theirs. Buttons and changed widgets fire their node's id (`Ui::fired`).
//
//     static constexpr std::string_view hud_source = R"(...)";   // the file's text
//     ackee::layout::Ui ui = *ackee::layout::Ui::parse(hud_source);
//     ui.set("score", score);
//     ui.draw(*this);
//
// With ABI 1.51 a module reads its layout from the assets (`Ui::load(*this, "ui/hud.ui.ron")`) and
// reloads it in place when the editor's designer saves it (`Ui::reload_if_changed`); on an older
// host it holds the layout's text (CMake's `ackee_embed_text` writes it into a header). `Animator` runs the layout's tweens and state
// transitions (82c) with `ease.hpp`'s curves, and `Screens` is a stack of layouts (82d).
#pragma once

#include "core.hpp"
#include "ease.hpp"
#include "widgets.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#if defined(__clang__)
#define ACKEE_LAYOUT_NO_CONTRACT _Pragma("clang fp contract(off)")
#else
#define ACKEE_LAYOUT_NO_CONTRACT
#endif

// As in ease.hpp: GCC must not fuse a multiply and an add, or the rectangles differ from Rust's.
#if defined(__GNUC__) && !defined(__clang__) && !defined(ACKEE_BUILDING_MODULE)
#pragma GCC push_options
#pragma GCC optimize("fp-contract=off")
#endif

namespace ackee::layout {

/// A layout file that could not be read: where and why.
struct Error {
    std::size_t line = 0;
    std::string message;
};

/// A value the game binds by name.
struct Value {
    enum class Type : std::uint8_t { Number, Text, Bool };
    Type type = Type::Number;
    double number_ = 0.0;
    std::string text;
    bool flag = false;

    [[nodiscard]] static Value of(double n) { return Value{Type::Number, n, {}, false}; }
    [[nodiscard]] static Value of_text(std::string t) { return Value{Type::Text, 0.0, std::move(t), false}; }
    [[nodiscard]] static Value of_bool(bool b) { return Value{Type::Bool, 0.0, {}, b}; }

    /// A true bool, a number that is not zero, text that is not empty.
    [[nodiscard]] bool truthy() const {
        switch (type) {
        case Type::Number: return number_ != 0.0;
        case Type::Text: return !text.empty();
        case Type::Bool: return flag;
        }
        return false;
    }

    [[nodiscard]] double number() const {
        switch (type) {
        case Type::Number: return number_;
        case Type::Text: return 0.0;
        case Type::Bool: return flag ? 1.0 : 0.0;
        }
        return 0.0;
    }

    friend bool operator==(const Value&, const Value&) = default;
};

/// The values a layout reads, by name.
using Values = std::map<std::string, Value, std::less<>>;

/// Where a node goes in its parent (see `ackee_scene::ui_layout::Slot`).
struct Slot {
    float anchor[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    float pivot[2] = {0.0f, 0.0f};
    float pos[2] = {0.0f, 0.0f};
    float size[2] = {0.0f, 0.0f};
    float fill = 0.0f;
};

/// What a node is.
enum class Kind : std::uint8_t {
    Overlay,
    HStack,
    VStack,
    Grid,
    Scroll,
    SafeZone,
    SizeBox,
    Spacer,
    Rect,
    Panel,
    Text,
    Image,
    Button,
    Toggle,
    Slider,
    Cycle,
    List,
    Tabs,
    TextField,
};

/// One node, numbered depth first as the layout draws them. A kind's fields are the ones it uses.
struct Node {
    std::string id;
    Kind kind = Kind::Overlay;
    Slot slot;
    std::string style;
    std::string visible;
    std::string opacity;
    std::string enabled;
    std::string repeat;
    float padding[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    std::vector<std::size_t> children;
    // The kind's fields.
    float spacing[2] = {0.0f, 0.0f};
    bool reverse = false;
    std::uint32_t columns = 0;
    float cell[2] = {0.0f, 0.0f};
    float min[2] = {0.0f, 0.0f};
    float max[2] = {0.0f, 0.0f};
    float aspect = 0.0f;
    /// Text's text, a widget's label, an image's path.
    std::string text;
    /// Text's string table key.
    std::string key;
    /// The value a widget or scroll area reads and writes.
    std::string value;
    /// A slider's shown value.
    std::string shown;
    /// A cycle's options, a list's items, the tabs' labels.
    std::vector<std::string> options;
    std::uint32_t max_chars = 32;
};

/// Where text sits in its node.
enum class TextAlign : std::uint8_t { Left, Center, Right };

/// A style; each field left out comes from the base style, then the defaults.
struct Style {
    std::optional<float> size;
    std::optional<Color> color;
    std::optional<Color> fill;
    std::optional<TextAlign> align;
    std::optional<float> radius;
};

/// A style with every field.
struct ResolvedStyle {
    float size = 17.0f;
    Color color = Color::rgba(1.0f, 1.0f, 1.0f, 1.0f);
    Color fill = Color::rgba(1.0f, 1.0f, 1.0f, 1.0f);
    TextAlign align = TextAlign::Left;
    float radius = 0.0f;
};

/// A theme: styles over the base styles, and perhaps the kit's colours.
struct LayoutTheme {
    std::optional<Theme> kit;
    std::map<std::string, Style, std::less<>> styles;
};

/// A property a tween or a state moves.
enum class Property : std::uint8_t { X, Y, Width, Height, Opacity, Scale };

inline constexpr Property all_properties[6] = {Property::X,       Property::Y,       Property::Width,
                                               Property::Height,  Property::Opacity, Property::Scale};

[[nodiscard]] constexpr float rest(Property p) noexcept {
    return p == Property::Opacity || p == Property::Scale ? 1.0f : 0.0f;
}

/// The curve a tween eases by: behind this so Phase 81's authored curves can be one more kind.
struct TweenCurve {
    Ease ease = Ease::Linear;
    [[nodiscard]] float sample(float t) const noexcept { return ackee::ease::apply(ease, t); }
};

struct Track {
    std::string node;
    Property property = Property::X;
    float from = 0.0f;
    float to = 0.0f;
    float delay = 0.0f;
    float duration = 0.0f;
    TweenCurve curve;
};

struct Animation {
    std::vector<Track> tracks;
    bool looping = false;
};

struct StateValue {
    std::string node;
    Property property = Property::X;
    float value = 0.0f;
};

/// How a layout behaves on `Screens`.
struct ScreenOptions {
    std::string input_context;
    bool modal = false;
    bool back = true;
    float dim[4] = {0.0f, 0.0f, 0.0f, 0.6f};
};

/// The curves' names, in number order (the graph editor's names).
inline constexpr std::string_view ease_names[21] = {
    "Linear",    "QuadIn",     "QuadOut",    "QuadInOut", "CubicIn",   "CubicOut",     "CubicInOut",
    "QuartIn",   "QuartOut",   "QuartInOut", "QuintIn",   "QuintOut",  "QuintInOut",   "Smoothstep",
    "Smootherstep", "BackIn",  "BackOut",    "BackInOut", "BounceIn",  "BounceOut",    "BounceInOut",
};

/// A curve by name: linear for an empty name, nothing for an unknown one.
[[nodiscard]] inline std::optional<Ease> ease_named(std::string_view name) {
    if (name.empty()) {
        return Ease::Linear;
    }
    for (std::size_t i = 0; i < 21; ++i) {
        if (ease_names[i] == name) {
            return ackee::ease::all[i];
        }
    }
    return std::nullopt;
}

namespace detail {

/// A RON value: the subset `ron` writes and people type.
struct Ron {
    enum class Type : std::uint8_t { Num, Str, Bool, Ident, Named, Tuple, Struct, List, Map };
    Type type = Type::Tuple;
    /// A number as written, a string, an identifier, or a `Name(...)`'s name.
    std::string text;
    bool flag = false;
    /// A struct's field names and a map's keys, beside `items`.
    std::vector<std::string> keys;
    /// A tuple's or list's items, a struct's or map's values, a `Name(...)`'s body.
    std::vector<Ron> items;
};

struct Fail {
    std::size_t line;
    std::string message;
};

[[noreturn]] inline void bad(std::string message) { throw Fail{0, std::move(message)}; }

class Reader {
public:
    explicit Reader(std::string_view text) : text_(text) {}

    [[nodiscard]] std::size_t line() const {
        const std::size_t end = std::min(at_, text_.size());
        return 1 + static_cast<std::size_t>(std::count(text_.begin(), text_.begin() + static_cast<std::ptrdiff_t>(end), '\n'));
    }

    [[noreturn]] void fail(std::string message) const { throw Fail{line(), std::move(message)}; }

    void skip() {
        for (;;) {
            while (at_ < text_.size() && is_space(text_[at_])) {
                ++at_;
            }
            const std::string_view rest = text_.substr(std::min(at_, text_.size()));
            if (rest.starts_with("//")) {
                while (at_ < text_.size() && text_[at_] != '\n') {
                    ++at_;
                }
            } else if (rest.starts_with("/*")) {
                const std::size_t end = rest.find("*/", 2);
                at_ = end == std::string_view::npos ? text_.size() : at_ + end + 2;
            } else if (rest.starts_with("#![")) {
                while (at_ < text_.size() && text_[at_] != ']') {
                    ++at_;
                }
                at_ = std::min(at_ + 1, text_.size());
            } else {
                return;
            }
        }
    }

    [[nodiscard]] std::optional<char> peek() {
        skip();
        if (at_ < text_.size()) {
            return text_[at_];
        }
        return std::nullopt;
    }

    bool eat(char c) {
        if (peek() == c) {
            ++at_;
            return true;
        }
        return false;
    }

    void expect(char c) {
        if (!eat(c)) {
            fail(std::string("expected `") + c + "`");
        }
    }

    std::string ident() {
        const std::size_t start = at_;
        while (at_ < text_.size() && (is_alnum(text_[at_]) || text_[at_] == '_')) {
            ++at_;
        }
        return std::string(text_.substr(start, at_ - start));
    }

    std::string string() {
        ++at_;
        std::string out;
        for (;;) {
            if (at_ >= text_.size()) {
                fail("a string that does not end");
            }
            const char c = text_[at_++];
            if (c == '"') {
                break;
            }
            if (c != '\\') {
                out += c;
                continue;
            }
            if (at_ >= text_.size()) {
                fail("a string that does not end");
            }
            const char e = text_[at_++];
            switch (e) {
            case 'n': out += '\n'; break;
            case 't': out += '\t'; break;
            case 'r': out += '\r'; break;
            case '0': out += '\0'; break;
            case 'u': {
                if (at_ >= text_.size() || text_[at_] != '{') {
                    fail("a `\\u` escape without `{`");
                }
                const std::size_t start = at_ + 1;
                const std::size_t end = text_.find('}', start);
                if (end == std::string_view::npos) {
                    fail("a `\\u` escape without `}`");
                }
                std::uint32_t code = 0;
                bool ok = end > start && end - start <= 6;
                for (std::size_t i = start; ok && i < end; ++i) {
                    const char h = text_[i];
                    const int digit = h >= '0' && h <= '9'   ? h - '0'
                                      : h >= 'a' && h <= 'f' ? h - 'a' + 10
                                      : h >= 'A' && h <= 'F' ? h - 'A' + 10
                                                             : -1;
                    ok = digit >= 0;
                    code = code * 16 + static_cast<std::uint32_t>(digit < 0 ? 0 : digit);
                }
                if (!ok || code > 0x10FFFF || (code >= 0xD800 && code <= 0xDFFF)) {
                    fail("a `\\u` escape that is not a character");
                }
                append_utf8(out, code);
                at_ = end + 1;
                break;
            }
            default: out += e; break;
            }
        }
        return out;
    }

    Ron value() {
        const std::optional<char> next = peek();
        if (!next) {
            fail("the file ends where a value should be");
        }
        const char c = *next;
        Ron out;
        if (c == '"') {
            out.type = Ron::Type::Str;
            out.text = string();
        } else if (c == '[') {
            ++at_;
            out.type = Ron::Type::List;
            while (!eat(']')) {
                out.items.push_back(value());
                if (!eat(',')) {
                    expect(']');
                    break;
                }
            }
        } else if (c == '{') {
            ++at_;
            out.type = Ron::Type::Map;
            while (!eat('}')) {
                Ron key = value();
                if (key.type != Ron::Type::Str) {
                    fail("a map's key must be a string");
                }
                expect(':');
                out.keys.push_back(std::move(key.text));
                out.items.push_back(value());
                if (!eat(',')) {
                    expect('}');
                    break;
                }
            }
        } else if (c == '(') {
            out = parens();
        } else if (c == '-' || c == '+' || c == '.' || (c >= '0' && c <= '9')) {
            const std::size_t start = at_++;
            while (at_ < text_.size() && (is_digit(text_[at_]) || text_[at_] == '.' || text_[at_] == 'e' ||
                                          text_[at_] == 'E' || text_[at_] == '-' || text_[at_] == '+' ||
                                          text_[at_] == '_')) {
                ++at_;
            }
            out.type = Ron::Type::Num;
            for (const char d : text_.substr(start, at_ - start)) {
                if (d != '_') {
                    out.text += d;
                }
            }
        } else if (is_alpha(c) || c == '_') {
            std::string name = ident();
            if (name == "true" || name == "false") {
                out.type = Ron::Type::Bool;
                out.flag = name == "true";
            } else if (peek() == '(') {
                out.type = Ron::Type::Named;
                out.text = std::move(name);
                out.items.push_back(parens());
            } else {
                out.type = Ron::Type::Ident;
                out.text = std::move(name);
            }
        } else {
            fail(std::string("`") + c + "` cannot start a value");
        }
        return out;
    }

    /// `( ... )`: a struct when it starts `name:`, otherwise a tuple.
    Ron parens() {
        expect('(');
        const std::size_t save = at_;
        skip();
        const std::string name = ident();
        const bool is_struct = !name.empty() && peek() == ':';
        at_ = save;
        Ron out;
        if (is_struct) {
            out.type = Ron::Type::Struct;
            while (!eat(')')) {
                skip();
                std::string key = ident();
                if (key.empty()) {
                    fail("expected a field's name");
                }
                expect(':');
                out.keys.push_back(std::move(key));
                out.items.push_back(value());
                if (!eat(',')) {
                    expect(')');
                    break;
                }
            }
        } else {
            out.type = Ron::Type::Tuple;
            while (!eat(')')) {
                out.items.push_back(value());
                if (!eat(',')) {
                    expect(')');
                    break;
                }
            }
        }
        return out;
    }

private:
    static bool is_space(char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\f' || c == '\v'; }
    static bool is_digit(char c) { return c >= '0' && c <= '9'; }
    static bool is_alpha(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
    static bool is_alnum(char c) { return is_alpha(c) || is_digit(c); }

    static void append_utf8(std::string& out, std::uint32_t c) {
        if (c < 0x80) {
            out += static_cast<char>(c);
        } else if (c < 0x800) {
            out += static_cast<char>(0xC0 | (c >> 6));
            out += static_cast<char>(0x80 | (c & 0x3F));
        } else if (c < 0x10000) {
            out += static_cast<char>(0xE0 | (c >> 12));
            out += static_cast<char>(0x80 | ((c >> 6) & 0x3F));
            out += static_cast<char>(0x80 | (c & 0x3F));
        } else {
            out += static_cast<char>(0xF0 | (c >> 18));
            out += static_cast<char>(0x80 | ((c >> 12) & 0x3F));
            out += static_cast<char>(0x80 | ((c >> 6) & 0x3F));
            out += static_cast<char>(0x80 | (c & 0x3F));
        }
    }

    std::string_view text_;
    std::size_t at_ = 0;
};

/// A struct's fields (through a name, as `Name(field: ...)`), or none for `()`.
inline const Ron& fields(const Ron& v) {
    if (v.type == Ron::Type::Struct) {
        return v;
    }
    if (v.type == Ron::Type::Named && v.items.size() == 1) {
        return fields(v.items[0]);
    }
    if (v.type == Ron::Type::Tuple && v.items.empty()) {
        return v;
    }
    bad("expected a struct");
}

/// `Some(x)` or `x` is there; `None` is not.
inline const Ron* unwrap_some(const Ron& v) {
    if (v.type == Ron::Type::Ident && v.text == "None") {
        return nullptr;
    }
    if (v.type == Ron::Type::Named && v.text == "Some" && v.items.size() == 1) {
        const Ron& body = v.items[0];
        if (body.type == Ron::Type::Tuple && body.items.size() == 1) {
            return &body.items[0];
        }
        return &body;
    }
    return &v;
}

inline const Ron* get(const Ron& f, std::string_view key) {
    for (std::size_t i = 0; i < f.keys.size(); ++i) {
        if (f.keys[i] == key) {
            return unwrap_some(f.items[i]);
        }
    }
    return nullptr;
}

inline float to_f32(const Ron& v) {
    if (v.type != Ron::Type::Num) {
        bad("expected a number");
    }
    char* end = nullptr;
    const float out = std::strtof(v.text.c_str(), &end);
    if (v.text.empty() || end != v.text.c_str() + v.text.size()) {
        bad("`" + v.text + "` is not a number");
    }
    return out;
}

inline double to_f64(const Ron& v) {
    if (v.type != Ron::Type::Num) {
        bad("expected a number");
    }
    char* end = nullptr;
    const double out = std::strtod(v.text.c_str(), &end);
    if (v.text.empty() || end != v.text.c_str() + v.text.size()) {
        bad("`" + v.text + "` is not a number");
    }
    return out;
}

inline std::uint32_t to_u32(const Ron& v) {
    if (v.type != Ron::Type::Num) {
        bad("expected a whole number");
    }
    std::string_view digits = v.text;
    if (digits.starts_with('+')) {
        digits.remove_prefix(1);
    }
    std::uint64_t out = 0;
    if (digits.empty() || digits.size() > 10) {
        bad("`" + v.text + "` is not a whole number");
    }
    for (const char c : digits) {
        if (c < '0' || c > '9') {
            bad("`" + v.text + "` is not a whole number");
        }
        out = out * 10 + static_cast<std::uint64_t>(c - '0');
    }
    if (out > 0xFFFFFFFFull) {
        bad("`" + v.text + "` is not a whole number");
    }
    return static_cast<std::uint32_t>(out);
}

inline bool to_bool(const Ron& v) {
    if (v.type != Ron::Type::Bool) {
        bad("expected true or false");
    }
    return v.flag;
}

inline std::string to_string(const Ron& v) {
    if (v.type != Ron::Type::Str) {
        bad("expected a string");
    }
    return v.text;
}

inline const std::vector<Ron>& items(const Ron& v) {
    if (v.type != Ron::Type::Tuple && v.type != Ron::Type::List) {
        bad("expected a list");
    }
    return v.items;
}

template <std::size_t N>
void to_array(const Ron& v, float (&out)[N]) {
    const std::vector<Ron>& list = items(v);
    if (list.size() != N) {
        bad("expected " + std::to_string(N) + " numbers");
    }
    for (std::size_t i = 0; i < N; ++i) {
        out[i] = to_f32(list[i]);
    }
}

template <std::size_t N>
void array_or(const Ron& f, std::string_view key, float (&out)[N]) {
    if (const Ron* v = get(f, key)) {
        to_array(*v, out);
    } else {
        for (float& x : out) {
            x = 0.0f;
        }
    }
}

inline std::vector<std::string> strings(const Ron& v) {
    std::vector<std::string> out;
    for (const Ron& item : items(v)) {
        out.push_back(to_string(item));
    }
    return out;
}

inline float f32_or(const Ron& f, std::string_view key, float fallback) {
    const Ron* v = get(f, key);
    return v ? to_f32(*v) : fallback;
}

inline bool bool_or(const Ron& f, std::string_view key, bool fallback) {
    const Ron* v = get(f, key);
    return v ? to_bool(*v) : fallback;
}

inline std::string string_or(const Ron& f, std::string_view key) {
    const Ron* v = get(f, key);
    return v ? to_string(*v) : std::string();
}

inline const Ron& required(const Ron& f, std::string_view key) {
    const Ron* v = get(f, key);
    if (!v) {
        bad("`" + std::string(key) + "` is missing");
    }
    return *v;
}

/// An enum's variant: its name, and its fields (empty for a unit variant).
inline std::pair<std::string_view, const Ron*> variant(const Ron& v) {
    static const Ron none{};
    if (v.type == Ron::Type::Ident) {
        return {v.text, &none};
    }
    if (v.type == Ron::Type::Named) {
        return {v.text, &fields(v)};
    }
    bad("expected a kind");
}

/// A map's entries (none when it is missing).
inline std::vector<std::pair<std::string, const Ron*>> map(const Ron* v) {
    std::vector<std::pair<std::string, const Ron*>> out;
    if (!v) {
        return out;
    }
    if (v->type != Ron::Type::Map) {
        bad("expected a map");
    }
    for (std::size_t i = 0; i < v->keys.size(); ++i) {
        out.emplace_back(v->keys[i], &v->items[i]);
    }
    return out;
}

inline Color color(const Ron& v) {
    float c[4];
    to_array(v, c);
    return Color::rgba(c[0], c[1], c[2], c[3]);
}

inline Theme kit_theme(const Ron& v) {
    const Ron& f = fields(v);
    Theme t;
    t.accent = color(required(f, "accent"));
    t.text = color(required(f, "text"));
    t.dim = color(required(f, "dim"));
    t.panel = color(required(f, "panel"));
    t.idle = color(required(f, "idle"));
    t.lit = color(required(f, "lit"));
    t.off = color(required(f, "off"));
    t.well = color(required(f, "well"));
    t.text_size = to_f32(required(f, "text_size"));
    t.row = to_f32(required(f, "row"));
    return t;
}

inline Style style(const Ron& v) {
    const Ron& f = fields(v);
    Style s;
    if (const Ron* x = get(f, "size")) {
        s.size = to_f32(*x);
    }
    if (const Ron* x = get(f, "color")) {
        s.color = color(*x);
    }
    if (const Ron* x = get(f, "fill")) {
        s.fill = color(*x);
    }
    if (const Ron* x = get(f, "align")) {
        const std::string_view name = variant(*x).first;
        if (name == "Left") {
            s.align = TextAlign::Left;
        } else if (name == "Center") {
            s.align = TextAlign::Center;
        } else if (name == "Right") {
            s.align = TextAlign::Right;
        } else {
            bad("`" + std::string(name) + "` is not an alignment");
        }
    }
    if (const Ron* x = get(f, "radius")) {
        s.radius = to_f32(*x);
    }
    return s;
}

inline std::map<std::string, Style, std::less<>> styles(const Ron* v) {
    std::map<std::string, Style, std::less<>> out;
    for (const auto& [name, s] : map(v)) {
        out[name] = style(*s);
    }
    return out;
}

inline Property property(const Ron& v) {
    const std::string_view name = variant(v).first;
    if (name == "X") return Property::X;
    if (name == "Y") return Property::Y;
    if (name == "Width") return Property::Width;
    if (name == "Height") return Property::Height;
    if (name == "Opacity") return Property::Opacity;
    if (name == "Scale") return Property::Scale;
    bad("`" + std::string(name) + "` is not a property");
}

inline Ease ease(const Ron& f) {
    const std::string name = string_or(f, "ease");
    const std::optional<Ease> found = ease_named(name);
    if (!found) {
        bad("`" + name + "` is not a curve");
    }
    return *found;
}

inline void kind(const Ron& v, Node& n) {
    const auto [name, fp] = variant(v);
    const Ron& f = *fp;
    if (name == "Overlay") {
        n.kind = Kind::Overlay;
    } else if (name == "HStack" || name == "VStack") {
        n.kind = name == "HStack" ? Kind::HStack : Kind::VStack;
        n.spacing[0] = f32_or(f, "spacing", 0.0f);
        n.reverse = bool_or(f, "reverse", false);
    } else if (name == "Grid") {
        n.kind = Kind::Grid;
        n.columns = to_u32(required(f, "columns"));
        to_array(required(f, "cell"), n.cell);
        array_or(f, "spacing", n.spacing);
        n.reverse = bool_or(f, "reverse", false);
    } else if (name == "Scroll") {
        n.kind = Kind::Scroll;
        n.value = to_string(required(f, "value"));
        n.spacing[0] = f32_or(f, "spacing", 0.0f);
    } else if (name == "SafeZone") {
        n.kind = Kind::SafeZone;
    } else if (name == "SizeBox") {
        n.kind = Kind::SizeBox;
        array_or(f, "min", n.min);
        array_or(f, "max", n.max);
        n.aspect = f32_or(f, "aspect", 0.0f);
    } else if (name == "Spacer") {
        n.kind = Kind::Spacer;
    } else if (name == "Rect") {
        n.kind = Kind::Rect;
    } else if (name == "Panel") {
        n.kind = Kind::Panel;
    } else if (name == "Text") {
        n.kind = Kind::Text;
        n.text = string_or(f, "text");
        n.key = string_or(f, "key");
    } else if (name == "Image") {
        n.kind = Kind::Image;
        n.text = to_string(required(f, "path"));
    } else if (name == "Button") {
        n.kind = Kind::Button;
        n.text = to_string(required(f, "label"));
    } else if (name == "Toggle") {
        n.kind = Kind::Toggle;
        n.text = to_string(required(f, "label"));
        n.value = to_string(required(f, "value"));
    } else if (name == "Slider") {
        n.kind = Kind::Slider;
        n.text = to_string(required(f, "label"));
        n.value = to_string(required(f, "value"));
        n.shown = string_or(f, "text");
    } else if (name == "Cycle") {
        n.kind = Kind::Cycle;
        n.text = to_string(required(f, "label"));
        n.value = to_string(required(f, "value"));
        n.options = strings(required(f, "options"));
    } else if (name == "List") {
        n.kind = Kind::List;
        n.options = strings(required(f, "items"));
        n.value = to_string(required(f, "value"));
    } else if (name == "Tabs") {
        n.kind = Kind::Tabs;
        n.options = strings(required(f, "labels"));
        n.value = to_string(required(f, "value"));
    } else if (name == "TextField") {
        n.kind = Kind::TextField;
        n.text = to_string(required(f, "label"));
        n.value = to_string(required(f, "value"));
        const Ron* m = get(f, "max_chars");
        n.max_chars = m ? to_u32(*m) : 32;
    } else {
        bad("`" + std::string(name) + "` is not a kind of node");
    }
}

inline std::size_t node(const Ron& v, std::vector<Node>& nodes) {
    const Ron& f = fields(v);
    Node n;
    if (const Ron* s = get(f, "slot")) {
        const Ron& sf = fields(*s);
        array_or(sf, "anchor", n.slot.anchor);
        array_or(sf, "pivot", n.slot.pivot);
        array_or(sf, "pos", n.slot.pos);
        array_or(sf, "size", n.slot.size);
        n.slot.fill = f32_or(sf, "fill", 0.0f);
    }
    n.id = string_or(f, "id");
    kind(required(f, "kind"), n);
    n.style = string_or(f, "style");
    n.visible = string_or(f, "visible");
    n.opacity = string_or(f, "opacity");
    n.enabled = string_or(f, "enabled");
    n.repeat = string_or(f, "repeat");
    array_or(f, "padding", n.padding);
    const std::size_t index = nodes.size();
    nodes.push_back(std::move(n));
    if (const Ron* children = get(f, "children")) {
        std::vector<std::size_t> numbers;
        for (const Ron& child : items(*children)) {
            numbers.push_back(node(child, nodes));
        }
        nodes[index].children = std::move(numbers);
    }
    return index;
}

inline Value value(const Ron& v) {
    if (v.type != Ron::Type::Named || v.items.size() != 1 || v.items[0].type != Ron::Type::Tuple ||
        v.items[0].items.size() != 1) {
        bad("expected Number(..), Text(..) or Bool(..)");
    }
    const Ron& inner = v.items[0].items[0];
    if (v.text == "Number") return Value::of(to_f64(inner));
    if (v.text == "Text") return Value::of_text(to_string(inner));
    if (v.text == "Bool") return Value::of_bool(to_bool(inner));
    bad("`" + v.text + "` is not a kind of value");
}

/// Rust's `f64 as i64`: saturating, NaN as 0.
[[nodiscard]] inline long long to_i64(double v) {
    if (std::isnan(v)) {
        return 0;
    }
    if (v >= 9.2233720368547758e18) {
        return 0x7FFFFFFFFFFFFFFFll;
    }
    if (v <= -9.2233720368547758e18) {
        return -0x7FFFFFFFFFFFFFFFll - 1;
    }
    return static_cast<long long>(v);
}

/// Rust's `f64 as usize` for a number already at least 0.
[[nodiscard]] inline std::size_t to_index(double v) {
    if (!(v > 0.0)) {
        return 0;
    }
    if (v >= 1.8e19) {
        return static_cast<std::size_t>(-1);
    }
    return static_cast<std::size_t>(v);
}

} // namespace detail

/// A parsed layout file.
struct Layout {
    std::optional<Theme> kit;
    std::map<std::string, Style, std::less<>> styles;
    std::map<std::string, LayoutTheme, std::less<>> themes;
    std::map<std::string, Animation, std::less<>> animations;
    std::map<std::string, std::vector<StateValue>, std::less<>> states;
    float transition_duration = 0.25f;
    Ease transition_ease = Ease::CubicOut;
    ScreenOptions screen;
    Values preview;
    /// Every node, depth first; the root is the first.
    std::vector<Node> nodes;

    /// Reads a layout file's text (what the editor's designer writes). Empty, with `error` filled
    /// in, when it cannot.
    [[nodiscard]] static std::optional<Layout> parse(std::string_view text, Error* error = nullptr) {
        using namespace detail;
        try {
            Reader reader(text);
            const Ron top = reader.value();
            if (reader.peek()) {
                reader.fail("more after the layout");
            }
            return decode(top);
        } catch (const Fail& fail) {
            if (error) {
                error->line = fail.line == 0 ? 1 : fail.line;
                error->message = fail.message;
            }
            return std::nullopt;
        }
    }

    /// The number of the node with this id.
    [[nodiscard]] std::optional<std::size_t> find(std::string_view id) const {
        if (id.empty()) {
            return std::nullopt;
        }
        for (std::size_t i = 0; i < nodes.size(); ++i) {
            if (nodes[i].id == id) {
                return i;
            }
        }
        return std::nullopt;
    }

    /// A style under a theme: the theme's fields over the base style's over the defaults.
    [[nodiscard]] ResolvedStyle style(std::string_view name, std::string_view theme) const {
        ResolvedStyle out;
        const auto apply = [&out](const Style& s) {
            if (s.size) out.size = *s.size;
            if (s.color) out.color = *s.color;
            if (s.fill) out.fill = *s.fill;
            if (s.align) out.align = *s.align;
            if (s.radius) out.radius = *s.radius;
        };
        if (const auto it = styles.find(name); it != styles.end()) {
            apply(it->second);
        }
        if (const auto t = themes.find(theme); t != themes.end()) {
            if (const auto it = t->second.styles.find(name); it != t->second.styles.end()) {
                apply(it->second);
            }
        }
        return out;
    }

    /// The kit's theme under a theme: the theme's, the layout's, or the kit's own.
    [[nodiscard]] Theme kit_theme(std::string_view theme) const {
        if (const auto t = themes.find(theme); t != themes.end() && t->second.kit) {
            return *t->second.kit;
        }
        return kit ? *kit : Theme{};
    }

private:
    static Layout decode(const detail::Ron& top) {
        using namespace detail;
        const Ron& f = fields(top);
        Layout out;
        for (const auto& [name, theme] : map(get(f, "themes"))) {
            const Ron& t = fields(*theme);
            LayoutTheme lt;
            if (const Ron* k = get(t, "kit")) {
                lt.kit = detail::kit_theme(*k);
            }
            lt.styles = detail::styles(get(t, "styles"));
            out.themes[name] = std::move(lt);
        }
        for (const auto& [name, animation] : map(get(f, "animations"))) {
            const Ron& a = fields(*animation);
            Animation anim;
            for (const Ron& track : items(required(a, "tracks"))) {
                const Ron& t = fields(track);
                Track tr;
                tr.node = to_string(required(t, "node"));
                tr.property = property(required(t, "property"));
                tr.from = to_f32(required(t, "from"));
                tr.to = to_f32(required(t, "to"));
                tr.delay = f32_or(t, "delay", 0.0f);
                tr.duration = to_f32(required(t, "duration"));
                tr.curve.ease = ease(t);
                anim.tracks.push_back(std::move(tr));
            }
            anim.looping = bool_or(a, "looping", false);
            out.animations[name] = std::move(anim);
        }
        for (const auto& [name, values] : map(get(f, "states"))) {
            std::vector<StateValue> list;
            for (const Ron& set : items(*values)) {
                const Ron& s = fields(set);
                StateValue sv;
                sv.node = to_string(required(s, "node"));
                sv.property = property(required(s, "property"));
                sv.value = to_f32(required(s, "value"));
                list.push_back(std::move(sv));
            }
            out.states[name] = std::move(list);
        }
        if (const Ron* t = get(f, "transition")) {
            const Ron& tf = fields(*t);
            out.transition_ease = get(tf, "ease") ? ease(tf) : Ease::CubicOut;
            out.transition_duration = f32_or(tf, "duration", 0.25f);
        }
        if (const Ron* s = get(f, "screen")) {
            const Ron& sf = fields(*s);
            out.screen.input_context = string_or(sf, "input_context");
            out.screen.modal = bool_or(sf, "modal", false);
            out.screen.back = bool_or(sf, "back", true);
            if (const Ron* d = get(sf, "dim")) {
                to_array(*d, out.screen.dim);
            }
        }
        for (const auto& [name, v] : map(get(f, "preview"))) {
            out.preview[name] = value(*v);
        }
        node(required(f, "root"), out.nodes);
        if (const Ron* k = get(f, "kit")) {
            out.kit = detail::kit_theme(*k);
        }
        out.styles = detail::styles(get(f, "styles"));
        return out;
    }
};

/// What a layout is laid out for: the screen in UI units and the safe area's insets.
struct Frame {
    float screen[2] = {0.0f, 0.0f};
    float safe[4] = {0.0f, 0.0f, 0.0f, 0.0f};
};

/// A node's rectangle, as x, y, width, height.
struct Box {
    float v[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    friend bool operator==(const Box&, const Box&) = default;
};

/// A node laid out: its number, the copy a repeat made, its rectangle, clip and opacity.
struct Placed {
    std::size_t node = 0;
    std::uint32_t copy = 0;
    Box rect;
    std::optional<Box> clip;
    float opacity = 1.0f;
};

/// A node's rectangle in an area by its anchors, pivot, position and size.
[[nodiscard]] inline Box place_anchored(const Slot& slot, const Box& area) {
    ACKEE_LAYOUT_NO_CONTRACT
    const float ax0 = area.v[0] + area.v[2] * slot.anchor[0];
    const float ay0 = area.v[1] + area.v[3] * slot.anchor[1];
    const float ax1 = area.v[0] + area.v[2] * slot.anchor[2];
    const float ay1 = area.v[1] + area.v[3] * slot.anchor[3];
    const float span_x = ax1 - ax0;
    const float span_y = ay1 - ay0;
    const float w = span_x + slot.size[0];
    const float h = span_y + slot.size[1];
    float x = ax0 + span_x * slot.pivot[0];
    x = x + slot.pos[0];
    x = x - w * slot.pivot[0];
    float y = ay0 + span_y * slot.pivot[1];
    y = y + slot.pos[1];
    y = y - h * slot.pivot[1];
    return Box{{x, y, w, h}};
}

namespace detail {

[[nodiscard]] inline Box intersect(const Box& a, const Box& b) {
    const float x0 = std::fmax(a.v[0], b.v[0]);
    const float y0 = std::fmax(a.v[1], b.v[1]);
    const float x1 = std::fmin(a.v[0] + a.v[2], b.v[0] + b.v[2]);
    const float y1 = std::fmin(a.v[1] + a.v[3], b.v[1] + b.v[3]);
    return Box{{x0, y0, std::fmax(x1 - x0, 0.0f), std::fmax(y1 - y0, 0.0f)}};
}

[[nodiscard]] inline std::uint32_t repeat_count(const Value* value) {
    const double n = value ? value->number() : 0.0;
    if (std::isnan(n) || n < 1.0) {
        return 0;
    }
    if (n > 1000.0) {
        return 1000;
    }
    return static_cast<std::uint32_t>(n);
}

/// A stacked child across the stack: its own size placed by its min anchor, or stretched.
[[nodiscard]] inline std::pair<float, float> across(const Slot& slot, const Box& content, std::size_t axis) {
    ACKEE_LAYOUT_NO_CONTRACT
    const float start = content.v[axis];
    const float length = content.v[axis + 2];
    const float size = slot.size[axis];
    if (size > 0.0f) {
        const float room = length - size;
        const float shift = room * slot.anchor[axis];
        return {start + shift, size};
    }
    return {start, length};
}

[[nodiscard]] inline std::vector<Box> stack(const std::vector<Slot>& slots, const Box& content, std::size_t axis,
                                            float spacing, bool reverse) {
    ACKEE_LAYOUT_NO_CONTRACT
    const std::size_t cross = 1 - axis;
    float fixed = 0.0f;
    float weights = 0.0f;
    for (const Slot& slot : slots) {
        if (slot.fill > 0.0f) {
            weights += slot.fill;
        } else {
            fixed += slot.size[axis];
        }
    }
    if (slots.size() > 1) {
        const float gaps = spacing * static_cast<float>(slots.size() - 1);
        fixed += gaps;
    }
    const float leftover = std::fmax(content.v[axis + 2] - fixed, 0.0f);
    float cursor = reverse ? content.v[axis] + content.v[axis + 2] : content.v[axis];
    std::vector<Box> out;
    out.reserve(slots.size());
    for (const Slot& slot : slots) {
        float length = slot.size[axis];
        if (slot.fill > 0.0f) {
            const float share = leftover * slot.fill;
            length = share / weights;
        }
        const auto [cross_at, cross_size] = across(slot, content, cross);
        float start = 0.0f;
        if (reverse) {
            start = cursor - length;
            cursor = start - spacing;
        } else {
            start = cursor;
            cursor = cursor + length;
            cursor = cursor + spacing;
        }
        Box r;
        r.v[axis] = start + slot.pos[axis];
        r.v[cross] = cross_at + slot.pos[cross];
        r.v[axis + 2] = length;
        r.v[cross + 2] = cross_size;
        out.push_back(r);
    }
    return out;
}

} // namespace detail

/// A layout's tweens and state transitions in progress (82c).
class Animator {
public:
    /// The state gone to last.
    std::string state;

    /// A property's value now: tweening, held where a tween left it, or at rest.
    [[nodiscard]] float value(std::string_view node, Property property) const {
        for (auto it = channels_.rbegin(); it != channels_.rend(); ++it) {
            if (it->node == node && it->property == property) {
                return it->value();
            }
        }
        if (const auto held = held_.find({std::string(node), property}); held != held_.end()) {
            return held->second;
        }
        return rest(property);
    }

    /// Starts an animation from its beginning; false when there is none of that name.
    bool play(const Layout& layout, std::string_view name) {
        const auto found = layout.animations.find(name);
        if (found == layout.animations.end()) {
            return false;
        }
        const Animation& animation = found->second;
        stop(name);
        float length = 0.0f;
        for (const Track& track : animation.tracks) {
            const float finish = track.delay + track.duration;
            length = finish > length ? finish : length;
        }
        for (const Track& track : animation.tracks) {
            std::erase_if(channels_, [&](const Channel& c) { return c.node == track.node && c.property == track.property; });
            channels_.push_back(Channel{track.node, track.property, track.from, track.to, track.delay, track.duration,
                                        track.curve, 0.0f, std::string(name), animation.looping, length});
        }
        return true;
    }

    /// Stops an animation where it is.
    void stop(std::string_view name) {
        std::vector<Channel> kept;
        for (Channel& channel : channels_) {
            if (channel.animation == name) {
                held_[{channel.node, channel.property}] = channel.value();
            } else {
                kept.push_back(std::move(channel));
            }
        }
        channels_ = std::move(kept);
    }

    /// Tweens to a state by the layout's transition; false when there is no such state.
    bool go_to(const Layout& layout, std::string_view to_state) {
        const auto found = layout.states.find(to_state);
        if (found == layout.states.end()) {
            return false;
        }
        struct Target {
            std::string node;
            Property property;
            float to;
        };
        std::vector<Target> targets;
        for (const auto& [name, values] : layout.states) {
            (void)name;
            for (const StateValue& set : values) {
                const bool known = std::any_of(targets.begin(), targets.end(), [&](const Target& t) {
                    return t.node == set.node && t.property == set.property;
                });
                if (!known) {
                    targets.push_back(Target{set.node, set.property, rest(set.property)});
                }
            }
        }
        for (const StateValue& set : found->second) {
            for (Target& t : targets) {
                if (t.node == set.node && t.property == set.property) {
                    t.to = set.value;
                    break;
                }
            }
        }
        for (Target& t : targets) {
            const float from = value(t.node, t.property);
            std::erase_if(channels_, [&](const Channel& c) { return c.node == t.node && c.property == t.property; });
            channels_.push_back(Channel{t.node, t.property, from, t.to, 0.0f, layout.transition_duration,
                                        TweenCurve{layout.transition_ease}, 0.0f, std::string(), false,
                                        layout.transition_duration});
        }
        state = std::string(to_state);
        return true;
    }

    /// Moves every tween on by `dt` seconds; ended ones hold their last value.
    void update(float dt) {
        std::vector<Channel> kept;
        for (Channel& channel : channels_) {
            channel.time += dt;
            if (channel.looping && channel.length > 0.0f) {
                while (channel.time >= channel.length) {
                    channel.time -= channel.length;
                }
            }
            if (channel.done()) {
                held_[{channel.node, channel.property}] = channel.to;
            } else {
                kept.push_back(std::move(channel));
            }
        }
        channels_ = std::move(kept);
    }

    /// Whether an animation (or, for an empty name, anything) is still moving.
    [[nodiscard]] bool playing(std::string_view name) const {
        return std::any_of(channels_.begin(), channels_.end(),
                           [&](const Channel& c) { return name.empty() || c.animation == name; });
    }

private:
    struct Channel {
        std::string node;
        Property property;
        float from;
        float to;
        float delay;
        float duration;
        TweenCurve curve;
        float time;
        std::string animation;
        bool looping;
        float length;

        [[nodiscard]] float value() const {
            ACKEE_LAYOUT_NO_CONTRACT
            if (time < delay) {
                return from;
            }
            if (duration <= 0.0f) {
                return to;
            }
            const float since = time - delay;
            const float t = since / duration;
            const float eased = curve.sample(t);
            const float span = to - from;
            const float step = span * eased;
            return from + step;
        }

        [[nodiscard]] bool done() const { return !looping && time >= delay + duration; }
    };

    std::vector<Channel> channels_;
    std::map<std::pair<std::string, Property>, float> held_;
};

namespace detail {

class Laying {
public:
    Laying(const Layout& layout, const Frame& frame, const Values& values, const Animator& animator)
        : layout_(layout), frame_(frame), values_(values), animator_(animator) {}

    std::vector<Placed> out;

    [[nodiscard]] const Value* lookup(std::string_view name) const {
        const auto it = values_.find(name);
        return it == values_.end() ? nullptr : &it->second;
    }

    [[nodiscard]] bool shown(const Node& node) const {
        if (node.visible.empty()) {
            return true;
        }
        std::string_view name = node.visible;
        bool wanted = true;
        if (name.starts_with('!')) {
            name.remove_prefix(1);
            wanted = false;
        }
        const Value* v = lookup(name);
        return (v && v->truthy()) == wanted;
    }

    void node(std::size_t index, std::uint32_t copy, Box rect, std::optional<Box> clip, float opacity) {
        ACKEE_LAYOUT_NO_CONTRACT
        const Node& n = layout_.nodes[index];
        if (n.kind == Kind::SizeBox) {
            float w = rect.v[2];
            float h = rect.v[3];
            if (w < n.min[0]) {
                w = n.min[0];
            }
            if (n.max[0] > 0.0f && w > n.max[0]) {
                w = n.max[0];
            }
            if (h < n.min[1]) {
                h = n.min[1];
            }
            if (n.max[1] > 0.0f && h > n.max[1]) {
                h = n.max[1];
            }
            if (n.aspect > 0.0f) {
                const float wide = h * n.aspect;
                if (wide < w) {
                    w = wide;
                } else {
                    h = w / n.aspect;
                }
            }
            const float dx = (rect.v[2] - w) * n.slot.pivot[0];
            rect.v[0] += dx;
            const float dy = (rect.v[3] - h) * n.slot.pivot[1];
            rect.v[1] += dy;
            rect.v[2] = w;
            rect.v[3] = h;
        }
        if (!n.opacity.empty()) {
            const Value* v = lookup(n.opacity);
            const float own = v ? static_cast<float>(v->number()) : 1.0f;
            opacity *= own;
        }
        if (!n.id.empty()) {
            for (const Property property : all_properties) {
                const float value = animator_.value(n.id, property);
                if (value == rest(property)) {
                    continue;
                }
                switch (property) {
                case Property::X: rect.v[0] += value; break;
                case Property::Y: rect.v[1] += value; break;
                case Property::Width: rect.v[2] += value; break;
                case Property::Height: rect.v[3] += value; break;
                case Property::Opacity: opacity *= value; break;
                case Property::Scale: {
                    const float w = rect.v[2] * value;
                    const float h = rect.v[3] * value;
                    const float dx = (rect.v[2] - w) * n.slot.pivot[0];
                    rect.v[0] += dx;
                    const float dy = (rect.v[3] - h) * n.slot.pivot[1];
                    rect.v[1] += dy;
                    rect.v[2] = w;
                    rect.v[3] = h;
                    break;
                }
                }
            }
        }
        out.push_back(Placed{index, copy, rect, clip, opacity});
        Box content{{rect.v[0] + n.padding[0], rect.v[1] + n.padding[1], rect.v[2] - n.padding[0] - n.padding[2],
                     rect.v[3] - n.padding[1] - n.padding[3]}};
        if (n.kind == Kind::SafeZone) {
            const Box safe{{frame_.safe[0], frame_.safe[1], frame_.screen[0] - frame_.safe[0] - frame_.safe[2],
                            frame_.screen[1] - frame_.safe[1] - frame_.safe[3]}};
            content = intersect(content, safe);
        }
        const std::uint32_t copies = n.repeat.empty() ? 1 : repeat_count(lookup(n.repeat));
        std::vector<std::pair<std::size_t, std::uint32_t>> kids;
        for (std::uint32_t c = 0; c < copies; ++c) {
            for (const std::size_t child : n.children) {
                if (shown(layout_.nodes[child])) {
                    kids.emplace_back(child, n.repeat.empty() ? copy : c);
                }
            }
        }
        std::vector<Slot> slots;
        slots.reserve(kids.size());
        for (const auto& [child, c] : kids) {
            (void)c;
            slots.push_back(layout_.nodes[child].slot);
        }
        switch (n.kind) {
        case Kind::HStack:
        case Kind::VStack: {
            const std::vector<Box> rects = stack(slots, content, n.kind == Kind::HStack ? 0 : 1, n.spacing[0], n.reverse);
            for (std::size_t i = 0; i < kids.size(); ++i) {
                node(kids[i].first, kids[i].second, rects[i], clip, opacity);
            }
            break;
        }
        case Kind::Grid: {
            const std::size_t columns = std::max<std::uint32_t>(n.columns, 1);
            const float pitch_x = n.cell[0] + n.spacing[0];
            const float pitch_y = n.cell[1] + n.spacing[1];
            for (std::size_t i = 0; i < kids.size(); ++i) {
                const float col = static_cast<float>(i % columns);
                const float row = static_cast<float>(i / columns);
                float x = 0.0f;
                if (n.reverse) {
                    const float right = content.v[0] + content.v[2];
                    const float step = (col + 1.0f) * pitch_x;
                    x = right - step;
                } else {
                    const float step = col * pitch_x;
                    x = content.v[0] + step;
                }
                const float step_y = row * pitch_y;
                const float y = content.v[1] + step_y;
                const Box r = place_anchored(slots[i], Box{{x, y, n.cell[0], n.cell[1]}});
                node(kids[i].first, kids[i].second, r, clip, opacity);
            }
            break;
        }
        case Kind::Scroll: {
            float total = 0.0f;
            for (const Slot& slot : slots) {
                total += slot.size[1];
            }
            if (slots.size() > 1) {
                const float gaps = n.spacing[0] * static_cast<float>(slots.size() - 1);
                total += gaps;
            }
            const float most = std::fmax(total - content.v[3], 0.0f);
            const Value* v = lookup(n.value);
            const float wanted = v ? static_cast<float>(v->number()) : 0.0f;
            const float offset = wanted > most ? most : wanted > 0.0f ? wanted : 0.0f;
            const Box inner = clip ? intersect(*clip, content) : content;
            float cursor = content.v[1] - offset;
            for (std::size_t i = 0; i < kids.size(); ++i) {
                const Slot& slot = slots[i];
                const float h = slot.size[1];
                const auto [x, w] = across(slot, content, 0);
                const Box r{{x + slot.pos[0], cursor + slot.pos[1], w, h}};
                cursor = cursor + h;
                cursor = cursor + n.spacing[0];
                node(kids[i].first, kids[i].second, r, inner, opacity);
            }
            break;
        }
        default:
            for (std::size_t i = 0; i < kids.size(); ++i) {
                const Box r = place_anchored(slots[i], content);
                node(kids[i].first, kids[i].second, r, clip, opacity);
            }
            break;
        }
    }

private:
    const Layout& layout_;
    const Frame& frame_;
    const Values& values_;
    const Animator& animator_;
};

[[nodiscard]] inline std::string pad(const std::string& text, std::size_t width, bool zero) {
    std::size_t length = 0;
    for (const char c : text) {
        length += (static_cast<unsigned char>(c) & 0xC0) != 0x80 ? 1 : 0;
    }
    if (length >= width) {
        return text;
    }
    const std::size_t fill = width - length;
    if (zero) {
        if (text.starts_with('-')) {
            return "-" + std::string(fill, '0') + text.substr(1);
        }
        return std::string(fill, '0') + text;
    }
    return std::string(fill, ' ') + text;
}

[[nodiscard]] inline std::string format_number(double n, std::optional<std::size_t> precision) {
    if (!std::isfinite(n)) {
        return "0";
    }
    const bool whole = std::trunc(n) == n && std::fabs(n) < 1e15;
    std::size_t decimals = 0;
    bool trim = false;
    if (precision) {
        decimals = *precision;
    } else if (!whole) {
        decimals = 2;
        trim = true;
    }
    double scale = 1.0;
    long long unit = 1;
    for (std::size_t i = 0; i < decimals; ++i) {
        scale *= 10.0;
        unit *= 10;
    }
    const double magnitude = std::fabs(n) * scale;
    if (magnitude >= 9e18) {
        return "0";
    }
    const long long scaled = static_cast<long long>(std::round(magnitude));
    std::string text;
    if (n < 0.0 && scaled != 0) {
        text += '-';
    }
    text += std::to_string(scaled / unit);
    if (decimals > 0) {
        std::string fraction = std::to_string(scaled % unit);
        while (fraction.size() < decimals) {
            fraction.insert(fraction.begin(), '0');
        }
        if (trim) {
            while (!fraction.empty() && fraction.back() == '0') {
                fraction.pop_back();
            }
        }
        if (!fraction.empty()) {
            text += '.';
            text += fraction;
        }
    }
    return text;
}

/// Rust's `str::parse::<usize>`, or 0.
[[nodiscard]] inline std::size_t parse_count(std::string_view s) {
    if (s.starts_with('+')) {
        s.remove_prefix(1);
    }
    if (s.empty() || s.size() > 18) {
        return 0;
    }
    std::size_t out = 0;
    for (const char c : s) {
        if (c < '0' || c > '9') {
            return 0;
        }
        out = out * 10 + static_cast<std::size_t>(c - '0');
    }
    return out;
}

} // namespace detail

/// A value as `{name:spec}` shows it.
[[nodiscard]] inline std::string format_value(const Value& value, std::string_view spec) {
    switch (value.type) {
    case Value::Type::Text: return value.text;
    case Value::Type::Bool: return value.flag ? "true" : "false";
    case Value::Type::Number: break;
    }
    bool zero = false;
    std::string_view rest_spec = spec;
    if (spec.starts_with('0') && spec.size() > 1) {
        zero = true;
        rest_spec = spec.substr(1);
    }
    std::string_view width_text = rest_spec;
    std::optional<std::size_t> precision;
    if (const std::size_t dot = rest_spec.find('.'); dot != std::string_view::npos) {
        width_text = rest_spec.substr(0, dot);
        precision = std::min<std::size_t>(detail::parse_count(rest_spec.substr(dot + 1)), 9);
    }
    return detail::pad(detail::format_number(value.number_, precision), detail::parse_count(width_text), zero);
}

/// Text with `{name}` replaced by values: `{n:05}` pads with zeros, `{n:5}` with spaces, `{n:.1}`
/// gives one decimal; a whole number shows without decimals and any other with up to two; `{{` is
/// a brace; a name without a value stays as written.
[[nodiscard]] inline std::string format_text(std::string_view template_text, const Values& values) {
    std::string out;
    std::string_view rest_text = template_text;
    for (;;) {
        const std::size_t open = rest_text.find('{');
        if (open == std::string_view::npos) {
            break;
        }
        out += rest_text.substr(0, open);
        const std::string_view after = rest_text.substr(open + 1);
        if (after.starts_with('{')) {
            out += '{';
            rest_text = after.substr(1);
            continue;
        }
        const std::size_t close = after.find('}');
        if (close == std::string_view::npos) {
            out += rest_text.substr(open);
            return out;
        }
        const std::string_view inside = after.substr(0, close);
        const std::size_t colon = inside.find(':');
        const std::string_view name = colon == std::string_view::npos ? inside : inside.substr(0, colon);
        const std::string_view spec = colon == std::string_view::npos ? std::string_view() : inside.substr(colon + 1);
        if (const auto it = values.find(name); it != values.end()) {
            out += format_value(it->second, spec);
        } else {
            out += rest_text.substr(open, close + 2);
        }
        rest_text = after.substr(close + 1);
    }
    out += rest_text;
    return out;
}

/// Lays a layout out: every node shown, in drawing order.
[[nodiscard]] inline std::vector<Placed> lay_out(const Layout& layout, const Frame& frame, const Values& values,
                                                 const Animator& animator) {
    detail::Laying laying(layout, frame, values, animator);
    if (!layout.nodes.empty() && laying.shown(layout.nodes[0])) {
        const Box rect = place_anchored(layout.nodes[0].slot, Box{{0.0f, 0.0f, frame.screen[0], frame.screen[1]}});
        laying.node(0, 0, rect, std::nullopt, 1.0f);
    }
    return std::move(laying.out);
}

/// A layout with its values, theme, animations and widget state: what a game keeps between frames
/// and draws once a frame.
class Ui {
public:
    Layout layout;
    Values values;
    /// The theme in force; the base styles for an empty or unknown name.
    std::string theme;
    Animator animator;
    Widgets widgets;
    /// The safe area's insets in UI units: left, top, right, bottom.
    float safe[4] = {0.0f, 0.0f, 0.0f, 0.0f};
    /// The asset the layout was loaded from (`load`), empty for one parsed from text.
    std::string path;
    /// The asset's generation when it was read (ABI 1.51's `asset_generation`), 0 for none.
    std::uint64_t generation = 0;

    explicit Ui(Layout l) : layout(std::move(l)) { widgets.theme = layout.kit_theme(""); }

    /// Reads a layout's text.
    [[nodiscard]] static std::optional<Ui> parse(std::string_view text, Error* error = nullptr) {
        std::optional<Layout> parsed = Layout::parse(text, error);
        if (!parsed) {
            return std::nullopt;
        }
        return Ui(std::move(*parsed));
    }

    /// Reads the layout at `path` in the assets (ABI 1.51's `Component::read_asset_text`),
    /// remembering where it came from for `reload_if_changed`. Empty, with an error at line 0, for
    /// a file that is not there or not UTF-8, and on an older host.
    [[nodiscard]] static std::optional<Ui> load(const Component& c, std::string_view path, Error* error = nullptr) {
        const std::uint64_t generation = c.asset_generation(path).value_or(0);
        const std::optional<std::string> text = c.read_asset_text(path);
        if (!text) {
            if (error != nullptr) {
                error->line = 0;
                error->message = "`" + std::string(path) + "` is not in the assets, or is not UTF-8 text";
            }
            return std::nullopt;
        }
        std::optional<Ui> ui = parse(*text, error);
        if (ui) {
            ui->path = std::string(path);
            ui->generation = generation;
        }
        return ui;
    }

    /// Reads the layout's file again when it has changed since it was read (its asset's
    /// generation moved: the editor's designer saved it), keeping the values, the theme, the
    /// animations and the widgets' focus. True when it reloaded; false when nothing changed, for a
    /// layout not loaded from the assets, and on an older host. A file that no longer reads as a
    /// layout is not taken (the layout drawn stays) until it changes again.
    bool reload_if_changed(const Component& c) {
        if (path.empty()) {
            return false;
        }
        const std::uint64_t now = c.asset_generation(path).value_or(0);
        if (now == 0 || now == generation) {
            return false;
        }
        generation = now;
        const std::optional<std::string> text = c.read_asset_text(path);
        if (!text) {
            return false;
        }
        std::optional<Layout> parsed = Layout::parse(*text);
        if (!parsed) {
            return false;
        }
        layout = std::move(*parsed);
        widgets.theme = layout.kit_theme(theme);
        firsts_.clear();
        return true;
    }

    void set(std::string_view name, double v) { values[std::string(name)] = Value::of(v); }
    void set(std::string_view name, float v) { set(name, static_cast<double>(v)); }
    void set(std::string_view name, int v) { set(name, static_cast<double>(v)); }
    void set(std::string_view name, bool v) { values[std::string(name)] = Value::of_bool(v); }
    void set(std::string_view name, std::string v) { values[std::string(name)] = Value::of_text(std::move(v)); }
    void set(std::string_view name, std::string_view v) { set(name, std::string(v)); }
    void set(std::string_view name, const char* v) { set(name, std::string(v)); }

    [[nodiscard]] double number(std::string_view name) const {
        const auto it = values.find(name);
        return it == values.end() ? 0.0 : it->second.number();
    }

    [[nodiscard]] bool flag(std::string_view name) const {
        const auto it = values.find(name);
        return it != values.end() && it->second.truthy();
    }

    [[nodiscard]] std::string text(std::string_view name) const {
        const auto it = values.find(name);
        return it != values.end() && it->second.type == Value::Type::Text ? it->second.text : std::string();
    }

    bool play(std::string_view name) { return animator.play(layout, name); }
    bool go_to(std::string_view state) { return animator.go_to(layout, state); }
    void update(float dt) { animator.update(dt); }

    /// Where every node is on a screen of this size.
    [[nodiscard]] std::vector<Placed> lay_out(Vec2 screen) const {
        Frame frame;
        frame.screen[0] = screen.x;
        frame.screen[1] = screen.y;
        for (int i = 0; i < 4; ++i) {
            frame.safe[i] = safe[i];
        }
        return ackee::layout::lay_out(layout, frame, values, animator);
    }

    /// Whether the node with this id was used this frame: a button pressed, a widget changed.
    [[nodiscard]] bool fired(std::string_view id) const {
        return std::find(fired_.begin(), fired_.end(), id) != fired_.end();
    }

    /// Every id fired this frame, in drawing order.
    [[nodiscard]] const std::vector<std::string>& events() const { return fired_; }

    /// Lays the layout out on the screen and draws it with the engine's input. Returns whether the
    /// player asked to go back.
    bool draw(Component& c) {
        const bool typing = widgets.typing();
        c.set_text_capture(typing);
        return draw_with(c, WidgetInput::read(c, typing));
    }

    /// Lays the layout out and draws it without taking input: a HUD, which has no widget to use.
    void show(Component& c) { (void)draw_with(c, WidgetInput{}); }

    /// As `draw`, with this input.
    bool draw_with(Component& c, WidgetInput input) {
        const std::vector<Placed> placed = lay_out(c.ui_screen_size());
        widgets.theme = layout.kit_theme(theme);
        fired_.clear();
        const std::optional<Vec2> mouse = input.mouse;
        const float wheel = input.wheel;
        const bool back = widgets.begin_with(std::move(input), false);
        std::optional<Box> clip;
        for (const Placed& p : placed) {
            if (p.clip != clip) {
                clip = p.clip;
                if (clip) {
                    c.ui_set_clip(Rect{clip->v[0], clip->v[1], clip->v[2], clip->v[3]});
                } else {
                    c.ui_set_clip(std::nullopt);
                }
            }
            if (draw_node(c, p, mouse, wheel)) {
                clip.reset();
            }
        }
        if (clip) {
            c.ui_set_clip(std::nullopt);
        }
        return back;
    }

private:
    static Color with_opacity(Color color, float opacity) {
        return Color::rgba(color.r, color.g, color.b, color.a * opacity);
    }

    bool draw_node(Component& c, const Placed& p, std::optional<Vec2> mouse, float wheel) {
        const Node& n = layout.nodes[p.node];
        const Rect rect{p.rect.v[0], p.rect.v[1], p.rect.v[2], p.rect.v[3]};
        const ResolvedStyle style = layout.style(n.style, theme);
        const bool enabled = n.enabled.empty() || flag(n.enabled);
        bool fire = false;
        bool clipped = false;
        switch (n.kind) {
        case Kind::Rect: {
            const Color fill = with_opacity(style.fill, p.opacity);
            if (style.radius > 0.0f) {
                c.ui_rounded_rect(rect, style.radius, fill);
            } else {
                c.ui_rect(rect, fill);
            }
            break;
        }
        case Kind::Panel: widgets.panel(c, rect); break;
        case Kind::Text: {
            const std::string shown = n.key.empty() ? format_text(n.text, values) : c.text(n.key);
            float x = rect.x;
            Align align = Align::Left;
            if (style.align == TextAlign::Center) {
                const float half = rect.width * 0.5f;
                x = rect.x + half;
                align = Align::Center;
            } else if (style.align == TextAlign::Right) {
                x = rect.x + rect.width;
                align = Align::Right;
            }
            c.ui_text(Vec2{x, rect.y}, style.size, shown, with_opacity(style.color, p.opacity), align);
            break;
        }
        case Kind::Image: (void)c.ui_image(rect, n.text, with_opacity(style.color, p.opacity)); break;
        case Kind::Scroll: {
            const bool inside = mouse && mouse->x >= rect.x && mouse->x < rect.x + rect.width && mouse->y >= rect.y &&
                                mouse->y < rect.y + rect.height;
            if (inside && wheel != 0.0f) {
                const double now = number(n.value) - static_cast<double>(wheel) * 40.0;
                set(n.value, now > 0.0 ? now : 0.0);
            }
            break;
        }
        case Kind::Button: fire = widgets.button(c, rect, format_text(n.text, values), enabled); break;
        case Kind::Toggle: {
            const std::string label = format_text(n.text, values);
            if (const std::optional<bool> now = widgets.toggle(c, rect, label, flag(n.value))) {
                set(n.value, *now);
                fire = true;
            }
            break;
        }
        case Kind::Slider: {
            const std::string label = format_text(n.text, values);
            const std::string shown = format_text(n.shown, values);
            const float at = static_cast<float>(number(n.value));
            if (const std::optional<float> now = widgets.slider(c, rect, label, at, shown)) {
                set(n.value, static_cast<double>(*now));
                fire = true;
            }
            break;
        }
        case Kind::Cycle: {
            const std::string label = format_text(n.text, values);
            const long long count = static_cast<long long>(std::max<std::size_t>(n.options.size(), 1));
            const long long at = ((detail::to_i64(number(n.value)) % count) + count) % count;
            const std::string shown =
                static_cast<std::size_t>(at) < n.options.size() ? n.options[static_cast<std::size_t>(at)] : std::string();
            const int step = widgets.cycle(c, rect, label, shown, enabled);
            if (step != 0) {
                const long long now = (((at + step) % count) + count) % count;
                set(n.value, static_cast<double>(now));
                fire = true;
            }
            break;
        }
        case Kind::List: {
            std::vector<std::string_view> rows(n.options.begin(), n.options.end());
            const std::size_t selected = detail::to_index(std::fmax(number(n.value), 0.0));
            std::size_t& first = firsts_[p.node];
            if (const std::optional<std::size_t> now = widgets.list(c, rect, rows, selected, first)) {
                set(n.value, static_cast<double>(*now));
                fire = true;
            }
            clipped = true;
            break;
        }
        case Kind::Tabs: {
            std::vector<std::string_view> tabs(n.options.begin(), n.options.end());
            const std::size_t selected = detail::to_index(std::fmax(number(n.value), 0.0));
            if (const std::optional<std::size_t> now = widgets.tabs(c, rect, tabs, selected)) {
                set(n.value, static_cast<double>(*now));
                fire = true;
            }
            break;
        }
        case Kind::TextField: {
            const std::string label = format_text(n.text, values);
            std::string edited = text(n.value);
            if (widgets.text_field(c, rect, label, edited, n.max_chars)) {
                set(n.value, std::move(edited));
                fire = true;
            }
            break;
        }
        case Kind::Overlay:
        case Kind::HStack:
        case Kind::VStack:
        case Kind::Grid:
        case Kind::SafeZone:
        case Kind::SizeBox:
        case Kind::Spacer: break;
        }
        if (fire && !n.id.empty()) {
            fired_.push_back(n.id);
        }
        return clipped;
    }

    std::vector<std::string> fired_;
    std::map<std::size_t, std::size_t> firsts_;
};

/// A layout on a stack of screens.
struct Screen {
    std::string name;
    Ui ui;
};

/// A stack of screens (82d): the top one takes the input, back closes it (unless its layout says
/// otherwise), a modal one dims the screens under it, and each makes its layout's input context
/// (Phase 54d) active while it is open.
class Screens {
public:
    /// Opens a screen on top, making its input context active.
    void push(Component& c, std::string_view name, Ui ui) {
        const std::string context = ui.layout.screen.input_context;
        if (!context.empty()) {
            c.push_input_context(context);
        }
        stack_.push_back(Screen{std::string(name), std::move(ui)});
    }

    /// Closes the top screen, making its input context inactive.
    std::optional<Screen> pop(Component& c) {
        if (stack_.empty()) {
            return std::nullopt;
        }
        Screen screen = std::move(stack_.back());
        stack_.pop_back();
        if (!screen.ui.layout.screen.input_context.empty()) {
            c.pop_input_context(screen.ui.layout.screen.input_context);
        }
        return screen;
    }

    [[nodiscard]] Screen* top() { return stack_.empty() ? nullptr : &stack_.back(); }
    [[nodiscard]] const Screen* top() const { return stack_.empty() ? nullptr : &stack_.back(); }

    /// The open screen of this name.
    [[nodiscard]] Screen* get(std::string_view name) {
        for (Screen& s : stack_) {
            if (s.name == name) {
                return &s;
            }
        }
        return nullptr;
    }

    [[nodiscard]] std::size_t size() const { return stack_.size(); }
    [[nodiscard]] bool empty() const { return stack_.empty(); }

    /// The screens' names, bottom first.
    [[nodiscard]] std::vector<std::string> names() const {
        std::vector<std::string> out;
        for (const Screen& s : stack_) {
            out.push_back(s.name);
        }
        return out;
    }

    /// Draws every screen, bottom first, with the engine's input for the top one. Returns the name
    /// of a screen back closed.
    std::optional<std::string> draw(Component& c) {
        const bool typing = top() && top()->ui.widgets.typing();
        c.set_text_capture(typing);
        return draw_with(c, WidgetInput::read(c, typing));
    }

    /// As `draw`, with this input for the top screen.
    std::optional<std::string> draw_with(Component& c, WidgetInput input) {
        const std::size_t count = stack_.size();
        bool back = false;
        for (std::size_t i = 0; i < count; ++i) {
            Screen& screen = stack_[i];
            const bool is_top = i + 1 == count;
            if (is_top && screen.ui.layout.screen.modal) {
                const Vec2 size = c.ui_screen_size();
                const float* dim = screen.ui.layout.screen.dim;
                c.ui_rect(Rect{0.0f, 0.0f, size.x, size.y}, Color::rgba(dim[0], dim[1], dim[2], dim[3]));
            }
            const bool pressed = screen.ui.draw_with(c, is_top ? std::move(input) : WidgetInput{});
            if (is_top) {
                back = pressed && screen.ui.layout.screen.back;
            }
        }
        if (back) {
            if (std::optional<Screen> closed = pop(c)) {
                return closed->name;
            }
        }
        return std::nullopt;
    }

private:
    std::vector<Screen> stack_;
};

} // namespace ackee::layout

#if defined(__GNUC__) && !defined(__clang__) && !defined(ACKEE_BUILDING_MODULE)
#pragma GCC pop_options
#endif
