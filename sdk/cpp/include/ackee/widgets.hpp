// A widget kit (Phase 59f): buttons, toggles, cyclers, sliders, lists, tabs, text fields and
// rebinding rows, over the `ui_*` draws, that work with the mouse, the keyboard and a pad
// alike. The Rust SDK has the same kit (`ackee::widgets`), drawing the same rectangles and text
// from the same input: change one, change the other.
//
// It is immediate mode. A screen calls `Widgets::begin` once a frame and then one method per
// widget, in order; each widget draws itself and says whether it was used. Every focusable
// widget takes the next index, and `Widgets::focus` is the index the keyboard or pad is on: Up
// and Down (W and S, Tab, the d-pad) move it, skipping disabled widgets, and moving the mouse
// over a widget focuses it. Enter, Space or the pad's south button uses the focused widget;
// Left and Right step a cycler, a slider or a toggle; Q and E or the bumpers switch tabs. While
// a text field has the focus, letters are text and only the arrows, Tab and Enter move.
//
// Each widget also tells a screen reader what it is (ABI 1.49's `ui_accessible`): its role, its
// label with its value (`Volume: 80%`, `Invert Y: on`) and whether it has the focus.
//
//     bool back = ui.begin(*this, false);
//     if (ui.button(*this, {40.0f, 100.0f, 300.0f, 36.0f}, "Play", true)) { /* start */ }
//
// `Widgets::begin_with` takes the input from the caller instead of the engine: for a scripted
// run, a replay, or a menu driven by something else.
#pragma once

#include "core.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <format>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace ackee {

/// The kit's colours and sizes; the defaults are Breachline's.
struct Theme {
    Color accent = Color::rgb(0.25f, 0.85f, 1.0f);
    Color text = Color::rgb(0.86f, 0.9f, 0.94f);
    Color dim = Color::rgb(0.45f, 0.5f, 0.56f);
    Color panel = Color::rgba(0.03f, 0.045f, 0.06f, 0.9f);
    Color idle = Color::rgba(0.1f, 0.13f, 0.16f, 0.92f);
    Color lit = Color::rgba(0.1f, 0.32f, 0.42f, 0.96f);
    Color off = Color::rgba(0.07f, 0.08f, 0.09f, 0.8f);
    Color well = Color::rgba(0.0f, 0.0f, 0.0f, 0.6f);
    float text_size = 17.0f;
    float row = 36.0f;
};

/// One frame's input to the kit: what `WidgetInput::read` gathers from the engine, or what a
/// scripted run supplies to `Widgets::begin_with`.
struct WidgetInput {
    std::optional<Vec2> mouse;
    bool click = false;
    bool held = false;
    float wheel = 0.0f;
    bool accept = false;
    bool back = false;
    bool up = false;
    bool down = false;
    bool left = false;
    bool right = false;
    bool previous_tab = false;
    bool next_tab = false;
    std::string typed;
    bool erase = false;

    /// This frame's mouse, keyboard and the player's pad. With `typing` letters and Space are
    /// text, not movement, and the typed text is read.
    static WidgetInput read(const Component& c, bool typing);
};

namespace detail {
/// The Unicode scalar values of UTF-8 text (which the engine hands over valid).
inline std::vector<std::pair<char32_t, std::string_view>> scalars(std::string_view text) {
    std::vector<std::pair<char32_t, std::string_view>> out;
    std::size_t i = 0;
    while (i < text.size()) {
        const auto lead = static_cast<unsigned char>(text[i]);
        const std::size_t length = lead < 0x80 ? 1 : lead < 0xE0 ? 2 : lead < 0xF0 ? 3 : 4;
        const std::size_t n = std::min(length, text.size() - i);
        char32_t value = length == 1 ? lead : lead & (0x7F >> length);
        for (std::size_t k = 1; k < n; ++k) {
            value = (value << 6) | (static_cast<unsigned char>(text[i + k]) & 0x3F);
        }
        out.emplace_back(value, text.substr(i, n));
        i += n;
    }
    return out;
}
/// Rust's `char::is_control`: the C0 and C1 controls and DEL.
constexpr bool is_control(char32_t c) { return c < 0x20 || (c >= 0x7F && c <= 0x9F); }
} // namespace detail

/// The kit's state between frames: which widget has the focus, and what the last frame drew.
class Widgets {
public:
    Theme theme;
    /// Which widget the keyboard and pad are on.
    std::size_t focus = 0;
    /// A widget was used this frame (play a click), or the focus moved onto one (a hover).
    bool clicked = false;
    bool hovered = false;

