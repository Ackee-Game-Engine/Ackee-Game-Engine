// Ackee C++ SDK — entities, keys, logging and other basic engine types.
#pragma once

#include "config.hpp"
#include "version.hpp"

#include <cstddef>
#include <cstdint>
#include <format>
#include <string_view>
#include <utility>

namespace ackee {

class Entity {
public:
    constexpr Entity() noexcept = default;
    constexpr explicit Entity(AckeeEntity raw) noexcept : raw_(raw) {}

    [[nodiscard]] constexpr std::uint32_t index() const noexcept { return raw_.index; }
    [[nodiscard]] constexpr std::uint32_t generation() const noexcept { return raw_.generation; }
    [[nodiscard]] constexpr AckeeEntity raw() const noexcept { return raw_; }

    friend constexpr bool operator==(const Entity& a, const Entity& b) noexcept {
        return a.raw_.index == b.raw_.index && a.raw_.generation == b.raw_.generation;
    }

private:
    AckeeEntity raw_{};
};

enum class Key : std::uint32_t {
    A = ACKEE_KEY_A, B = ACKEE_KEY_B, C = ACKEE_KEY_C, D = ACKEE_KEY_D, E = ACKEE_KEY_E,
    F = ACKEE_KEY_F, G = ACKEE_KEY_G, H = ACKEE_KEY_H, I = ACKEE_KEY_I, J = ACKEE_KEY_J,
    K = ACKEE_KEY_K, L = ACKEE_KEY_L, M = ACKEE_KEY_M, N = ACKEE_KEY_N, O = ACKEE_KEY_O,
    P = ACKEE_KEY_P, Q = ACKEE_KEY_Q, R = ACKEE_KEY_R, S = ACKEE_KEY_S, T = ACKEE_KEY_T,
    U = ACKEE_KEY_U, V = ACKEE_KEY_V, W = ACKEE_KEY_W, X = ACKEE_KEY_X, Y = ACKEE_KEY_Y,
    Z = ACKEE_KEY_Z,
    Digit0 = ACKEE_KEY_DIGIT_0, Digit1 = ACKEE_KEY_DIGIT_1, Digit2 = ACKEE_KEY_DIGIT_2,
    Digit3 = ACKEE_KEY_DIGIT_3, Digit4 = ACKEE_KEY_DIGIT_4, Digit5 = ACKEE_KEY_DIGIT_5,
    Digit6 = ACKEE_KEY_DIGIT_6, Digit7 = ACKEE_KEY_DIGIT_7, Digit8 = ACKEE_KEY_DIGIT_8,
    Digit9 = ACKEE_KEY_DIGIT_9,
    Space = ACKEE_KEY_SPACE, Enter = ACKEE_KEY_ENTER, Escape = ACKEE_KEY_ESCAPE,
    Tab = ACKEE_KEY_TAB, Backspace = ACKEE_KEY_BACKSPACE,
    Left = ACKEE_KEY_LEFT, Right = ACKEE_KEY_RIGHT, Up = ACKEE_KEY_UP, Down = ACKEE_KEY_DOWN,
    ShiftLeft = ACKEE_KEY_SHIFT_LEFT, ShiftRight = ACKEE_KEY_SHIFT_RIGHT,
    ControlLeft = ACKEE_KEY_CONTROL_LEFT, ControlRight = ACKEE_KEY_CONTROL_RIGHT,
    AltLeft = ACKEE_KEY_ALT_LEFT, AltRight = ACKEE_KEY_ALT_RIGHT,
    Backquote = ACKEE_KEY_BACKQUOTE, Minus = ACKEE_KEY_MINUS, Equal = ACKEE_KEY_EQUAL,
    Period = ACKEE_KEY_PERIOD, F1 = ACKEE_KEY_F1,
};

enum class MouseButton : std::uint32_t {
    Left = ACKEE_MOUSE_LEFT,
    Right = ACKEE_MOUSE_RIGHT,
    Middle = ACKEE_MOUSE_MIDDLE,
};

/// Horizontal alignment of UI text relative to its position.
enum class Align : std::uint32_t {
    Left = ACKEE_ALIGN_LEFT,
    Center = ACKEE_ALIGN_CENTER,
    Right = ACKEE_ALIGN_RIGHT,
};

/// Width of a line of UI text in UI units (the UI font is monospace).
[[nodiscard]] constexpr float text_width(std::string_view text, float size) noexcept {
    std::size_t characters = 0;
    for (const char c : text) {
        // Count UTF-8 sequence starts, not continuation bytes.
        if ((static_cast<unsigned char>(c) & 0xC0) != 0x80) {
            ++characters;
        }
    }
    return static_cast<float>(characters) * 0.6021f * size;
}

/// Times a region in the engine's profiler until destroyed. See `Component::profile`.
class ProfileScope {
public:
    ProfileScope(const AckeeApi& api, void* host) noexcept : api_(&api), host_(host) {}
    ProfileScope(const ProfileScope&) = delete;
    ProfileScope& operator=(const ProfileScope&) = delete;
    ~ProfileScope() { api_->profile_end(host_); }

private:
    const AckeeApi* api_;
    void* host_;
};

enum class LogLevel : std::uint32_t {
    Trace = ACKEE_LOG_TRACE,
    Debug = ACKEE_LOG_DEBUG,
    Info = ACKEE_LOG_INFO,
    Warn = ACKEE_LOG_WARN,
    Error = ACKEE_LOG_ERROR,
};

namespace detail {

inline const AckeeApi*& api_storage() noexcept {
    static const AckeeApi* api = nullptr;
    return api;
}

} // namespace detail

/// Writes a message to the engine log. Safe to call anywhere once the module is loaded.
inline void log(LogLevel level, std::string_view message) noexcept {
    if (const AckeeApi* api = detail::api_storage()) {
        api->log(nullptr, static_cast<std::uint32_t>(level), message.data(), message.size());
    }
}

template <class... Args>
void log_info(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Info, std::format(fmt, std::forward<Args>(args)...));
}

template <class... Args>
void log_warn(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Warn, std::format(fmt, std::forward<Args>(args)...));
}

template <class... Args>
void log_error(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Error, std::format(fmt, std::forward<Args>(args)...));
}

} // namespace ackee
