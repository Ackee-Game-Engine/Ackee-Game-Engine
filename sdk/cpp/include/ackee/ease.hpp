// Ackee C++ SDK — easing curves (Phase 31f).
//
// The same set the Rust SDK has (`ackee::ease`), with the same formulas, so gameplay in either
// language eases to the same bits. Only polynomial and piecewise curves are here — quadratic to
// quintic, smoothstep and smootherstep, back and bounce — because they are made of additions and
// multiplications, which IEEE 754 rounds the same way in every language; sine, exponential and
// elastic curves would depend on each language's maths library, so they are left out. The
// graph's `Tween` node eases with the same curves (its `Ease` pin, linear by default).
//
// Each function takes the progress `t`, clamped to [0, 1] (a NaN is 0), and returns the eased
// progress: 0 at 0 and 1 at 1. Back curves overshoot in between. The operations are written one
// at a time, in the Rust SDK's order, and clang and GCC are told not to fuse a multiply and an
// add (MSVC's /fp:precise does not), so no FMA changes a bit.
//
//     const float y = ackee::ease::cubic_out(t);
//     const float z = ackee::ease::apply(ackee::Ease::BounceOut, t);
#pragma once

#include "config.hpp"

#include <array>
#include <bit>
#include <initializer_list>
#include <cstdint>

#if defined(__clang__)
#define ACKEE_EASE_NO_CONTRACT _Pragma("clang fp contract(off)")
#else
#define ACKEE_EASE_NO_CONTRACT
#endif

// GCC fuses a multiply and an add into an FMA wherever the target has one (-march=native,
// -mfma), whatever the language mode, which changes bits; this header asks it not to. Not in
// the `ackee` module, where GCC 14 crashes writing the pragma's options (an internal compiler
// error in cp/module.cc); the module's target passes -ffp-contract=off instead.
#if defined(__GNUC__) && !defined(__clang__) && !defined(ACKEE_BUILDING_MODULE)
#pragma GCC push_options
#pragma GCC optimize("fp-contract=off")
#endif