    Widgets() = default;
    explicit Widgets(Theme t) : theme(t) {}

    /// Whether a text field has the focus: letters are text.
    [[nodiscard]] bool typing() const {
        return std::find(last_text_fields_.begin(), last_text_fields_.end(), focus) != last_text_fields_.end();
    }

    /// Starts a frame with the engine's input. Returns whether the player asked to go back
    /// (Escape, the pad's east button). `capturing` is for while a key is being bound.
    bool begin(Component& c, bool capturing) {
        const bool typing_now = !capturing && typing();
        c.set_text_capture(typing_now);
        return begin_with(WidgetInput::read(c, typing_now), capturing);
    }

    /// Starts a frame with this input. As `begin`.
    bool begin_with(WidgetInput input, bool capturing) {
        last_count_ = count_;
        count_ = 0;
        last_enabled_ = std::exchange(enabled_, {});
        last_text_fields_ = std::exchange(text_fields_, {});
        clicked = false;
        hovered = false;
        if (input.mouse && last_mouse_) {
            const float dx = input.mouse->x - last_mouse_->x;
            const float dy = input.mouse->y - last_mouse_->y;
            mouse_moved_ = dx * dx + dy * dy > 0.25f;
        } else {
            mouse_moved_ = input.mouse.has_value();
        }
        last_mouse_ = input.mouse;
        if (!input.held) {
            dragging_.reset();
        }
        const bool back = input.back;
        input_ = std::move(input);
        if (capturing) {
            WidgetInput kept;
            kept.mouse = input_.mouse;
            kept.held = input_.held;
            input_ = std::move(kept);
        } else if (last_count_ > 0) {
            focus = std::min(focus, last_count_ - 1);
            if (input_.up) {
                step_focus(last_count_ - 1);
                hovered = true;
            } else if (input_.down) {
                step_focus(1);
                hovered = true;
            } else if (!usable(focus)) {
                step_focus(1);
            }
        }
        return back;
    }

    /// Forgets where the focus was: call when the screen changes.
    void reset(std::size_t to) {
        focus = to;
        count_ = 0;
        last_count_ = 0;
        enabled_.clear();
        last_enabled_.clear();
        text_fields_.clear();
        last_text_fields_.clear();
        dragging_.reset();
        hovered_last_.reset();
    }

    /// A panel behind a screen's widgets.
    void panel(Component& c, Rect rect) const {
        c.ui_rect(rect, theme.panel);
        c.ui_rect(Rect{rect.x, rect.y, rect.width, 2.0f}, theme.accent);
    }

    /// A heading centred on `centre`.
    void heading(Component& c, float centre, float y, std::string_view text) const {
        c.ui_text(Vec2{centre, y}, 30.0f, text, theme.text, Align::Center);
    }

    /// A button. True on the frame it is clicked, or accepted with the focus on it.
    bool button(Component& c, Rect rect, std::string_view label, bool enabled) {
        const auto [index, lit, over] = next(rect, enabled);
        (void)index;
        c.ui_accessible(AccessRole::Button, label, lit);
        frame(c, rect, lit, enabled);
        const Color colour = enabled ? theme.text : theme.dim;
        const float size = std::fmin(rect.height * 0.5f, 20.0f);
        c.ui_text(Vec2{rect.x + rect.width / 2.0f, rect.y + (rect.height - size) / 2.0f}, size, label, colour,
                  Align::Center);
        const bool used = enabled && ((over && input_.click) || (lit && input_.accept));
        if (used) {
            use_press();
        }
        return used;
    }

    /// A labelled box that is ticked or not. The new value on the frame it is flipped.
    std::optional<bool> toggle(Component& c, Rect rect, std::string_view label, bool value) {
        const auto [index, lit, over] = next(rect, true);
        (void)index;
        c.ui_accessible(AccessRole::Toggle, std::format("{}: {}", label, value ? "on" : "off"), lit);
        frame(c, rect, lit, true);
        draw_label(c, rect, label, true);
        const float side = 18.0f;
        const Rect tick{rect.x + rect.width - 14.0f - side, rect.y + (rect.height - side) / 2.0f, side, side};
        c.ui_rect(tick, theme.well);
        if (value) {
            c.ui_rect(Rect{tick.x + 4.0f, tick.y + 4.0f, side - 8.0f, side - 8.0f}, theme.accent);
        }
        const bool flip = (over && input_.click) || (lit && (input_.accept || input_.left || input_.right));
        if (!flip) {
            return std::nullopt;
        }
        use_press();
        return !value;
    }

    /// A labelled value with an arrow either side. Returns -1, 0 or 1: which way to step.
    int cycle(Component& c, Rect rect, std::string_view label, std::string_view value, bool enabled) {
        const auto [index, lit, over] = next(rect, enabled);
        (void)index;
        c.ui_accessible(AccessRole::Cycle, std::format("{}: {}", label, value), lit);
        frame(c, rect, lit, enabled);
        const float y = draw_label(c, rect, label, enabled);
        const float size = theme.text_size;
        const Rect f = field(rect);
        const Color value_colour = enabled ? theme.accent : theme.dim;
        c.ui_text(Vec2{f.x + f.width / 2.0f, y}, size, value, value_colour, Align::Center);
        if (!enabled) {
            return 0;
        }
        c.ui_text(Vec2{f.x + 8.0f, y}, size, "<", theme.dim, Align::Left);
        c.ui_text(Vec2{f.x + f.width - 8.0f, y}, size, ">", theme.dim, Align::Right);
        int step = 0;
        if (over && input_.click) {
            const bool back = input_.mouse && input_.mouse->x < f.x + f.width / 3.0f && input_.mouse->x >= f.x;
            step = back ? -1 : 1;
        } else if (lit && (input_.right || input_.accept)) {
            step = 1;
        } else if (lit && input_.left) {
            step = -1;
        }
        if (step != 0) {
            use_press();
        }
        return step;
    }

    /// A slider over 0 to 1, with `text` at its right. The new value while it is being changed.
    std::optional<float> slider(Component& c, Rect rect, std::string_view label, float value, std::string_view text) {
        const auto [index, lit, over] = next(rect, true);
        c.ui_accessible(AccessRole::Slider, std::format("{}: {}", label, text), lit);
        frame(c, rect, lit, true);
        const float y = draw_label(c, rect, label, true);
        const Rect track{rect.x + rect.width * 0.5f + 10.0f, rect.y + rect.height / 2.0f - 3.0f,
                         rect.width * 0.5f - 90.0f, 6.0f};
        c.ui_rect(track, theme.well);
        const float filled = track.width * std::clamp(value, 0.0f, 1.0f);
        c.ui_rect(Rect{track.x, track.y, filled, track.height}, theme.accent);
        c.ui_rect(Rect{track.x + filled - 4.0f, track.y - 6.0f, 8.0f, 18.0f}, theme.text);
        c.ui_text(Vec2{rect.x + rect.width - 12.0f, y}, theme.text_size, text, theme.accent, Align::Right);
        if (over && input_.click) {
            dragging_ = index;
            use_press();
        }
        if (dragging_ == index && input_.mouse) {
            const float now = std::clamp((input_.mouse->x - track.x) / track.width, 0.0f, 1.0f);
            if (now != value) {
                return now;
            }
            return std::nullopt;
        }
        if (lit && input_.right) {
            return std::fmin(value + 0.05f, 1.0f);
        }
        if (lit && input_.left) {
            return std::fmax(value - 0.05f, 0.0f);
        }
        return std::nullopt;
    }

    /// A list of rows, `selected` marked, scrolled so `first` is the top row shown. The row
    /// chosen, on the frame it is clicked or accepted.
    std::optional<std::size_t> list(Component& c, Rect rect, std::span<const std::string_view> items,
                                    std::size_t selected, std::size_t& first) {
        const float row = theme.row;
        const float rows = rect.height / row;
        const std::size_t shown = std::max<std::size_t>(rows > 0.0f ? static_cast<std::size_t>(rows) : 0, 1);
        const std::size_t start = count_;
        if (focus >= start && focus < start + items.size()) {
            const std::size_t focused = focus - start;
            if (focused < first) {
                first = focused;
            } else if (focused >= first + shown) {
                first = focused + 1 - shown;
            }
        }
        if (input_.wheel != 0.0f && inside(rect)) {
            first = input_.wheel > 0.0f ? (first > 0 ? first - 1 : 0) : first + 1;
        }
        first = std::min(first, items.size() > shown ? items.size() - shown : std::size_t{0});
        c.ui_rect(rect, theme.well);
        c.ui_set_clip(rect);
        std::optional<std::size_t> chosen;
        for (std::size_t i = 0; i < items.size(); ++i) {
            const bool visible = i >= first && i < first + shown;
            const Rect place = visible ? Rect{rect.x, rect.y + static_cast<float>(i - first) * row, rect.width, row}
                                       : Rect{rect.x, rect.y, 0.0f, 0.0f};
            const auto [index, lit, over] = next(place, true);
            (void)index;
            c.ui_accessible(AccessRole::ListItem, items[i], lit);
            if (visible) {
                frame(c, place, lit, true);
                const Color colour = i == selected ? theme.accent : theme.text;
                const float size = theme.text_size;
                const float y = place.y + (place.height - size) / 2.0f;
                c.ui_text(Vec2{place.x + 14.0f, y}, size, items[i], colour, Align::Left);
                if (i == selected) {
                    c.ui_rect(Rect{place.x + place.width - 14.0f, place.y + row / 2.0f - 3.0f, 6.0f, 6.0f}, colour);
                }
            }
            if ((over && input_.click) || (lit && input_.accept)) {
                use_press();
                chosen = i;
            }
        }
        c.ui_set_clip(std::nullopt);
        return chosen;
    }