namespace ackee {

/// An easing curve, numbered as the Rust SDK and the graph's `Tween` node number them.
enum class Ease : std::uint32_t {
    Linear = 0,
    QuadIn = 1,
    QuadOut = 2,
    QuadInOut = 3,
    CubicIn = 4,
    CubicOut = 5,
    CubicInOut = 6,
    QuartIn = 7,
    QuartOut = 8,
    QuartInOut = 9,
    QuintIn = 10,
    QuintOut = 11,
    QuintInOut = 12,
    Smoothstep = 13,
    Smootherstep = 14,
    BackIn = 15,
    BackOut = 16,
    BackInOut = 17,
    BounceIn = 18,
    BounceOut = 19,
    BounceInOut = 20,
};

namespace ease {

/// Every curve, in number order.
inline constexpr std::array<Ease, 21> all{
    Ease::Linear,     Ease::QuadIn,       Ease::QuadOut,  Ease::QuadInOut, Ease::CubicIn,
    Ease::CubicOut,   Ease::CubicInOut,   Ease::QuartIn,  Ease::QuartOut,  Ease::QuartInOut,
    Ease::QuintIn,    Ease::QuintOut,     Ease::QuintInOut, Ease::Smoothstep, Ease::Smootherstep,
    Ease::BackIn,     Ease::BackOut,      Ease::BackInOut, Ease::BounceIn,  Ease::BounceOut,
    Ease::BounceInOut,
};

/// `t` in [0, 1], with a NaN as 0.
[[nodiscard]] inline float clamp01(float t) noexcept {
    if (t > 0.0f) {
        return t < 1.0f ? t : 1.0f;
    }
    return 0.0f;
}

/// `a` to `b` by `t`, unclamped: `a + (b - a)·t`.
[[nodiscard]] inline float lerp(float a, float b, float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float span = b - a;
    const float step = span * t;
    return a + step;
}

namespace detail {

[[nodiscard]] inline float power(float t, std::uint32_t n) noexcept {
    float result = t;
    for (std::uint32_t i = 1; i < n; ++i) {
        result *= t;
    }
    return result;
}

[[nodiscard]] inline float power_out(float t, std::uint32_t n) noexcept {
    const float u = 1.0f - t;
    return 1.0f - power(u, n);
}

[[nodiscard]] inline float power_in_out(float t, std::uint32_t n) noexcept {
    ACKEE_EASE_NO_CONTRACT
    if (t < 0.5f) {
        const float scale = power(2.0f, n - 1);
        return scale * power(t, n);
    }
    const float two_t = 2.0f * t;
    const float u = 2.0f - two_t;
    const float half = power(u, n) * 0.5f;
    return 1.0f - half;
}

[[nodiscard]] inline float smoothstep(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float two_t = 2.0f * t;
    const float tail = 3.0f - two_t;
    return t * t * tail;
}

[[nodiscard]] inline float smootherstep(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float six_t = t * 6.0f;
    const float inner = six_t - 15.0f;
    const float scaled = t * inner;
    const float tail = scaled + 10.0f;
    return t * t * t * tail;
}

inline constexpr float back_c1 = 1.70158f;
inline constexpr float back_c2 = 2.5949095f;
inline constexpr float back_c3 = 2.70158f;

[[nodiscard]] inline float back_in(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float cubic = back_c3 * t * t * t;
    const float square = back_c1 * t * t;
    return cubic - square;
}

[[nodiscard]] inline float back_out(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float u = t - 1.0f;
    const float cubic = back_c3 * u * u * u;
    const float square = back_c1 * u * u;
    const float sum = 1.0f + cubic;
    return sum + square;
}

[[nodiscard]] inline float back_in_out(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float two_t = 2.0f * t;
    if (t < 0.5f) {
        const float slope = (back_c2 + 1.0f) * two_t;
        const float inner = slope - back_c2;
        const float value = two_t * two_t * inner;
        return value * 0.5f;
    }
    const float u = two_t - 2.0f;
    const float slope = (back_c2 + 1.0f) * u;
    const float inner = slope + back_c2;
    const float value = u * u * inner;
    const float lifted = value + 2.0f;
    return lifted * 0.5f;
}

inline constexpr float bounce_n1 = 7.5625f;
inline constexpr float bounce_d1 = 2.75f;

[[nodiscard]] inline float bounce_out(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    if (t < 1.0f / bounce_d1) {
        return bounce_n1 * t * t;
    }
    if (t < 2.0f / bounce_d1) {
        const float u = t - 1.5f / bounce_d1;
        const float value = bounce_n1 * u * u;
        return value + 0.75f;
    }
    if (t < 2.5f / bounce_d1) {
        const float u = t - 2.25f / bounce_d1;
        const float value = bounce_n1 * u * u;
        return value + 0.9375f;
    }
    const float u = t - 2.625f / bounce_d1;
    const float value = bounce_n1 * u * u;
    return value + 0.984375f;
}

[[nodiscard]] inline float bounce_in(float t) noexcept { return 1.0f - bounce_out(1.0f - t); }

[[nodiscard]] inline float bounce_in_out(float t) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float two_t = 2.0f * t;
    if (t < 0.5f) {
        const float value = 1.0f - bounce_out(1.0f - two_t);
        return value * 0.5f;
    }
    const float value = 1.0f + bounce_out(two_t - 1.0f);
    return value * 0.5f;
}

} // namespace detail

/// The curve at `t`.
[[nodiscard]] inline float apply(Ease curve, float t) noexcept {
    t = clamp01(t);
    switch (curve) {
    case Ease::Linear:
        return t;
    case Ease::QuadIn:
        return detail::power(t, 2);
    case Ease::QuadOut:
        return detail::power_out(t, 2);
    case Ease::QuadInOut:
        return detail::power_in_out(t, 2);
    case Ease::CubicIn:
        return detail::power(t, 3);
    case Ease::CubicOut:
        return detail::power_out(t, 3);
    case Ease::CubicInOut:
        return detail::power_in_out(t, 3);
    case Ease::QuartIn:
        return detail::power(t, 4);
    case Ease::QuartOut:
        return detail::power_out(t, 4);
    case Ease::QuartInOut:
        return detail::power_in_out(t, 4);
    case Ease::QuintIn:
        return detail::power(t, 5);
    case Ease::QuintOut:
        return detail::power_out(t, 5);
    case Ease::QuintInOut:
        return detail::power_in_out(t, 5);
    case Ease::Smoothstep:
        return detail::smoothstep(t);
    case Ease::Smootherstep:
        return detail::smootherstep(t);
    case Ease::BackIn:
        return detail::back_in(t);
    case Ease::BackOut:
        return detail::back_out(t);
    case Ease::BackInOut:
        return detail::back_in_out(t);
    case Ease::BounceIn:
        return detail::bounce_in(t);
    case Ease::BounceOut:
        return detail::bounce_out(t);
    case Ease::BounceInOut:
        return detail::bounce_in_out(t);
    }
    return t;
}

// The curves by name.
[[nodiscard]] inline float quad_in(float t) noexcept { return apply(Ease::QuadIn, t); }
[[nodiscard]] inline float quad_out(float t) noexcept { return apply(Ease::QuadOut, t); }
[[nodiscard]] inline float quad_in_out(float t) noexcept { return apply(Ease::QuadInOut, t); }
[[nodiscard]] inline float cubic_in(float t) noexcept { return apply(Ease::CubicIn, t); }
[[nodiscard]] inline float cubic_out(float t) noexcept { return apply(Ease::CubicOut, t); }
[[nodiscard]] inline float cubic_in_out(float t) noexcept { return apply(Ease::CubicInOut, t); }
[[nodiscard]] inline float quart_in(float t) noexcept { return apply(Ease::QuartIn, t); }
[[nodiscard]] inline float quart_out(float t) noexcept { return apply(Ease::QuartOut, t); }
[[nodiscard]] inline float quart_in_out(float t) noexcept { return apply(Ease::QuartInOut, t); }
[[nodiscard]] inline float quint_in(float t) noexcept { return apply(Ease::QuintIn, t); }
[[nodiscard]] inline float quint_out(float t) noexcept { return apply(Ease::QuintOut, t); }
[[nodiscard]] inline float quint_in_out(float t) noexcept { return apply(Ease::QuintInOut, t); }
[[nodiscard]] inline float smoothstep(float t) noexcept { return apply(Ease::Smoothstep, t); }
[[nodiscard]] inline float smootherstep(float t) noexcept { return apply(Ease::Smootherstep, t); }
[[nodiscard]] inline float back_in(float t) noexcept { return apply(Ease::BackIn, t); }
[[nodiscard]] inline float back_out(float t) noexcept { return apply(Ease::BackOut, t); }
[[nodiscard]] inline float back_in_out(float t) noexcept { return apply(Ease::BackInOut, t); }
[[nodiscard]] inline float bounce_in(float t) noexcept { return apply(Ease::BounceIn, t); }
[[nodiscard]] inline float bounce_out(float t) noexcept { return apply(Ease::BounceOut, t); }
[[nodiscard]] inline float bounce_in_out(float t) noexcept { return apply(Ease::BounceInOut, t); }

/// FNV-1a over the bits of every curve at 0, 1/256, ... 1 and a few points outside: the number
/// both SDKs' tests compare (`ackee::ease::fingerprint` in Rust), so a change to a curve in one
/// language and not the other fails.
[[nodiscard]] inline std::uint32_t fingerprint() noexcept {
    std::uint32_t hash = 0x811c9dc5u;
    const auto feed = [&hash](float value) {
        const std::uint32_t bits = std::bit_cast<std::uint32_t>(value);
        for (int byte = 0; byte < 4; ++byte) {
            hash ^= (bits >> (8 * byte)) & 0xFFu;
            hash *= 0x01000193u;
        }
    };
    for (const Ease curve : all) {
        for (std::uint32_t step = 0; step <= 256; ++step) {
            feed(apply(curve, static_cast<float>(step) / 256.0f));
        }
        for (const float t : {-1.0f, 1.5f, 0.33333334f, 0.99999994f}) {
            feed(apply(curve, t));
        }
    }
    return hash;
}

/// The fingerprint both SDKs pin.
inline constexpr std::uint32_t fingerprint_value = 0xaacea850u;

} // namespace ease
} // namespace ackee

#if defined(__GNUC__) && !defined(__clang__) && !defined(ACKEE_BUILDING_MODULE)
#pragma GCC pop_options
#endif