    /// A row of tabs across `rect`, `selected` lit. The tab to show, on the frame it changes.
    std::optional<std::size_t> tabs(Component& c, Rect rect, std::span<const std::string_view> labels,
                                    std::size_t selected) {
        if (labels.empty()) {
            return std::nullopt;
        }
        const float width = rect.width / static_cast<float>(labels.size());
        std::optional<std::size_t> chosen;
        for (std::size_t i = 0; i < labels.size(); ++i) {
            const Rect tab{rect.x + static_cast<float>(i) * width, rect.y, width, rect.height};
            // Not focusable: a screen reader hears which is selected from its label.
            c.ui_accessible(AccessRole::Tab, std::format("{}: {}", labels[i], i == selected ? "selected" : "not selected"),
                            false);
            c.ui_rect(tab, i == selected ? theme.lit : theme.idle);
            if (i == selected) {
                c.ui_rect(Rect{tab.x, tab.y + tab.height - 3.0f, tab.width, 3.0f}, theme.accent);
            }
            const float size = theme.text_size;
            const Color colour = i == selected ? theme.text : theme.dim;
            c.ui_text(Vec2{tab.x + tab.width / 2.0f, tab.y + (tab.height - size) / 2.0f}, size, labels[i], colour,
                      Align::Center);
            if (input_.click && inside(tab) && i != selected) {
                chosen = i;
            }
        }
        const std::size_t count = labels.size();
        if (!chosen && input_.previous_tab) {
            chosen = (selected + count - 1) % count;
        } else if (!chosen && input_.next_tab) {
            chosen = (selected + 1) % count;
        }
        if (chosen) {
            use_press();
            input_.previous_tab = false;
            input_.next_tab = false;
        }
        return chosen;
    }

    /// A labelled text field holding `text`, up to `max_chars` characters. True on a frame the
    /// text changed.
    bool text_field(Component& c, Rect rect, std::string_view label, std::string& text, std::size_t max_chars) {
        const auto [index, lit, over] = next(rect, true);
        (void)over;
        c.ui_accessible(AccessRole::TextField, std::format("{}: {}", label, text), lit);
        text_fields_.push_back(index);
        frame(c, rect, lit, true);
        const float y = draw_label(c, rect, label, true);
        const Rect f = field(rect);
        const Rect well{f.x, f.y + 4.0f, f.width - 10.0f, f.height - 8.0f};
        c.ui_rect(well, theme.well);
        bool changed = false;
        if (lit) {
            std::size_t length = detail::scalars(text).size();
            for (const auto& [scalar, bytes] : detail::scalars(input_.typed)) {
                if (!detail::is_control(scalar) && length < max_chars) {
                    text.append(bytes);
                    ++length;
                    changed = true;
                }
            }
            if (input_.erase && !text.empty()) {
                const auto all = detail::scalars(text);
                text.resize(text.size() - all.back().second.size());
                changed = true;
            }
            input_.typed.clear();
            input_.erase = false;
        }
        const float size = theme.text_size;
        c.ui_text(Vec2{well.x + 8.0f, y}, size, text, theme.text, Align::Left);
        if (lit) {
            const float caret = well.x + 8.0f + text_width(text, size);
            c.ui_rect(Rect{caret, y, 2.0f, size}, theme.accent);
        }
        return changed;
    }

    /// A row naming an action and what it is bound to; `waiting` while it is being rebound.
    /// True on the frame the player asks to rebind it.
    bool rebind(Component& c, Rect rect, std::string_view action, std::string_view binding, bool waiting) {
        const auto [index, lit, over] = next(rect, true);
        (void)index;
        const std::string_view shown = waiting ? std::string_view{"Press a key..."} : binding;
        c.ui_accessible(AccessRole::Button, std::format("{}: {}", action, shown), lit);
        frame(c, rect, lit || waiting, true);
        const float y = draw_label(c, rect, action, true);
        c.ui_text(Vec2{rect.x + rect.width - 14.0f, y}, theme.text_size, shown, theme.accent, Align::Right);
        const bool used = !waiting && ((over && input_.click) || (lit && input_.accept));
        if (used) {
            use_press();
        }
        return used;
    }

private:
    struct Next {
        std::size_t index;
        bool lit;
        bool over;
    };

    std::size_t count_ = 0;
    std::size_t last_count_ = 0;
    std::vector<bool> enabled_;
    std::vector<bool> last_enabled_;
    std::vector<std::size_t> text_fields_;
    std::vector<std::size_t> last_text_fields_;
    std::optional<Vec2> last_mouse_;
    bool mouse_moved_ = false;
    WidgetInput input_;
    std::optional<std::size_t> dragging_;
    std::optional<std::size_t> hovered_last_;

    [[nodiscard]] bool usable(std::size_t index) const {
        return index < last_enabled_.size() ? last_enabled_[index] : true;
    }

    void step_focus(std::size_t by) {
        for (std::size_t i = 0; i < last_count_; ++i) {
            focus = (focus + by) % last_count_;
            if (usable(focus)) {
                return;
            }
        }
    }

    [[nodiscard]] bool inside(Rect rect) const {
        if (!input_.mouse) {
            return false;
        }
        const Vec2 m = *input_.mouse;
        return m.x >= rect.x && m.x < rect.x + rect.width && m.y >= rect.y && m.y < rect.y + rect.height;
    }

    Next next(Rect rect, bool enabled) {
        const std::size_t index = count_++;
        enabled_.push_back(enabled);
        const bool over = enabled && inside(rect);
        if (over && (mouse_moved_ || input_.click) && focus != index) {
            focus = index;
            if (hovered_last_ != index) {
                hovered = true;
            }
        }
        if (over) {
            hovered_last_ = index;
        }
        return Next{index, focus == index, over};
    }

    void use_press() {
        clicked = true;
        input_.click = false;
        input_.accept = false;
    }

    void frame(Component& c, Rect rect, bool lit, bool enabled) const {
        const Color fill = !enabled ? theme.off : lit ? theme.lit : theme.idle;
        c.ui_rect(rect, fill);
        if (lit && enabled) {
            c.ui_rect(Rect{rect.x, rect.y, 3.0f, rect.height}, theme.accent);
        }
    }

    float draw_label(Component& c, Rect rect, std::string_view label, bool enabled) const {
        const float size = theme.text_size;
        const float y = rect.y + (rect.height - size) / 2.0f;
        c.ui_text(Vec2{rect.x + 14.0f, y}, size, label, enabled ? theme.text : theme.dim, Align::Left);
        return y;
    }

    [[nodiscard]] static Rect field(Rect rect) {
        return Rect{rect.x + rect.width * 0.5f, rect.y, rect.width * 0.5f, rect.height};
    }
};

inline WidgetInput WidgetInput::read(const Component& c, bool typing) {
    const auto key = [&](Key k) { return c.key_pressed(k); };
    const auto pad = [&](PadButton b) { return c.pad_pressed(b, Pad::player()); };
    const bool letters = !typing;
    WidgetInput in;
    in.mouse = c.mouse_position();
    in.click = c.mouse_pressed(MouseButton::Left);
    in.held = c.mouse_down(MouseButton::Left);
    in.wheel = c.mouse_wheel().y;
    in.accept = key(Key::Enter) || (letters && key(Key::Space)) || pad(PadButton::South);
    in.back = key(Key::Escape) || pad(PadButton::East);
    in.up = key(Key::Up) || (letters && key(Key::W)) || pad(PadButton::DPadUp);
    in.down = key(Key::Down) || (letters && key(Key::S)) || key(Key::Tab) || pad(PadButton::DPadDown);
    in.left = key(Key::Left) || (letters && key(Key::A)) || pad(PadButton::DPadLeft);
    in.right = key(Key::Right) || (letters && key(Key::D)) || pad(PadButton::DPadRight);
    in.previous_tab = (letters && key(Key::Q)) || pad(PadButton::LeftBumper);
    in.next_tab = (letters && key(Key::E)) || pad(PadButton::RightBumper);
    if (typing) {
        in.typed = c.input_text();
    }
    in.erase = typing && key(Key::Backspace);
    return in;
}

} // namespace ackee
